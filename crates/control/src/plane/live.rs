use super::*;
use goldenhoop_control::interactive::{Backend, Hub};
use goldenhoop_protocol::{
    ApiError, ApiKey, ErrorCode, KeyPermission, PreviewRequest, PreviewResponse, Sandbox,
};
pub(super) struct LiveMember {
    pub(super) member: Member,
    pub(super) sandbox: Uuid,
    pub(super) registry: Option<goldenhoop_store::Store>,
    pub(super) key: Option<ApiKey>,
    pub(super) lease: std::sync::OnceLock<Uuid>,
}
#[async_trait::async_trait]
impl Backend for LiveMember {
    async fn admit(&self, ttl: i64) -> Result<bool, ApiError> {
        let permit = if let Some(db) = &self.registry {
            db.reserve_preview(self.sandbox, ttl).await?
        } else {
            self.member
                .exchange::<Option<Uuid>>(
                    Method::POST,
                    &format!("/internal/preview-principal/{}", self.sandbox),
                    Some(json!({"ttl":ttl}).to_string().into_bytes()),
                )
                .await
                .map_err(|status| {
                    ApiError::new(
                        if status == StatusCode::TOO_MANY_REQUESTS {
                            ErrorCode::QuotaExceeded
                        } else {
                            ErrorCode::BackendUnavailable
                        },
                        "Preview reservation unavailable",
                    )
                })?
        };
        if let Some(ticket) = permit {
            self.lease
                .set(ticket)
                .map_err(|_| ApiError::new(ErrorCode::Conflict, "Preview already reserved"))?;
            return Ok(true);
        }
        Ok(false)
    }
    async fn valid(&self) -> bool {
        if let Some(key) = &self.key {
            let Some(store) = &self.registry else {
                // In the stateless ingress, revalidate with the control API.
                return self
                    .member
                    .exchange::<Option<ApiKey>>(
                        Method::GET,
                        &format!("/internal/preview-principal/{}", self.sandbox),
                        None,
                    )
                    .await
                    .is_ok_and(|k| k.is_some_and(|v| v.id == key.id))
                    && self
                        .member
                        .get(&format!("/v1/sandboxes/{}", self.sandbox))
                        .await
                        .is_ok_and(|v| v["state"] == "running");
            };
            let Ok(now) = store.api_key(key.id).await else {
                return false;
            };
            if now.revoked_at.is_some()
                || now.expires_at <= chrono::Utc::now()
                || now.permissions != key.permissions
                || now.resources != key.resources
            {
                return false;
            }
        }
        self.member
            .get(&format!("/v1/sandboxes/{}", self.sandbox))
            .await
            .is_ok_and(|v| v["state"] == "running")
    }
    async fn rpc(&self, req: PreviewRequest) -> Result<PreviewResponse, ApiError> {
        let unavailable = || {
            ApiError::new(
                ErrorCode::BackendUnavailable,
                "application service unavailable",
            )
        };
        let body = serde_json::to_vec(&req).map_err(|_| unavailable())?;
        self.member
            .exchange(
                Method::POST,
                &format!("/v1/sandboxes/{}/preview", self.sandbox),
                Some(body),
            )
            .await
            .map_err(|_| unavailable())
    }
}
fn failure(e: ApiError) -> StatusCode {
    match e.code {
        ErrorCode::InvalidRequest => StatusCode::BAD_REQUEST,
        ErrorCode::QuotaExceeded => StatusCode::TOO_MANY_REQUESTS,
        ErrorCode::NotFound => StatusCode::NOT_FOUND,
        _ => UNAVAILABLE,
    }
}
impl Unified {
    pub(super) async fn preview_app(
        &self,
        hub: &Hub,
        req: Request<Body>,
        id: &str,
        rest: &[&str],
    ) -> Result<Response, StatusCode> {
        if self
            .caller
            .as_ref()
            .is_some_and(|k| !k.permissions.contains(&KeyPermission::Execute))
        {
            return Err(FORBIDDEN);
        }
        let sid = Uuid::parse_str(id).map_err(|_| StatusCode::BAD_REQUEST)?;
        let port = self.resolve("sandboxes", sid).await?;
        let member = self.member(port).ok_or(FORBIDDEN)?;
        serve_preview(
            hub,
            req,
            sid,
            rest,
            member,
            self.caller.as_ref(),
            self.routing.clone(),
        )
        .await
    }
}

pub(super) async fn serve_preview(
    hub: &Hub,
    req: Request<Body>,
    sid: Uuid,
    rest: &[&str],
    member: &Member,
    caller: Option<&ApiKey>,
    registry: Option<goldenhoop_store::Store>,
) -> Result<Response, StatusCode> {
    let owner = caller.map(|k| k.id);
    match (req.method(), rest) {
        (&Method::GET, []) => Ok(Json(hub.list(sid, owner).map_err(failure)?).into_response()),
        (&Method::DELETE, [link]) => {
            let link = Uuid::parse_str(link).map_err(|_| StatusCode::BAD_REQUEST)?;
            hub.revoke(sid, owner, link).map_err(failure)?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        (&Method::POST, []) => {
            if !req
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.split(';').next() == Some("application/json"))
            {
                return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
            }
            let data = axum::body::to_bytes(req.into_body(), 2048)
                .await
                .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
            let spec = serde_json::from_slice(&data).map_err(|_| StatusCode::BAD_REQUEST)?;
            let current: Sandbox = member
                .exchange(Method::GET, &format!("/v1/sandboxes/{sid}"), None)
                .await?;
            let mut end = current.expires_at;
            if let Some(key) = caller {
                end = end.min(key.expires_at)
            }
            let backend = Arc::new(LiveMember {
                member: member.clone(),
                lease: Default::default(),
                sandbox: sid,
                registry,
                key: caller.cloned(),
            });
            let grant = hub
                .issue(sid, owner, end, spec, backend)
                .await
                .map_err(failure)?;
            Ok((
                StatusCode::CREATED,
                [(header::CACHE_CONTROL, "no-store")],
                Json(grant),
            )
                .into_response())
        }
        _ => Err(StatusCode::METHOD_NOT_ALLOWED),
    }
}

impl Drop for LiveMember {
    fn drop(&mut self) {
        if let (Some(&ticket), Ok(rt)) = (self.lease.get(), tokio::runtime::Handle::try_current()) {
            let sid = self.sandbox;
            let member = self.member.clone();
            let registry = self.registry.clone();
            rt.spawn(async move {
                if let Some(db) = registry {
                    let _ = db.release_preview(sid, ticket).await;
                } else {
                    let _ = member
                        .exchange::<Option<Uuid>>(
                            Method::POST,
                            &format!("/internal/preview-principal/{sid}"),
                            Some(json!({"release":ticket}).to_string().into_bytes()),
                        )
                        .await;
                }
            });
        }
    }
}
