//! One external key, with independent downstream enforcement. Only a
//! verifier and authenticated ciphertext are stored, never a reusable token.
use super::*;
use goldenhoop_credentials::{Sealed, VaultKey};
use goldenhoop_protocol::{
    ApiError, ApiKey, ApiKeyIssued, CreateApiKey, ErrorCode, KeyPermission, KeyResources,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize)]
struct Binding {
    installation: Uuid,
    id: Uuid,
    sealed: Sealed,
}

struct Grant {
    installation: Uuid,
    id: Uuid,
    token: Zeroizing<String>,
}

fn wrapping(token: &str) -> VaultKey {
    // The persisted SHA-256 verifier must never itself be a decryption key.
    VaultKey::from_bytes(
        Sha256::new()
            .chain_update(b"GoldenHoop/console/member/v1\0")
            .chain_update(token.as_bytes())
            .finalize()
            .into(),
    )
}

fn invalid() -> ApiError {
    ApiError::new(ErrorCode::Internal, "cannot encode member grants")
}

fn bind(group: Uuid, issued: &ApiKeyIssued, grants: &[Grant]) -> Result<String, ApiError> {
    let key = wrapping(&issued.token);
    let rows = grants
        .iter()
        .map(|g| {
            Ok(Binding {
                id: g.id,
                installation: g.installation,
                sealed: key.seal(group, issued.key.id, g.installation, 1, g.token.as_bytes())?,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    serde_json::to_string(&rows).map_err(|_| invalid())
}

fn child_authorization(
    group: Uuid,
    id: Uuid,
    token: &str,
    b: &Binding,
) -> Result<HeaderValue, StatusCode> {
    let value = wrapping(token)
        .unseal(group, id, b.installation, 1, &b.sealed)
        .map_err(|_| FORBIDDEN)?;
    let raw = std::str::from_utf8(&value).map_err(|_| OFFLINE)?;
    if !raw.starts_with(&format!("ghk_{}.", b.id.simple())) {
        return Err(OFFLINE);
    }
    let mut header = HeaderValue::from_str(&format!("Bearer {raw}")).map_err(|_| OFFLINE)?;
    header.set_sensitive(true);
    Ok(header)
}

pub(super) fn bearer(headers: &HeaderMap) -> Option<&str> {
    let mut all = headers.get_all(header::AUTHORIZATION).iter();
    let (scheme, token) = all.next()?.to_str().ok()?.split_once(' ')?;
    (all.next().is_none()
        && scheme.eq_ignore_ascii_case("bearer")
        && (token.starts_with("ghk_") || token.starts_with("gha_") || token.starts_with("ghs_"))
        && token.len() <= 512)
        .then_some(token)
}

fn result<T: Serialize>(data: T) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(data)).into_response()
}

impl Unified {
    fn registry(&self) -> Result<&goldenhoop_store::Store, StatusCode> {
        self.routing.as_ref().ok_or(UNAVAILABLE)
    }

    async fn bindings(&self, id: Uuid) -> Result<Option<Vec<Binding>>, StatusCode> {
        self.registry()?
            .console_bindings(id)
            .await
            .map_err(|_| UNAVAILABLE)?
            .map(|raw| serde_json::from_str(&raw).map_err(|_| OFFLINE))
            .transpose()
    }

    pub(super) async fn delegated(
        &self,
        headers: &HeaderMap,
        method: &Method,
        path: &str,
    ) -> Result<Self, StatusCode> {
        let token = bearer(headers).ok_or(StatusCode::UNAUTHORIZED)?;
        let key = self
            .registry()?
            .authenticate_api_key(token)
            .await
            .map_err(|e| match e.code {
                ErrorCode::Unauthorized => StatusCode::UNAUTHORIZED,
                _ => UNAVAILABLE,
            })?;
        if path.starts_with("/v1/api-keys")
            || path == "/v1/activity"
            || path == "/v1/audit"
            || (path == "/v1/quota" && *method != Method::GET)
            || (*method == Method::GET && !key.permissions.contains(&KeyPermission::Read))
            || (*method == Method::POST
                && (path == "/v1/sandboxes" || path.starts_with("/v1/environments/"))
                && (!key.permissions.contains(&KeyPermission::Write)
                    || key.resources != KeyResources::All))
        {
            return Err(FORBIDDEN);
        }
        let bindings = self.bindings(key.id).await?.ok_or(FORBIDDEN)?;
        if bindings.is_empty() {
            return Err(FORBIDDEN);
        }
        let mut scoped = self.clone();
        scoped.members.clear();
        scoped.caller = Some(key.clone());
        for b in bindings {
            let mut m = self
                .members
                .iter()
                .find(|m| m.installation == b.installation)
                .ok_or(FORBIDDEN)?
                .clone();
            m.authorization = child_authorization(self.id, key.id, token, &b)?;
            m.reads = Default::default();
            scoped.members.push(m);
        }
        Ok(scoped)
    }

    async fn grants(
        &self,
        spec: &CreateApiKey,
    ) -> Result<Vec<(&Member, CreateApiKey)>, StatusCode> {
        match &spec.resources {
            KeyResources::All => Ok(self.members.iter().map(|m| (m, spec.clone())).collect()),
            KeyResources::Sandboxes(ids) => {
                if ids.is_empty() || ids.len() > 256 {
                    return Err(StatusCode::BAD_REQUEST);
                }
                let mut by_port = BTreeMap::<u16, BTreeSet<Uuid>>::new();
                for id in ids {
                    let port = self.resolve("sandboxes", *id).await?;
                    by_port.entry(port).or_default().insert(*id);
                }
                by_port
                    .into_iter()
                    .map(|(port, ids)| {
                        Ok((
                            self.member(port).ok_or(OFFLINE)?,
                            CreateApiKey {
                                resources: KeyResources::Sandboxes(ids),
                                ..spec.clone()
                            },
                        ))
                    })
                    .collect()
            }
        }
    }

    async fn revoke_member(
        &self,
        group: Uuid,
        installation: Uuid,
        id: Uuid,
    ) -> Result<(), StatusCode> {
        let member = self
            .members
            .iter()
            .find(|m| m.installation == installation)
            .ok_or(UNAVAILABLE)?;
        let res: Option<ApiKey> = member
            .member_request(
                Method::DELETE,
                &format!("/v1/api-keys/{id}"),
                None,
                Some(id),
            )
            .await?;
        if res.is_some_and(|key| key.id != id || key.revoked_at.is_none()) {
            return Err(OFFLINE);
        }
        self.registry()?
            .finish_grant(group, installation, id)
            .await
            .map_err(|_| UNAVAILABLE)
    }

    async fn drain_grants(&self, only: Option<Uuid>) -> Result<(), StatusCode> {
        use futures_util::StreamExt;
        let db = self.registry()?;
        let pending = if only.is_some() {
            db.grant_queue().await
        } else {
            db.pending_grants(180).await
        }
        .map_err(|_| UNAVAILABLE)?;
        let failed = futures_util::stream::iter(
            pending
                .into_iter()
                .filter(|(group, _, _)| only.is_none_or(|v| *group == v)),
        )
        .map(|(group, member, id)| self.revoke_member(group, member, id))
        .buffer_unordered(4)
        .fold(
            false,
            |failed, result| async move { failed || result.is_err() },
        )
        .await;
        if failed { Err(UNAVAILABLE) } else { Ok(()) }
    }

    pub(crate) async fn reconcile_grants(self) {
        loop {
            if self.drain_grants(None).await.is_err() {
                eprintln!("member revocations pending, will retry");
            }
            tokio::time::sleep(Duration::from_secs(15)).await;
        }
    }

    async fn issue(&self, spec: CreateApiKey) -> Result<ApiKeyIssued, StatusCode> {
        let store = self.registry()?;
        let targets = self.grants(&spec).await?;
        let stage = Uuid::new_v4();
        let plan: Vec<_> = targets
            .iter()
            .map(|(m, _)| (m.installation, Uuid::new_v4()))
            .collect();
        store
            .stage_grants(stage, &plan)
            .await
            .map_err(|_| UNAVAILABLE)?;
        let mut grants = Vec::new();
        let outcome = async {
            for ((member, part), (_, id)) in targets.into_iter().zip(plan) {
                let made: ApiKeyIssued = member
                    .member_request(
                        Method::POST,
                        "/v1/api-keys",
                        Some(serde_json::to_vec(&part).map_err(|_| OFFLINE)?),
                        Some(id),
                    )
                    .await?;
                grants.push(Grant {
                    installation: member.installation,
                    id: made.key.id,
                    token: Zeroizing::new(made.token),
                });
                if made.key.id != id
                    || made.key.permissions != part.permissions
                    || made.key.resources != part.resources
                    || made.key.expires_at != part.expires_at
                    || made.key.revoked_at.is_some()
                {
                    return Err(OFFLINE);
                }
            }
            store
                .commit_console_key(&spec, stage, &|issued| bind(self.id, issued, &grants))
                .await
                .map_err(|_| UNAVAILABLE)
        }
        .await;
        if outcome.is_err() {
            store.abandon_grants(stage).await.map_err(|_| UNAVAILABLE)?;
            self.drain_grants(Some(stage)).await?;
        }
        outcome
    }

    async fn inspect_or_revoke(&self, id: Uuid, revoke: bool) -> Result<ApiKey, StatusCode> {
        let store = self.registry()?;
        if let Some(bindings) = self.bindings(id).await? {
            if !revoke {
                return store.api_key(id).await.map_err(|_| OFFLINE);
            }
            // Fail closed locally even if a member is unreachable. Repeating
            // a DELETE also retries downstream revocation for open sessions.
            let children: Vec<_> = bindings.iter().map(|b| (b.installation, b.id)).collect();
            let key = store
                .revoke_console_key(id, Uuid::new_v4(), &children)
                .await
                .map_err(|_| UNAVAILABLE)?;
            self.drain_grants(Some(id)).await?;
            return Ok(key);
        }
        // Preserve legacy single-installation grants without broadening them.
        let path = format!("/v1/api-keys/{id}");
        let mut found = None;
        for member in &self.members {
            match member.exchange::<ApiKey>(Method::GET, &path, None).await {
                Ok(k) if k.id == id && found.is_none() => found = Some((member, k)),
                Ok(_) => return Err(StatusCode::CONFLICT),
                Err(StatusCode::NOT_FOUND) => (),
                Err(_) => return Err(UNAVAILABLE),
            }
        }
        let (member, key) = found.ok_or(StatusCode::NOT_FOUND)?;
        if revoke {
            member.exchange(Method::DELETE, &path, None).await
        } else {
            Ok(key)
        }
    }

    pub(super) async fn key_aliases(&self) -> Result<BTreeMap<(Uuid, Uuid), Uuid>, StatusCode> {
        let mut map = BTreeMap::new();
        for (id, raw) in self
            .registry()?
            .console_key_aliases()
            .await
            .map_err(|_| UNAVAILABLE)?
        {
            for b in serde_json::from_str::<Vec<Binding>>(&raw).map_err(|_| OFFLINE)? {
                map.insert((b.installation, b.id), id);
            }
        }
        Ok(map)
    }

    async fn key_status(&self, keys: Vec<ApiKey>) -> Result<Vec<Value>, StatusCode> {
        let mut pending = BTreeMap::<Uuid, usize>::new();
        for (group, _, _) in self
            .registry()?
            .grant_queue()
            .await
            .map_err(|_| UNAVAILABLE)?
        {
            *pending.entry(group).or_default() += 1;
        }
        Ok(keys
            .into_iter()
            .map(|k| {
                let mut data = json!(k);
                if let Some(n) = pending.get(&k.id) {
                    data["pending_revocations"] = json!(n);
                }
                data
            })
            .collect())
    }

    pub(super) async fn manage_keys(&self, req: Request<Body>) -> Result<Response, StatusCode> {
        let path = req.uri().path();
        if path == "/v1/api-keys" {
            match *req.method() {
                Method::GET => {
                    let mut keys = self
                        .registry()?
                        .console_keys()
                        .await
                        .map_err(|_| UNAVAILABLE)?;
                    keys.sort_by_key(|k| std::cmp::Reverse(k.created_at));
                    Ok(result(json!({"items":self.key_status(keys).await?})))
                }
                Method::POST => {
                    let raw = axum::body::to_bytes(req.into_body(), 16384)
                        .await
                        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
                    let spec: CreateApiKey =
                        serde_json::from_slice(&raw).map_err(|_| StatusCode::BAD_REQUEST)?;
                    let issued = self.issue(spec).await?;
                    Ok((StatusCode::CREATED, result(issued)).into_response())
                }
                _ => Err(StatusCode::METHOD_NOT_ALLOWED),
            }
        } else {
            let id = path
                .strip_prefix("/v1/api-keys/")
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or(StatusCode::BAD_REQUEST)?;
            if !matches!(*req.method(), Method::GET | Method::DELETE) {
                return Err(StatusCode::METHOD_NOT_ALLOWED);
            }
            let key = self
                .inspect_or_revoke(id, *req.method() == Method::DELETE)
                .await?;
            Ok(result(
                self.key_status(vec![key]).await?.pop().ok_or(OFFLINE)?,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn disconnected_member_recovers_pending_revocation_without_reopening_the_gateway() {
        use goldenhoop_store::Store;
        use std::sync::atomic::{AtomicBool, Ordering};
        let db = Store::memory().await.unwrap();
        let mut config: Unified =
            serde_json::from_value(json!({"id":Uuid::new_v4(),"auth":"a".repeat(42),"members":[]}))
                .unwrap();
        config.routing = Some(db.clone());
        let offline = Arc::new(AtomicBool::new(false));
        let mut servers = Vec::new();
        let mut stores = Vec::new();
        for (profile, secret) in [("kubernetes-gvisor", "b"), ("local-firecracker", "c")] {
            let store = Store::memory().await.unwrap();
            let token = secret.repeat(42);
            let down = offline.clone();
            let app = goldenhoop_control::api::router(store.clone(), &token)
                .unwrap()
                .layer(axum::middleware::from_fn(
                    move |request: Request<Body>, next: axum::middleware::Next| {
                        let reject = profile == "local-firecracker" && down.load(Ordering::Relaxed);
                        async move {
                            if reject {
                                StatusCode::SERVICE_UNAVAILABLE.into_response()
                            } else {
                                next.run(request).await
                            }
                        }
                    },
                ));
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            config.members.push(serde_json::from_value(json!({"installation":store.installation_id(),"port":listener.local_addr().unwrap().port(),"profiles":[profile],"authorization":token})).unwrap());
            servers.push(tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap()
            }));
            stores.push(store);
        }
        let grant = config
            .issue(CreateApiKey {
                permissions: BTreeSet::from([KeyPermission::Read]),
                resources: KeyResources::All,
                expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
            })
            .await
            .unwrap();
        let id = grant.key.id;
        let children = config.bindings(id).await.unwrap().unwrap();
        assert_eq!(children.len(), 2);
        assert!(db.grant_queue().await.unwrap().is_empty());
        offline.store(true, Ordering::Relaxed);
        let summary = config.overview().await.unwrap();
        let data: Value = serde_json::from_slice(
            &axum::body::to_bytes(summary.into_body(), MAX_JSON)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(data["complete"], false);
        assert!(data["quota"].is_null());
        assert_eq!(data["pools"].as_array().unwrap().len(), 1);
        assert_eq!(
            config.inspect_or_revoke(id, true).await.unwrap_err(),
            UNAVAILABLE
        );
        assert!(db.authenticate_api_key(&grant.token).await.is_err());
        assert!(
            stores[0]
                .api_key(children[0].id)
                .await
                .unwrap()
                .revoked_at
                .is_some()
        );
        assert!(
            stores[1]
                .api_key(children[1].id)
                .await
                .unwrap()
                .revoked_at
                .is_none()
        );
        assert_eq!(db.grant_queue().await.unwrap().len(), 1);
        offline.store(false, Ordering::Relaxed);
        config.drain_grants(None).await.unwrap();
        assert!(db.grant_queue().await.unwrap().is_empty());
        assert!(
            stores[1]
                .api_key(children[1].id)
                .await
                .unwrap()
                .revoked_at
                .is_some()
        );
        for handle in servers {
            handle.abort();
        }
    }

    #[tokio::test]
    async fn one_key_is_durable_and_cannot_inherit_another_service_or_admin_auth() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("registry.db");
        let db = goldenhoop_store::Store::open(&path).await.unwrap();
        let (group, first, second, child) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        let mut config:Unified=serde_json::from_value(json!({"id":group,"auth":"a".repeat(42),
            "members":[{"installation":first,"port":17893,"profiles":["kubernetes-gvisor"],"authorization":"b".repeat(42)},
              {"installation":second,"port":17892,"profiles":["local-firecracker"],"authorization":"c".repeat(42)}]})).unwrap();
        let spec = CreateApiKey {
            permissions: BTreeSet::from([KeyPermission::Read]),
            resources: KeyResources::Sandboxes(BTreeSet::from([Uuid::new_v4()])),
            expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
        };
        let grants = [Grant {
            installation: first,
            id: child,
            token: Zeroizing::new(format!("ghk_{}.{}", child.simple(), "f".repeat(64))),
        }];
        let failed = db
            .issue_console_key(&spec, Uuid::new_v4(), &|_| Err(invalid()))
            .await;
        assert!(failed.is_err());
        assert!(db.console_keys().await.unwrap().is_empty());
        let key = db
            .issue_console_key(&spec, Uuid::new_v4(), &|issued| {
                bind(group, issued, &grants)
            })
            .await
            .unwrap();
        assert_eq!(db.console_keys().await.unwrap().len(), 1);
        assert_eq!(db.audit_page(0, 10).await.unwrap().items.len(), 1);
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", key.token)).unwrap(),
        );
        drop(db);
        config.routing = Some(goldenhoop_store::Store::open(&path).await.unwrap());
        let user = config
            .delegated(&headers, &Method::GET, "/healthz")
            .await
            .unwrap();
        assert_eq!(user.members.len(), 1);
        assert!(user.member(17892).is_none());
        assert_ne!(
            user.member(17893).unwrap().authorization,
            config.member(17893).unwrap().authorization
        );
        for (method, path) in [
            (Method::POST, "/v1/sandboxes"),
            (Method::POST, "/v1/api-keys"),
            (Method::GET, "/v1/activity"),
            (Method::PUT, "/v1/quota"),
        ] {
            assert!(matches!(
                config.delegated(&headers, &method, path).await,
                Err(FORBIDDEN)
            ));
        }
        config
            .registry()
            .unwrap()
            .revoke_api_key(key.key.id, Uuid::new_v4())
            .await
            .unwrap();
        assert!(matches!(
            config.delegated(&headers, &Method::GET, "/healthz").await,
            Err(StatusCode::UNAUTHORIZED)
        ));
    }
    #[test]
    fn sealed_grants_are_bound_to_group_external_key_and_member() {
        let (group, installation, id, child) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        let token = "distinct external bearer";
        let raw = format!("ghk_{}.{}", child.simple(), "e".repeat(64));
        let mut b = Binding {
            id: child,
            installation,
            sealed: wrapping(token)
                .seal(group, id, installation, 1, raw.as_bytes())
                .unwrap(),
        };
        assert!(!serde_json::to_string(&b).unwrap().contains(&raw));
        let verified = child_authorization(group, id, token, &b).unwrap();
        assert!(verified.is_sensitive());
        assert!(child_authorization(group, id, "wrong", &b).is_err());
        assert!(child_authorization(Uuid::new_v4(), id, token, &b).is_err());
        assert!(child_authorization(group, Uuid::new_v4(), token, &b).is_err());
        b.installation = Uuid::new_v4();
        assert!(child_authorization(group, id, token, &b).is_err());
    }
}
