//! API-owned development and dashboard routes for a single PostgreSQL
//! installation. Subrequests stay in this process and keep the caller token.
use super::*;
use goldenhoop_protocol::{ApiKey, KeyPermission};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    installation: Uuid,
    public_ip: Ipv4Addr,
    images: BTreeMap<String, String>,
    #[serde(default)]
    catalog: BTreeMap<String, String>,
    /// Names of supervised images built with the graphical session extension.
    #[serde(default)]
    desktop_environments: std::collections::BTreeSet<String>,
}

pub(crate) async fn router(
    api: Router,
    store: goldenhoop_store::Store,
    token: &str,
    path: &Path,
    port: u16,
) -> Result<Router, Error> {
    let settings: Settings = serde_json::from_slice(&std::fs::read(path)?)
        .map_err(|_| "invalid control plane settings")?;
    let id = store.installation_id();
    if settings.installation != id || !settings.public_ip.is_private() || port < 1024 {
        return Err("control plane identity, address or port mismatch".into());
    }
    let member = Member {
        port,
        installation: id,
        profiles: vec!["kubernetes-gvisor".into(), "local-firecracker".into()],
        catalog: settings.catalog,
        images: settings.images,
        scheduled: true,
        authorization: HeaderValue::from_static(""),
        reads: Default::default(),
        direct: Some(api.clone()),
    };
    if member.images.len() != 2
        || !scheduling::valid_catalog(&member)
        || !member
            .images
            .get("kubernetes-gvisor")
            .is_some_and(|s| scheduling::digest_ref(s))
        || !member
            .images
            .get("local-firecracker")
            .and_then(|s| s.strip_prefix("sha256:"))
            .is_some_and(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
    {
        return Err("expected pinned cluster and desktop images".into());
    }
    if !settings
        .desktop_environments
        .iter()
        .all(|name| name == "base" || member.catalog.contains_key(name))
    {
        return Err("unknown environment in the graphical catalog".into());
    }
    let mut hub = development::Hub::shared(&store, settings.public_ip)?;
    hub.displays = settings.desktop_environments;
    let group = Unified {
        id,
        auth: BearerAuth::new(token)?,
        members: vec![member],
        kubernetes_only: true,
        routing: Some(store),
        caller: None,
    };
    let config = Arc::new(Config {
        bind: SocketAddrV4::new(settings.public_ip, 443),
        clients: vec![],
        instances: vec![Instance {
            kind: Kind::Control,
            port,
        }],
        unified: None,
        dev: Some(hub),
        live: None,
    });
    let limit = Arc::new(Semaphore::new(256));
    Ok(Router::new().fallback(move |req: Request<Body>| {
        let (group, api, config, limit) =
            (group.clone(), api.clone(), config.clone(), limit.clone());
        async move {
            let mut res = group
                .handle_shared(api, &config, req, limit)
                .await
                .unwrap_or_else(IntoResponse::into_response);
            res.headers_mut().insert(
                INSTALLATION,
                HeaderValue::from_str(&id.to_string()).expect("UUID header"),
            );
            res
        }
    }))
}

impl Member {
    pub(crate) async fn direct_request(
        &self,
        mut req: Request<Body>,
    ) -> Result<Response, StatusCode> {
        let api = self.direct.as_ref().ok_or(OFFLINE)?;
        req.headers_mut()
            .insert(header::AUTHORIZATION, self.authorization.clone());
        req.headers_mut().insert(
            INSTALLATION,
            HeaderValue::from_str(&self.installation.to_string()).map_err(|_| OFFLINE)?,
        );
        Ok(api
            .clone()
            .oneshot(req)
            .await
            .unwrap_or_else(|never| match never {}))
    }
}

impl Unified {
    async fn handle_shared(
        mut self,
        api: Router,
        config: &Config,
        mut req: Request<Body>,
        limit: Arc<Semaphore>,
    ) -> Result<Response, StatusCode> {
        let path = req.uri().path().to_owned();
        let parts: Vec<_> = path.trim_start_matches('/').split('/').collect();
        let get = req.method() == Method::GET;
        let post = req.method() == Method::POST;
        let command = post
            && matches!(
                parts.as_slice(),
                ["v1", "sandboxes", _, "commands" | "sessions" | "jobs"]
            );
        let environment = post && matches!(parts.as_slice(), ["v1", "environments", _, _]);
        let private = matches!(parts.as_slice(), ["internal", "preview-principal", _]);
        let workbench = matches!(
            parts.as_slice(),
            ["v1", "sandboxes", "launch" | "catalog"]
                | ["v1", "sandbox-inventory"]
                | ["v1", "sandboxes", _, "binding" | "lifecycle"]
        );
        let extension = workbench
            || (get
                && matches!(
                    path.as_str(),
                    "/healthz"
                        | "/v1/overview"
                        | "/v1/capabilities"
                        | "/v1/activity"
                        | "/v1/api-keys"
                ))
            || matches!(parts.as_slice(), ["v1", "dev-workspaces", ..])
            || environment
            || command
            || private;
        if !extension {
            return Ok(api
                .oneshot(req)
                .await
                .unwrap_or_else(|never| match never {}));
        }
        if req.headers().get_all(header::AUTHORIZATION).iter().count() > 1
            || req.headers().contains_key(header::COOKIE)
            || req.headers().contains_key("x-goldenhoop-grant")
            || req
                .headers()
                .get_all(INSTALLATION)
                .iter()
                .any(|h| h.as_bytes() != self.id.to_string().as_bytes())
        {
            return Err(FORBIDDEN);
        }
        if !self.authenticated(req.headers()) {
            let secret = keys::bearer(req.headers()).ok_or(StatusCode::UNAUTHORIZED)?;
            let key = self
                .store()?
                .authenticate_api_key(secret)
                .await
                .map_err(|_| StatusCode::UNAUTHORIZED)?;
            if matches!(path.as_str(), "/v1/api-keys" | "/v1/activity")
                || (get && !key.permissions.contains(&KeyPermission::Read))
                || ((path == "/v1/overview" || environment)
                    && key.resources != goldenhoop_protocol::KeyResources::All)
                || (environment && !key.permissions.contains(&KeyPermission::Write))
            {
                return Err(FORBIDDEN);
            }
            self.caller = Some(key);
        }
        let mut auth = req
            .headers()
            .get(header::AUTHORIZATION)
            .ok_or(StatusCode::UNAUTHORIZED)?
            .clone();
        auth.set_sensitive(true);
        self.members[0].authorization = auth;
        if workbench {
            let mut out = self
                .workbench(config, req, limit, &parts)
                .await
                .unwrap_or_else(IntoResponse::into_response);
            out.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return Ok(out);
        }
        if private {
            let id = Uuid::parse_str(parts[2]).map_err(|_| FORBIDDEN)?;
            if !get
                || self.caller.as_ref().is_some_and(|k| {
                    !k.permissions.contains(&KeyPermission::Execute) || !k.resources.permits(id)
                })
            {
                return Err(FORBIDDEN);
            }
            self.members[0].get(&format!("/v1/sandboxes/{id}")).await?;
            return Ok(Json(self.caller).into_response());
        }
        if command {
            if let Some(hub) = config.dev.as_ref() {
                let id = Uuid::parse_str(parts[2]).map_err(|_| StatusCode::BAD_REQUEST)?;
                req = match self.dev_command(hub, id, req, parts[3]).await {
                    Ok(req) => req,
                    Err(err) => return Ok(err.into_response()),
                };
            }
            return Ok(api
                .oneshot(req)
                .await
                .unwrap_or_else(|never| match never {}));
        }
        let body = match path.as_str() {
            "/healthz" => {
                let mut health = self.inventory(config).await?;
                health["shared_control"] = json!(true);
                let active = self.store()?.runtime_profiles().await.unwrap_or_default();
                health["profiles_ready"] = json!(
                    active
                        .iter()
                        .filter(|p| p.availability == goldenhoop_protocol::Availability::Available)
                        .map(|p| &p.id)
                        .collect::<Vec<_>>()
                );
                health["instances"][0]["worker_ready"] =
                    json!(self.members[0].profiles.iter().all(|name| {
                        active.iter().any(|p| {
                            p.id == *name
                                && p.availability == goldenhoop_protocol::Availability::Available
                        })
                    }));
                Json(health).into_response()
            }
            "/v1/api-keys" => {
                let mut keys = self.store()?.access_keys().await.map_err(|_| UNAVAILABLE)?;
                keys.sort_by_key(|k| std::cmp::Reverse(k.created_at));
                Json(json!({"items":keys})).into_response()
            }
            "/v1/activity" => {
                self.members.clear();
                self.activity(req.uri()).await?
            }
            "/v1/overview" => self.overview().await?,
            "/v1/capabilities" => self.capabilities(config).await?,
            _ => self.route_member(config, req, limit).await?,
        };
        let mut out = body;
        out.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        Ok(out)
    }
}

// The TLS process only owns live connections. The API authenticates the
// exact user and checks the sandbox scope before a preview can be opened.
pub(crate) async fn preview(
    hub: &goldenhoop_control::interactive::Hub,
    req: Request<Body>,
    port: u16,
    sandbox: &str,
    rest: &[&str],
) -> Result<Response, StatusCode> {
    let sid = Uuid::parse_str(sandbox).map_err(|_| StatusCode::BAD_REQUEST)?;
    let mut auth = req
        .headers()
        .get(header::AUTHORIZATION)
        .ok_or(StatusCode::UNAUTHORIZED)?
        .clone();
    if req.headers().get_all(header::AUTHORIZATION).iter().count() != 1
        || req.headers().contains_key(header::COOKIE)
    {
        return Err(FORBIDDEN);
    }
    auth.set_sensitive(true);
    let mut sender = open(port).await?;
    let reply = response(
        &mut sender,
        Request::builder()
            .method(Method::HEAD)
            .uri("/healthz")
            .header(header::HOST, format!("127.0.0.1:{port}"))
            .body(Body::empty())
            .map_err(|_| OFFLINE)?,
    )
    .await?;
    if reply.status() != StatusCode::UNAUTHORIZED {
        return Err(OFFLINE);
    }
    let installation = reply
        .headers()
        .get(INSTALLATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or(OFFLINE)?;
    let member = Member {
        port,
        installation,
        profiles: vec![],
        catalog: Default::default(),
        images: Default::default(),
        scheduled: true,
        authorization: auth,
        reads: Default::default(),
        direct: None,
    };
    let caller: Option<ApiKey> = member
        .exchange(
            Method::GET,
            &format!("/internal/preview-principal/{sid}"),
            None,
        )
        .await?;
    live::serve_preview(hub, req, sid, rest, &member, caller.as_ref(), None).await
}
#[cfg(all(test, feature = "kubernetes"))]
mod tests {
    use super::*;
    use goldenhoop_protocol::*;
    use goldenhoop_store::{Store, WorkerRegistration, WorkerRole};

    async fn call(
        api: &Router,
        token: &str,
        method: Method,
        path: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header("idempotency-key", Uuid::new_v4().to_string())
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let res = api.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), MAX_JSON)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    #[tokio::test]
    #[ignore = "requires a disposable PostgreSQL database"]
    async fn single_authority_roundtrip() {
        let url = std::env::var("GOLDENHOOP_TEST_PLANE_URL").unwrap();
        let store = Store::open_postgres(&url).await.unwrap();
        let admin = Uuid::new_v4().to_string();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("control.json");
        let image = format!("example.org/agent@sha256:{}", "a".repeat(64));
        let root = format!("sha256:{}", "b".repeat(64));
        std::fs::write(&path,json!({"installation":store.installation_id(),"public_ip":"192.168.10.2",
            "images":{"kubernetes-gvisor":image,"local-firecracker":root},"catalog":{"python":image}}).to_string()).unwrap();
        let api = router(
            goldenhoop_control::api::router(store.clone(), &admin).unwrap(),
            store.clone(),
            &admin,
            &path,
            17893,
        )
        .await
        .unwrap();
        let reg = |id: &str, isolation: Isolation| WorkerRegistration {
            id: Uuid::new_v4(),
            endpoint: "http://127.0.0.1:1".into(),
            token: Uuid::new_v4().to_string(),
            heartbeat: chrono::Utc::now(),
            profiles: vec![RuntimeProfile {
                id: id.to_owned(),
                isolation,
                placement: if id == "kubernetes-gvisor" {
                    Placement::Kubernetes
                } else {
                    Placement::Local
                },
                availability: Availability::Available,
                capabilities: [Capability::Commands, Capability::NetworkIsolation].into(),
                code_languages: Default::default(),
                max_resources: ResourceLimits {
                    cpu_millis: 4000,
                    memory_bytes: 4 << 30,
                    pids: 2048,
                },
                max_ttl_seconds: 86400,
                reason: None,
            }],
        };
        let kube = Store::open_postgres_worker_for(&url, WorkerRole::Kubernetes)
            .await
            .unwrap();
        let node = Store::open_postgres_worker_for(&url, WorkerRole::DesktopNode)
            .await
            .unwrap();
        kube.register_worker(&reg("kubernetes-gvisor", Isolation::Gvisor))
            .await
            .unwrap();
        node.register_worker(&reg("local-firecracker", Isolation::Firecracker))
            .await
            .unwrap();
        let (status, health) = call(&api, &admin, Method::GET, "/healthz", Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(health["shared_control"], true);
        assert_eq!(health["instances"].as_array().unwrap().len(), 1);
        assert_eq!(health["profiles_ready"].as_array().unwrap().len(), 2);
        for path in [
            "/v1/overview",
            "/v1/capabilities",
            "/v1/activity",
            "/v1/api-keys",
            "/v1/dev-workspaces",
            "/v1/sandboxes/catalog",
            "/v1/sandbox-inventory",
        ] {
            assert_eq!(
                call(&api, &admin, Method::GET, path, Value::Null).await.0,
                StatusCode::OK,
                "{path}"
            );
            assert_eq!(
                call(&api, "bad", Method::GET, path, Value::Null).await.0,
                StatusCode::UNAUTHORIZED
            );
        }
        for invalid in [
            json!({"environment":"python","desktop":true}),
            json!({"environment":"python","variables":{"PASSWORD":"never"}}),
            json!({"environment":"missing"}),
            json!({"environment":"base","working_directory":"/tmp"}),
        ] {
            let (status, _) =
                call(&api, &admin, Method::POST, "/v1/sandboxes/launch", invalid).await;
            assert!(status.is_client_error());
        }
        assert_eq!(store.installation_quota().await.unwrap().used.sandboxes, 0);
        let user = store
            .issue_api_key(
                &CreateApiKey {
                    permissions: [KeyPermission::Read].into(),
                    resources: KeyResources::All,
                    expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
                },
                Uuid::new_v4(),
            )
            .await
            .unwrap();
        assert_eq!(
            call(
                &api,
                &user.token,
                Method::POST,
                "/v1/sandboxes/launch",
                json!({"environment":"python"})
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        let options = json!({"name":"hello","environment":"python","network":"offline"});
        assert_eq!(
            call(&api, &user.token, Method::GET, "/v1/api-keys", Value::Null)
                .await
                .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            call(
                &api,
                &user.token,
                Method::POST,
                "/v1/dev-workspaces",
                options.clone()
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            call(&api, &admin, Method::POST, "/v1/dev-workspaces", options)
                .await
                .0,
            StatusCode::CREATED
        );
        let (s, items) = call(
            &api,
            &user.token,
            Method::GET,
            "/v1/dev-workspaces",
            Value::Null,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(items["items"], json!([]));
        let (s, made) = call(
            &api,
            &admin,
            Method::POST,
            "/v1/environments/python/sandboxes",
            json!({}),
        )
        .await;
        assert_eq!(s, StatusCode::ACCEPTED, "{made}");
        let (s, made) = call(
            &api,
            &admin,
            Method::POST,
            "/v1/sandboxes",
            json!(CreateSandbox::new("local-firecracker", root)),
        )
        .await;
        assert_eq!(s, StatusCode::ACCEPTED, "{made}");
        let (_, overview) = call(&api, &admin, Method::GET, "/v1/overview", Value::Null).await;
        assert_eq!(overview["pools"].as_array().unwrap().len(), 1);
        assert_eq!(overview["quota"]["used"]["sandboxes"], 2);
        store
            .revoke_api_key(user.key.id, Uuid::new_v4())
            .await
            .unwrap();
        assert_eq!(
            call(
                &api,
                &user.token,
                Method::GET,
                "/v1/dev-workspaces",
                Value::Null
            )
            .await
            .0,
            StatusCode::UNAUTHORIZED
        );
        drop(api);
        store.close().await;
        let store = Store::open_postgres(&url).await.unwrap();
        let api = router(
            goldenhoop_control::api::router(store.clone(), &admin).unwrap(),
            store.clone(),
            &admin,
            &path,
            17893,
        )
        .await
        .unwrap();
        let (_, items) = call(&api, &admin, Method::GET, "/v1/dev-workspaces", Value::Null).await;
        assert_eq!(items["items"].as_array().unwrap().len(), 1);
        assert_eq!(store.installation_quota().await.unwrap().used.sandboxes, 2);
        store.close().await;
        node.close().await;
        kube.close().await;
    }
}
