//! API-owned development and dashboard routes for a single PostgreSQL
//! installation. Subrequests stay in this process and keep the caller token.
use super::*;
use goldenhoop_protocol::{ApiKey, KeyPermission};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    installation: Uuid,
    /// Private persistent storage when this installation has no object store.
    #[serde(default)]
    project_file_root: Option<std::path::PathBuf>,
    #[serde(default)]
    agent_clients: BTreeMap<String, String>,
    public_ip: Ipv4Addr,
    images: BTreeMap<String, String>,
    #[serde(default)]
    catalog: BTreeMap<String, String>,
    /// Names of supervised images built with the graphical session extension.
    #[serde(default)]
    desktop_environments: std::collections::BTreeSet<String>,
}

/// Only publish explicitly pinned distribution files next to the reviewed
/// settings. No request-supplied path reaches the filesystem.
fn downloads(config: &Path, clients: &BTreeMap<String, String>) -> Result<Router, Error> {
    use sha2::{Digest, Sha256};
    let mut public = Router::new();
    let mut catalog = BTreeMap::new();
    for (platform, sha) in clients {
        let (extension, magic): (&str, &[u8]) = match platform.as_str() {
            "linux-x86_64" => ("", b"\x7fELF"),
            "windows-x86_64" | "windows-guest-x86_64" => (".exe", b"MZ"),
            _ => return Err("unknown CLI target".into()),
        };
        if sha.len() != 64
            || !sha
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err("invalid CLI digest".into());
        }
        let name = format!("goldenhoop-{platform}-{sha}{extension}");
        let path = config.with_file_name(&name);
        let meta = path.symlink_metadata()?;
        if !meta.is_file() || meta.len() > 256 * 1024 * 1024 {
            return Err("invalid CLI binary".into());
        }
        let bytes = axum::body::Bytes::from(std::fs::read(path)?);
        if !bytes.starts_with(magic) || format!("{:x}", Sha256::digest(&bytes)) != *sha {
            return Err("CLI artifact failed verification".into());
        }
        catalog.insert(
            platform.clone(),
            json!({"bytes":bytes.len(),"sha256":sha,"version":env!("CARGO_PKG_VERSION")}),
        );
        let filename = if platform == "windows-guest-x86_64" {
            "attachment; filename=goldenhoop-agent.exe"
        } else if extension.is_empty() {
            "attachment; filename=goldenhoop"
        } else {
            "attachment; filename=goldenhoop.exe"
        };
        public = public.route(
            &format!("/console/clients/{platform}"),
            axum::routing::get(move || async move {
                (
                    [
                        (header::CONTENT_TYPE, "application/octet-stream"),
                        (header::CONTENT_DISPOSITION, filename),
                        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                        (header::CACHE_CONTROL, "no-store"),
                    ],
                    bytes,
                )
            }),
        );
    }
    Ok(public.route(
        "/console/clients/manifest.json",
        axum::routing::get(move || async move {
            ([(header::CACHE_CONTROL, "no-store")], Json(catalog))
        }),
    ))
}

fn validate_build(embedded: Option<&str>, expected: Option<&str>) -> Result<(), Error> {
    if let Some(build) = expected
        && (Some(build) != embedded
            || build.len() != 40
            || !build
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
    {
        return Err("the shared control image does not match the expected source revision".into());
    }
    Ok(())
}

pub(crate) async fn router(
    api: Router,
    store: goldenhoop_store::Store,
    token: &str,
    path: &Path,
    port: u16,
    vault: Option<goldenhoop_credentials::VaultKey>,
) -> Result<Router, Error> {
    validate_build(
        option_env!("GOLDENHOOP_BUILD_REVISION"),
        std::env::var("GOLDENHOOP_EXPECTED_REVISION")
            .ok()
            .as_deref(),
    )?;
    let mut settings: Settings = serde_json::from_slice(&std::fs::read(path)?)
        .map_err(|_| "invalid control plane settings")?;
    if let Some(pins) = std::env::var_os("GOLDENHOOP_CLIENT_DIGESTS") {
        let overrides: BTreeMap<String, String> =
            serde_json::from_str(pins.to_str().ok_or("invalid client pins")?)
                .map_err(|_| "invalid client pins")?;
        // Only file digests can be updated alongside an immutable API image.
        // downloads() still verifies every byte and the platform filename.
        settings.agent_clients.extend(overrides);
    }
    let id = store.installation_id();
    if settings.installation != id || !settings.public_ip.is_private() || port < 1024 {
        return Err("control plane identity, address or port mismatch".into());
    }
    let downloads = downloads(path, &settings.agent_clients)?.merge(accounts::routes(
        store.clone(),
        BearerAuth::new(token)?,
        settings.public_ip,
        vault.clone(),
    )?);
    let mut api = api.layer(axum::Extension(goldenhoop_control::api::SharedControl));
    let mut control_auth = HeaderValue::from_str(&format!("Bearer {token}"))?;
    control_auth.set_sensitive(true);
    let mut member = Member {
        port,
        installation: id,
        profiles: vec!["kubernetes-gvisor".into(), "local-firecracker".into()],
        catalog: settings.catalog,
        images: settings.images,
        scheduled: true,
        authorization: control_auth,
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
    hub.load_sources()
        .await
        .map_err(|_| "unable to load verified installation allowlist")?;
    hub.displays = settings.desktop_environments;
    hub.vault = vault;
    hub.registry = Some(store.clone());
    hub.qemu = goldenhoop_control::qemu::Registry::load(id).await?;
    if let Some(registry) = &hub.qemu {
        use goldenhoop_protocol::qemu::{CONSOLE, MANAGED};
        member
            .profiles
            .extend([CONSOLE.to_string(), MANAGED.to_string()]);
        registry.set_copy_authority(store.clone())?;
        registry.set_copy_budget(store.budget().await?)?;
        // External admission gets the published catalog only. The in-process
        // member above is separately fenced by workspace owner and lease.
        api = api.layer(axum::Extension(registry.clone()));
    }
    resource::start_observer(&store, &member, &hub).await?;
    if let Some(registry) = &hub.qemu {
        registry.resume()?;
    }
    let group = Unified {
        id,
        auth: BearerAuth::new(token)?,
        members: vec![member],
        kubernetes_only: true,
        routing: Some(store),
        caller: None,
        principal: None,
        browser_web: None,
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
    development::reconcile_disks(&config).await?;
    development::start_vm_web(&config).await?;
    let limit = Arc::new(Semaphore::new(256));
    development::workflow::start(
        &config,
        &group,
        &limit,
        settings.project_file_root.as_deref(),
    )
    .await?;
    Ok(downloads.fallback(move |req: Request<Body>| {
        let (group, api, config, limit) =
            (group.clone(), api.clone(), config.clone(), limit.clone());
        async move {
            // Finish an accepted lifecycle transition even if the caller
            // reloads mid-save. An incomplete request body still fails before
            // execution. Authentication, generation and workspace locks stay
            // inside the original handler.
            let transition = req.method() == Method::POST
                && req.uri().path().starts_with("/v1/sandboxes/")
                && req.uri().path().ends_with("/lifecycle");
            let dispatch = async move { group.handle_shared(api, &config, req, limit).await };
            let mut res = if transition {
                tokio::spawn(dispatch).await.unwrap_or(Err(UNAVAILABLE))
            } else {
                dispatch.await
            }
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
        // Keep the established endpoints and all their authorization and
        // idempotency checks. Opt in explicitly to the wider workbench wire limits.
        if post
            && let [
                "v1",
                "workbench",
                resource @ ("sandbox-batches" | "sandbox-pools"),
            ] = parts.as_slice()
        {
            if req.uri().query().is_some() {
                return Err(StatusCode::BAD_REQUEST);
            }
            *req.uri_mut() = Uri::from_static(if *resource == "sandbox-pools" {
                "/v1/sandbox-pools"
            } else {
                "/v1/sandbox-batches"
            });
            req.extensions_mut()
                .insert(goldenhoop_control::api::WorkbenchAdmission);
            return Ok(api
                .oneshot(req)
                .await
                .unwrap_or_else(|never| match never {}));
        }
        let command = post
            && matches!(
                parts.as_slice(),
                ["v1", "sandboxes", _, "commands" | "sessions" | "jobs"]
            );
        let environment = post && matches!(parts.as_slice(), ["v1", "environments", _, _]);
        let private = matches!(parts.as_slice(), ["internal", "preview-principal", _]);
        let agent_path = matches!(parts.as_slice(), ["v1", "agent-grants" | "agent", ..]);
        let workbench = matches!(
            parts.as_slice(),
            ["v1", "sandboxes", "launch" | "catalog"]
                | ["v1", "sandbox-inventory" | "sandbox-network"]
                | ["v1", "disk-tasks", ..]
                | ["v1", "desktop-tools", ..]
                | ["v1", "sandbox-presets", ..]
                | ["v1", "sandbox-connections", ..]
                | [
                    "v1",
                    "sandboxes",
                    _,
                    "binding"
                        | "lifecycle"
                        | "renew"
                        | "variables"
                        | "versions"
                        | "clone"
                        | "source"
                ]
                | ["v1", "sandboxes", _, "versions", _]
        );
        let preview = post && matches!(parts.as_slice(), ["v1", "sandboxes", _, "preview"]);
        let rotate = post && matches!(parts.as_slice(), ["v1", "api-keys", _, "rotate"]);
        let images = matches!(parts.as_slice(), ["v1", "qemu", ..]);
        let resource = matches!(parts.as_slice(), ["v1", "resource-policy", ..]);
        let workflow = matches!(parts.as_slice(), ["v1", "workflow", ..]);
        let extension = workflow
            || resource
            || images
            || agent_path
            || rotate
            || preview
            || workbench
            || (get
                && matches!(
                    path.as_str(),
                    "/healthz"
                        | "/v1/workbench/tasks"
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
        if resource {
            if !self.authenticated(req.headers()) || req.uri().query().is_some() {
                return Err(FORBIDDEN);
            }
            let hub = config.dev.as_ref().ok_or(UNAVAILABLE)?;
            return Ok(self.resource_policy(hub, req, &parts[2..]).await);
        }
        if images {
            if !self.authenticated(req.headers()) || req.uri().query().is_some() {
                return Err(FORBIDDEN);
            }
            let Some(hub) = config.dev.as_ref() else {
                return Err(UNAVAILABLE);
            };
            return Ok(self.qemu_images(hub, req, &parts[2..]).await);
        }
        if post && matches!(parts.as_slice(), ["v1", "agent-grants", _, "claim"]) {
            return Ok(self
                .agent_claim(req, parts[2])
                .await
                .unwrap_or_else(IntoResponse::into_response));
        }
        if workflow && development::workflow::is_integration(&req) {
            let mut out = development::workflow::handle(&self, &self, config, req, &parts[2..])
                .await
                .unwrap_or_else(IntoResponse::into_response);
            out.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return Ok(out);
        }
        let controller = (agent_path || workflow).then(|| self.clone());
        let mut paired = false;
        let mut internal_project = false;
        if !self.authenticated(req.headers()) {
            paired = keys::bearer(req.headers()).is_some_and(|s| s.starts_with("gha_"));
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
            if secret.starts_with("ghs_") {
                let owner = accounts::owner(self.store()?, key.id).await?;
                self.principal = Some(owner);
                self.browser_web = Some(accounts::web_limit(self.store()?, owner).await?);
                // Only these handlers consult the owner's logical workspaces.
                // They construct their own requests to the in-process runtime.
                // A client-supplied runtime request always uses its own scoped
                // session, including commands, files, previews and viewer tickets.
                if workbench
                    || matches!(parts.as_slice(), ["v1", "dev-workspaces", ..])
                    || (get && path == "/v1/capabilities")
                {
                    if !get
                        && (!key.permissions.contains(&KeyPermission::Write)
                            || !key.permissions.contains(&KeyPermission::Execute))
                    {
                        return Err(FORBIDDEN);
                    }
                    internal_project = true;
                }
            } else if key.resources == goldenhoop_protocol::KeyResources::All {
                self.principal = Some(
                    self.store()?
                        .workspace_principal(key.id)
                        .await
                        .map_err(|_| UNAVAILABLE)?,
                );
            }
            self.caller = Some(key);
        }
        let mut auth = req
            .headers()
            .get(header::AUTHORIZATION)
            .ok_or(StatusCode::UNAUTHORIZED)?
            .clone();
        auth.set_sensitive(true);
        if !internal_project {
            self.members[0].authorization = auth;
        }
        if rotate {
            if self.caller.is_some() || req.uri().query().is_some() {
                return Err(FORBIDDEN);
            }
            let id = Uuid::parse_str(parts[2]).map_err(|_| StatusCode::BAD_REQUEST)?;
            return self
                .store()?
                .rotate_project_key(id, Uuid::new_v4())
                .await
                .map(|issued| ([(header::CACHE_CONTROL, "no-store")], Json(issued)).into_response())
                .map_err(|_| FORBIDDEN);
        }
        if workflow {
            let mut response = development::workflow::handle(
                &self,
                controller.as_ref().ok_or(UNAVAILABLE)?,
                config,
                req,
                &parts[2..],
            )
            .await
            .unwrap_or_else(IntoResponse::into_response);
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return Ok(response);
        }
        if let Some(controller) = controller {
            let mut response = self
                .agent_route(&controller, config, req, limit, &parts, paired)
                .await
                .unwrap_or_else(IntoResponse::into_response);
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return Ok(response);
        }
        if preview {
            // Server-side display and egress adapters call the inner router
            // directly. An external preview grant must never open their ports.
            let (head, body) = req.into_parts();
            let bytes = axum::body::to_bytes(body, 128 * 1024)
                .await
                .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
            let input: goldenhoop_protocol::PreviewRequest =
                serde_json::from_slice(&bytes).map_err(|_| StatusCode::BAD_REQUEST)?;
            if matches!(
                input,
                goldenhoop_protocol::PreviewRequest::Open {
                    port: 5900 | 31808 | 31809
                }
            ) {
                return Err(FORBIDDEN);
            }
            let response = api
                .oneshot(Request::from_parts(head, Body::from(bytes)))
                .await
                .unwrap_or_else(|never| match never {});
            if !matches!(input, goldenhoop_protocol::PreviewRequest::Ports)
                || !response.status().is_success()
            {
                return Ok(response);
            }
            let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
                .await
                .map_err(|_| UNAVAILABLE)?;
            let mut result: goldenhoop_protocol::PreviewResponse =
                serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)?;
            if let goldenhoop_protocol::PreviewResponse::Ports { ports } = &mut result {
                ports.retain(|p| !matches!(p, 5900 | 31808 | 31809));
                return Ok(Json(result).into_response());
            }
            return Err(UNAVAILABLE);
        }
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
            if !(get || post)
                || self.caller.as_ref().is_some_and(|k| {
                    !k.permissions.contains(&KeyPermission::Execute) || !k.resources.permits(id)
                })
            {
                return Err(FORBIDDEN);
            }
            self.members[0].get(&format!("/v1/sandboxes/{id}")).await?;
            if post {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Permit {
                    ttl: Option<i64>,
                    release: Option<Uuid>,
                }
                let data = axum::body::to_bytes(req.into_body(), 1024)
                    .await
                    .map_err(|_| StatusCode::BAD_REQUEST)?;
                let permit: Permit =
                    serde_json::from_slice(&data).map_err(|_| StatusCode::BAD_REQUEST)?;
                let ticket = match (permit.ttl, permit.release) {
                    (Some(ttl), None) => {
                        self.store()?
                            .reserve_preview(id, ttl)
                            .await
                            .map_err(|e| match e.code {
                                goldenhoop_protocol::ErrorCode::QuotaExceeded => {
                                    StatusCode::TOO_MANY_REQUESTS
                                }
                                goldenhoop_protocol::ErrorCode::InvalidRequest => {
                                    StatusCode::BAD_REQUEST
                                }
                                _ => UNAVAILABLE,
                            })?
                    }
                    (None, Some(t)) => {
                        self.store()?
                            .release_preview(id, t)
                            .await
                            .map_err(|_| FORBIDDEN)?;
                        None
                    }
                    _ => return Err(StatusCode::BAD_REQUEST),
                };
                return Ok(Json(ticket).into_response());
            }
            return Ok(Json(self.caller).into_response());
        }
        if command {
            if paired {
                let key = self.caller.as_ref().ok_or(FORBIDDEN)?;
                let sid = Uuid::parse_str(parts[2]).map_err(|_| FORBIDDEN)?;
                let replay = goldenhoop_control::http::idempotency_key(req.headers())
                    .map_err(|_| StatusCode::BAD_REQUEST)?;
                if let Err(e) = self
                    .store()?
                    .admit_agent_run(key.id, sid, parts[3], replay)
                    .await
                {
                    return Ok(goldenhoop_control::http::HttpError::from(e).into_response());
                }
            }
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
                health["resource_policy"] = json!(1);
                health["task_feed"] = json!(1);
                if self.caller.is_none() && self.principal.is_none() {
                    health["current_inventory"] = json!(1);
                }
                if config.dev.as_ref().is_some_and(|h| h.has_workflow()) {
                    health["workflow"] = json!(1);
                    health["teams"] = json!(1);
                }
                if let Some(revision) = option_env!("GOLDENHOOP_BUILD_REVISION") {
                    health["build_revision"] = json!(revision);
                }
                health["agent_pairing"] = json!(1);
                if config.dev.as_ref().is_some_and(|hub| hub.qemu.is_some()) {
                    health["qemu"] = json!(1);
                }
                let active = self.store()?.runtime_profiles().await.unwrap_or_default();
                health["profiles_ready"] = json!(
                    active
                        .iter()
                        .filter(|p| p.availability == goldenhoop_protocol::Availability::Available)
                        .map(|p| &p.id)
                        .collect::<Vec<_>>()
                );
                let missing_profiles = self.members[0]
                    .profiles
                    .iter()
                    .filter(|id| {
                        !active.iter().any(|p| {
                            &p.id == *id
                                && p.availability == goldenhoop_protocol::Availability::Available
                        })
                    })
                    .collect::<Vec<_>>();
                health["profiles_missing"] = json!(missing_profiles);
                health["worker_ready"] =
                    json!(missing_profiles.is_empty() && !self.members[0].profiles.is_empty());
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
            "/v1/workbench/tasks" => self.task_page(config, req.uri()).await?,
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
    #[test]
    fn only_an_exact_revision_activates_a_pinned_control() {
        let id = "a".repeat(40);
        assert!(super::validate_build(None, None).is_ok());
        assert!(super::validate_build(Some(&id), Some(&id)).is_ok());
        assert!(super::validate_build(None, Some(&id)).is_err());
        assert!(super::validate_build(Some(&id), Some(&"b".repeat(40))).is_err());
        assert!(super::validate_build(Some("main"), Some("main")).is_err());
    }

    use super::*;
    use goldenhoop_protocol::*;
    use goldenhoop_store::{Store, WorkerRegistration, WorkerRole};
    include!("workflow_checks.rs");
    include!("team_checks.rs");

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
            .header("x-goldenhoop-console", "1")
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

    async fn test_version_copy(api: &Router, store: &Store, admin: &str, reader: &str) {
        use sha2::{Digest, Sha256};
        let (status,w)=call(api,admin,Method::POST,"/v1/dev-workspaces",
            json!({"name":"sample-project","environment":"python","network":"allowlist","startup":"echo boot"})).await;
        assert_eq!(status, StatusCode::CREATED);
        let source = w["id"].as_str().unwrap();
        let archive = b"opaque-bytes";
        let sha = format!("{:x}", Sha256::digest(archive));
        let db = store.development_catalog().unwrap();
        sqlx::query("INSERT INTO revisions(id,version,sha,created,archive) VALUES($1,1,$2,$3,$4)")
            .bind(source)
            .bind(&sha)
            .bind(chrono::Utc::now().to_rfc3339())
            .bind(&archive[..])
            .execute(&db)
            .await
            .unwrap();
        let endpoint = format!("/v1/sandboxes/{source}");
        let copy = json!({"version":1,"sha256":sha,"name":"sample-copy"});
        assert_eq!(
            call(
                api,
                reader,
                Method::GET,
                &format!("{endpoint}/versions"),
                Value::Null
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            call(
                api,
                reader,
                Method::POST,
                &format!("{endpoint}/clone"),
                copy.clone()
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        let mut invalid = copy.clone();
        invalid["sha256"] = json!("0".repeat(64));
        assert_eq!(
            call(
                api,
                admin,
                Method::POST,
                &format!("{endpoint}/clone"),
                invalid
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
        let (status, created) =
            call(api, admin, Method::POST, &format!("{endpoint}/clone"), copy).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let id = created["id"].as_str().unwrap();
        assert_ne!(source, id);
        assert_eq!(created["state"], "stopped");
        assert_eq!(created["generation"], 0);
        let url = format!("/v1/dev-workspaces/{id}");
        let (_, current) = call(api, admin, Method::GET, &url, Value::Null).await;
        assert_eq!(current["workspace"]["settings"]["network"], "offline");
        assert_eq!(current["workspace"]["settings"]["startup"], "");
        assert_eq!(current["versions"][0]["sha256"], sha);
        let response = api
            .clone()
            .oneshot(
                Request::get(format!("/v1/sandboxes/{id}/versions/1"))
                    .header(header::AUTHORIZATION, format!("Bearer {admin}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::ETAG], format!("\"{sha}\""));
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 128)
                .await
                .unwrap(),
            &archive[..]
        );
        for target in [id, source] {
            assert_eq!(
                call(
                    api,
                    admin,
                    Method::DELETE,
                    &format!("/v1/dev-workspaces/{target}"),
                    Value::Null
                )
                .await
                .0,
                StatusCode::NO_CONTENT
            );
        }
    }

    async fn personal_config(api: &Router, store: &Store, admin: &str, reader: &str) {
        let id = Uuid::new_v4();
        let path = format!("/v1/sandbox-presets/{id}");
        let mut definition = json!({"name":"dev","expected_version":0,"definition":{"environment":"python",
            "name":"do not reuse","variables":{"MODE":"debug"}}});
        assert_eq!(
            call(api, reader, Method::PUT, &path, definition.clone())
                .await
                .0,
            StatusCode::FORBIDDEN
        );
        let (status, first) = call(api, admin, Method::PUT, &path, definition.clone()).await;
        assert_eq!(status, StatusCode::CREATED, "{first}");
        assert_eq!(first["definition"]["name"], "");
        assert_eq!(first["definition"]["template_variables"]["MODE"], "debug");
        assert_eq!(first["definition"]["variables"], json!({}));
        assert_eq!(
            call(api, reader, Method::GET, &path, Value::Null).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            call(api, admin, Method::PUT, &path, definition.clone())
                .await
                .0,
            StatusCode::CONFLICT
        );
        definition["expected_version"] = json!(1);
        definition["definition"]["variables"]["MODE"] = json!("info");
        assert_eq!(
            call(api, admin, Method::PUT, &path, definition.clone())
                .await
                .0,
            StatusCode::CREATED
        );
        let (_, history) = call(api, admin, Method::GET, &path, Value::Null).await;
        assert_eq!(history["items"][0]["version"], 2);
        assert_eq!(
            history["items"][1]["definition"]["template_variables"]["MODE"],
            "debug"
        );
        assert_eq!(
            call(
                api,
                admin,
                Method::DELETE,
                &format!("{path}/1"),
                Value::Null
            )
            .await
            .0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            call(
                api,
                admin,
                Method::DELETE,
                &format!("{path}/2"),
                Value::Null
            )
            .await
            .0,
            StatusCode::NO_CONTENT
        );
        let team = format!("/v1/sandbox-presets/{}", Uuid::new_v4());
        definition["expected_version"] = json!(0);
        definition["team"] = json!(true);
        assert_eq!(
            call(api, admin, Method::PUT, &team, definition.clone())
                .await
                .0,
            StatusCode::CREATED
        );
        assert_eq!(
            call(api, reader, Method::GET, &team, Value::Null).await.0,
            StatusCode::OK
        );
        let path = "/v1/sandbox-connections";
        let key = "example-synthetic-test-value";
        let payload = json!({"host":"api.example.org","name":"read","prefix":"/v1/projects","methods":["GET"],"secret":key});
        assert_eq!(
            call(api, reader, Method::POST, path, payload.clone())
                .await
                .0,
            StatusCode::FORBIDDEN
        );
        let (s, record) = call(api, admin, Method::POST, path, payload).await;
        assert_eq!(s, StatusCode::CREATED, "{record}");
        let target: Uuid = serde_json::from_value(record["id"].clone()).unwrap();
        assert!(!record.to_string().contains(key));
        let catalog = call(api, admin, Method::GET, path, Value::Null).await.1;
        assert_eq!(catalog["items"], json!([record]));
        assert!(!catalog.to_string().contains(key));
        let db = store.development_catalog().unwrap();
        let data: String = sqlx::query_scalar("SELECT sealed FROM sandbox_connections")
            .fetch_one(&db)
            .await
            .unwrap();
        assert!(!data.contains(key));
        definition["definition"]["connections"] = json!({"DATA_URL":target});
        assert!(
            call(
                api,
                admin,
                Method::PUT,
                &format!("/v1/sandbox-presets/{}", Uuid::new_v4()),
                definition
            )
            .await
            .0
            .is_client_error()
        );
        let unauthorized = store
            .sandbox_connection_target(store.installation_id(), Uuid::new_v4(), target)
            .await;
        assert!(unauthorized.is_err());
        assert_eq!(
            call(
                api,
                admin,
                Method::DELETE,
                &format!("{path}/{target}"),
                Value::Null
            )
            .await
            .0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            call(api, admin, Method::GET, path, Value::Null).await.1["items"],
            json!([])
        );
    }

    // The existing shared-control test runs against an isolated PostgreSQL
    // installation. Use two independent accounts, not two grants of the same
    // principal. A new session must keep workspace ownership after rotation.
    async fn account_isolation(api: &Router, admin: &str, store: &Store) {
        let email = "developer@example.test";
        let create = |email: &str| json!({"email":email});
        let (s, created) = call(
            api,
            admin,
            Method::POST,
            "/console/auth/create",
            create(email),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        let id = created["user"]["id"].clone();
        let login = json!({"email":email,"password":created["temporary_password"],"new_password":"a long fixture password"});
        let (s, user) = call(api, "", Method::POST, "/console/auth/login", login).await;
        assert_eq!(s, StatusCode::OK);
        let first = user["session"].as_str().unwrap();
        let project = json!({"name":"my-project","environment":"python","network":"offline"});
        assert_eq!(
            call(
                api,
                first,
                Method::POST,
                "/v1/dev-workspaces",
                project.clone()
            )
            .await
            .0,
            FORBIDDEN
        );
        assert_eq!(
            call(api, first, Method::GET, "/console/auth/admin", Value::Null)
                .await
                .0,
            FORBIDDEN
        );
        assert_eq!(
            call(
                api,
                admin,
                Method::POST,
                "/console/auth/update",
                json!({"id":id,"role":"developer","enabled":true})
            )
            .await
            .0,
            StatusCode::OK
        );
        assert_eq!(
            call(api, first, Method::GET, "/healthz", Value::Null)
                .await
                .0,
            StatusCode::UNAUTHORIZED
        );
        let credentials = json!({"email":email,"password":"a long fixture password"});
        let (s, user) = call(
            api,
            "",
            Method::POST,
            "/console/auth/login",
            credentials.clone(),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        let token = user["session"].as_str().unwrap();
        assert_eq!(
            call(
                api,
                token,
                Method::GET,
                "/v1/sandbox-inventory?view=current",
                Value::Null
            )
            .await
            .0,
            FORBIDDEN
        );
        for path in [
            "/v1/sandbox-inventory",
            "/v1/sandboxes/catalog",
            "/v1/profiles",
            "/v1/capabilities",
        ] {
            assert_eq!(
                call(api, token, Method::GET, path, Value::Null).await.0,
                StatusCode::OK,
                "{path}"
            );
        }
        for path in [
            "/v1/sandboxes",
            "/v1/api-keys",
            "/v1/overview",
            "/v1/qemu/images",
            "/console/auth/admin",
        ] {
            assert_eq!(
                call(api, token, Method::GET, path, Value::Null).await.0,
                FORBIDDEN,
                "{path}"
            );
        }
        let (_, access) = call(api, token, Method::GET, "/v1/capabilities", Value::Null).await;
        assert_eq!(access["administrator"], false);
        assert_eq!(access["global_access"], false);
        assert!(
            access["actions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["id"] == "sandbox_launch" && x["authorized"] == true)
        );
        let (s, created) = call(api, token, Method::POST, "/v1/dev-workspaces", project).await;
        assert_eq!(s, StatusCode::CREATED);
        let pid = created["id"].as_str().unwrap();
        let (_, other) = call(
            api,
            admin,
            Method::POST,
            "/console/auth/create",
            create("other@example.test"),
        )
        .await;
        let (_,second)=call(api,"",Method::POST,"/console/auth/login",json!({"email":"other@example.test","password":other["temporary_password"],"new_password":"a second long fixture password"})).await;
        let viewer = second["session"].as_str().unwrap();
        let (s, empty) = call(
            api,
            viewer,
            Method::GET,
            "/v1/sandbox-inventory",
            Value::Null,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(empty["items"], json!([]));
        assert_eq!(
            call(
                api,
                viewer,
                Method::GET,
                &format!("/v1/sandboxes/{pid}/binding"),
                Value::Null
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
        let owner: Uuid = serde_json::from_value(id.clone()).unwrap();
        let other: Uuid = serde_json::from_value(other["user"]["id"].clone()).unwrap();
        let (state, inventory) = call(
            api,
            admin,
            Method::GET,
            "/v1/sandbox-inventory?view=current",
            Value::Null,
        )
        .await;
        assert_eq!(state, StatusCode::OK);
        let member = inventory["current"]["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["binding"]["id"] == pid)
            .unwrap();
        assert_eq!(member["label"], email);
        assert_eq!(member["owner"], id);
        assert!(member.get("settings").is_none() && member.get("variables").is_none());
        check_direct_sharing(api, store, admin, token, owner, viewer).await;
        team_checks(api, store, admin, token, owner, viewer, other).await;
        disk_recipient_test(store, owner, other, token, viewer).await;
        let extra = Uuid::new_v4();
        let sha = "1".repeat(64);
        let mut access = store.disk_access(extra, &sha).await.unwrap();
        access.grants.push(goldenhoop_store::DiskGrant {
            user_id: owner,
            can_use: true,
            can_snapshot: true,
        });
        store
            .replace_disk_access(extra, &sha, access)
            .await
            .unwrap();
        assert!(
            store
                .disk_grant(extra, &sha, owner)
                .await
                .unwrap()
                .is_some()
        );
        let path = format!("/v1/resource-policy/disabled/{owner}");
        assert_eq!(
            call(api, admin, Method::GET, &path, Value::Null).await.0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            call(api, token, Method::GET, "/v1/resource-policy", Value::Null)
                .await
                .0,
            FORBIDDEN
        );
        let (_, new) = call(api, "", Method::POST, "/console/auth/login", credentials).await;
        let renewed = new["session"].as_str().unwrap();
        let (s, list) = call(
            api,
            renewed,
            Method::GET,
            "/v1/sandbox-inventory",
            Value::Null,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(list["items"][0]["binding"]["id"], pid);
        assert_eq!(
            call(
                api,
                admin,
                Method::POST,
                "/console/auth/update",
                json!({"id":id,"role":"viewer","enabled":false})
            )
            .await
            .0,
            StatusCode::OK
        );
        assert!(
            store
                .disk_access(extra, &sha)
                .await
                .unwrap()
                .grants
                .is_empty()
        );
        let (status, resources) = call(api, admin, Method::GET, &path, Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            resources["workspaces"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w["id"] == pid && w.get("settings").is_none())
        );
        assert_eq!(
            call(
                api,
                admin,
                Method::POST,
                "/console/auth/update",
                json!({"id":id,"role":"developer","enabled":true})
            )
            .await
            .0,
            StatusCode::OK
        );
        assert!(
            store
                .disk_grant(extra, &sha, owner)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            call(api, admin, Method::GET, &path, Value::Null).await.0,
            StatusCode::CONFLICT
        );
        for session in [token, renewed] {
            assert_eq!(
                call(api, session, Method::GET, "/healthz", Value::Null)
                    .await
                    .0,
                StatusCode::UNAUTHORIZED
            );
        }
        assert_eq!(
            call(api, viewer, Method::POST, "/console/auth/logout", json!({}))
                .await
                .0,
            StatusCode::OK
        );
    }

    async fn disk_recipient_test(
        store: &Store,
        owner: Uuid,
        other: Uuid,
        session: &str,
        viewer: &str,
    ) {
        use goldenhoop_store::{DiskAccess, DiskGrant};
        let image = Uuid::new_v4();
        let sha = "b".repeat(64);
        let access = |user_id, can_use, can_snapshot| DiskAccess {
            sha256: sha.clone(),
            revision: 0,
            grants: vec![DiskGrant {
                user_id,
                can_use,
                can_snapshot,
            }],
        };
        for invalid in [
            access(other, true, false),
            access(owner, false, true),
            access(Uuid::nil(), true, false),
            access(Uuid::new_v4(), true, true),
        ] {
            assert_eq!(
                store
                    .replace_disk_access(image, &sha, invalid)
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::InvalidRequest
            );
        }
        let mut p = store
            .replace_disk_access(image, &sha, access(owner, true, false))
            .await
            .unwrap();
        assert_eq!(p.revision, 1);
        assert!(
            store
                .disk_grant(image, &sha, other)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .disk_grant(Uuid::new_v4(), &sha, owner)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .disk_grant(image, &"c".repeat(64), owner)
                .await
                .is_err()
        );
        assert!(
            !store
                .disk_grant(image, &sha, owner)
                .await
                .unwrap()
                .unwrap()
                .can_snapshot
        );
        assert_eq!(
            store
                .replace_disk_access(image, &sha, access(owner, true, true))
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        p.grants[0].can_snapshot = true;
        p = store.replace_disk_access(image, &sha, p).await.unwrap();
        assert!(
            store
                .disk_grant(image, &sha, owner)
                .await
                .unwrap()
                .unwrap()
                .can_snapshot
        );
        let project = Uuid::new_v4();
        let lease = Uuid::new_v4();
        let env = qemu::environment(image);
        let db = store.development_catalog().unwrap();
        let record = json!({"id":project,"lease":lease,"settings":{"environment":env,"temporary":false,"machine":true}});
        sqlx::query(
            "INSERT INTO workspaces(id,owner,name,record) VALUES($1,$2,'granted-version',$3)",
        )
        .bind(project.to_string())
        .bind(owner.to_string())
        .bind(record.to_string())
        .execute(&db)
        .await
        .unwrap();
        let mut r = CreateSandbox::new(qemu::CONSOLE, format!("{env}@sha256:{sha}"));
        r.metadata
            .insert(qemu::ADMIN_TRIAL.into(), project.to_string());
        let mut profile = store
            .runtime_profiles()
            .await
            .unwrap()
            .into_iter()
            .next()
            .unwrap();
        profile.availability = Availability::Available;
        profile.id = qemu::CONSOLE.into();
        profile.placement = Placement::Kubernetes;
        profile.isolation = Isolation::Qemu;
        let key = format!("dev-{project}-{lease}");
        r.metadata
            .insert(qemu::DISK.into(), format!("{project}/{}", Uuid::new_v4()));
        assert_eq!(
            store
                .admit_sandbox(&profile, &r, &key)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Forbidden
        );
        r.metadata
            .insert(qemu::DISK.into(), format!("{project}/{lease}"));
        // The workbench recorded an offline desktop. An injected web
        // marker cannot change that authorization in a raw allocation.
        r.metadata
            .insert(qemu::WEB_WORKSPACE.into(), project.to_string());
        assert_eq!(
            store
                .admit_sandbox(&profile, &r, &key)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Forbidden
        );
        r.metadata.remove(qemu::WEB_WORKSPACE);
        // An approved full-machine copy never authorizes a second disk,
        // a memory overlay, or a different workspace lease.
        for ticket in [
            format!("{project}/{lease}"),
            format!("{project}/{}", Uuid::new_v4()),
        ] {
            r.metadata.insert(qemu::WINDOWS_LAYER.into(), ticket);
            assert_eq!(
                store
                    .admit_sandbox(&profile, &r, &key)
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::Forbidden
            );
            r.metadata.remove(qemu::WINDOWS_LAYER);
        }
        let scope = goldenhoop_store::capacity::Scope {
            owner,
            project,
            template: env.clone(),
        };
        let sid = store
            .admit_scoped(&profile, &r, &key, Some(&scope))
            .await
            .unwrap()
            .0
            .sandbox
            .id;
        sqlx::query("UPDATE workspaces SET sandbox=$1 WHERE id=$2")
            .bind(sid.to_string())
            .bind(project.to_string())
            .execute(&db)
            .await
            .unwrap();
        let mut vm = store.sandbox(sid).await.unwrap().sandbox;
        let previous = vm.expires_at;
        vm.state = SandboxState::Running;
        let active = json!({"id":project,"owner":owner,"generation":1,"sandbox":sid,"ready":true,"settings":{"environment":env}});
        sqlx::query("UPDATE workspaces SET record=$1 WHERE id=$2")
            .bind(active.to_string())
            .bind(project.to_string())
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("UPDATE sandboxes SET state='running',payload=$1 WHERE id=$2")
            .bind(serde_json::to_string(&vm).unwrap())
            .bind(sid.to_string())
            .execute(&db)
            .await
            .unwrap();
        assert!(
            store
                .renew_vm(&scope, sid, 2, previous, 900, 86400)
                .await
                .is_err()
        );
        assert!(
            store
                .renew_vm(&scope, sid, 1, previous, 900, 30)
                .await
                .is_err()
        );
        let next = store
            .renew_vm(&scope, sid, 1, previous, 900, 86400)
            .await
            .unwrap();
        assert_eq!(next, previous + chrono::Duration::minutes(15));
        assert_eq!(
            store
                .renew_vm(&scope, sid, 1, previous, 900, 86400)
                .await
                .unwrap(),
            next
        );
        assert!(
            store
                .renew_vm(&scope, sid, 1, previous, 1200, 86400)
                .await
                .is_err()
        );
        assert_eq!(store.sandbox(sid).await.unwrap().sandbox.expires_at, next);
        let times: String =
            sqlx::query_scalar("SELECT record::jsonb->>'expires_at' FROM workspaces WHERE id=$1")
                .bind(project.to_string())
                .fetch_one(&db)
                .await
                .unwrap();
        assert_eq!(
            times.parse::<chrono::DateTime<chrono::Utc>>().unwrap(),
            next
        );
        sqlx::query("UPDATE workspaces SET record=$1 WHERE id=$2")
            .bind(record.to_string())
            .bind(project.to_string())
            .execute(&db)
            .await
            .unwrap();
        let initial = store.authenticate_api_key(session).await.unwrap();
        assert!(store.permits_private_run(&initial, sid).await.unwrap());
        assert!(
            !store
                .permits_private_run(&store.authenticate_api_key(viewer).await.unwrap(), sid)
                .await
                .unwrap()
        );
        p.grants.clear();
        store.replace_disk_access(image, &sha, p).await.unwrap();
        assert!(!store.permits_private_run(&initial, sid).await.unwrap());
        assert_ne!(
            initial.resources,
            store.api_key(initial.id).await.unwrap().resources
        );
        sqlx::query("DELETE FROM workspaces WHERE id=$1")
            .bind(project.to_string())
            .execute(&db)
            .await
            .unwrap();
    }

    async fn private_disk_scope(
        api: &Router,
        store: &Store,
        profile: &RuntimeProfile,
        member: &str,
        admin: &str,
    ) {
        let logical = Uuid::new_v4();
        let lease = Uuid::new_v4();
        let env = qemu::environment(Uuid::new_v4());
        let mut vm = profile.clone();
        vm.id = qemu::CONSOLE.into();
        vm.isolation = Isolation::Qemu;
        let mut req = CreateSandbox::new(qemu::CONSOLE, format!("{env}@sha256:{}", "a".repeat(64)));
        req.metadata
            .insert(qemu::ADMIN_TRIAL.into(), logical.to_string());
        let admission = format!("dev-{logical}-{lease}");
        let pool = store.development_catalog().unwrap();
        let record = json!({"id":logical,"owner":store.installation_id(),"lease":lease,"version":0,"ready":false,"settings":{"name":"review","environment":env,"temporary":true}});
        sqlx::query("INSERT INTO workspaces(id,owner,name,record) VALUES($1,$2,'review',$3)")
            .bind(logical.to_string())
            .bind(Uuid::new_v4().to_string())
            .bind(record.to_string())
            .execute(&pool)
            .await
            .unwrap();
        // A valid-looking label from a different project or a stale lease cannot authorize a run.
        assert_eq!(
            store
                .admit_sandbox(&vm, &req, &admission)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Forbidden
        );
        sqlx::query("UPDATE workspaces SET owner=$1 WHERE id=$2")
            .bind(store.installation_id().to_string())
            .bind(logical.to_string())
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            store
                .admit_sandbox(&vm, &req, &Uuid::new_v4().to_string())
                .await
                .unwrap_err()
                .code,
            ErrorCode::Forbidden
        );
        let (created, fresh) = store.admit_sandbox(&vm, &req, &admission).await.unwrap();
        assert!(fresh);
        assert!(!store.admit_sandbox(&vm, &req, &admission).await.unwrap().1);
        let sid = created.sandbox.id;
        assert!(store.private_review(sid).await.unwrap());
        let path = format!("/v1/sandboxes/{sid}");
        assert_eq!(
            call(api, member, Method::GET, &path, Value::Null).await.0,
            FORBIDDEN
        );
        assert_eq!(
            call(api, admin, Method::GET, &path, Value::Null).await.0,
            StatusCode::OK
        );
        for path in ["/v1/sandboxes", "/v1/sandbox-overview"] {
            let (s, page) = call(api, member, Method::GET, path, Value::Null).await;
            assert_eq!(s, StatusCode::OK);
            assert!(!page.to_string().contains(&sid.to_string()));
        }
    }

    async fn test_resource_policy(api: &Router, store: &Store, admin: &str, guest: &str) {
        use goldenhoop_protocol::capacity::Supply;
        let path = "/v1/resource-policy";
        assert_eq!(
            call(api, guest, Method::GET, path, Value::Null).await.0,
            FORBIDDEN
        );
        let now = chrono::Utc::now().timestamp();
        store
            .record_supply(
                &Supply {
                    nodes: 1,
                    sampled_at: now,
                    cpu_millis: 12000,
                    memory_mib: 24000,
                    observed_free_cpu: 12000,
                    observed_free_memory_mib: 24000,
                    pod_slots: 110,
                    storage_known: true,
                    free_mib: 1024 * 1024,
                    ..Default::default()
                },
                &[],
            )
            .await
            .unwrap();
        let (s, view) = call(api, admin, Method::GET, path, Value::Null).await;
        assert_eq!(s, StatusCode::OK, "{view}");
        assert_eq!(view["automatic"]["cpu_millis"], 10000);
        let input = json!({"installation_id":store.installation_id(),"expected_revision":view["revision"],
            "policy":{"global":{"viewers":1},"users":{store.installation_id().to_string():{"workspaces":0}},"templates":{"python":{"sandboxes":0}}}});
        let (s, after) = call(api, admin, Method::PUT, path, input.clone()).await;
        assert_eq!(s, StatusCode::OK, "{after}");
        assert_eq!(after["policy"], input["policy"]);
        assert_eq!(
            call(api, admin, Method::PUT, path, input.clone()).await.0,
            StatusCode::OK
        );
        let mut stale = input.clone();
        stale["policy"]["global"]["viewers"] = json!(2);
        assert_eq!(
            call(api, admin, Method::PUT, path, stale).await.0,
            StatusCode::CONFLICT
        );
        let (_, catalog) = call(
            api,
            admin,
            Method::GET,
            "/v1/sandboxes/catalog",
            Value::Null,
        )
        .await;
        let py = catalog["environments"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["name"] == "python")
            .unwrap();
        assert_eq!(py["capacity"]["remaining"]["sandboxes"], 0);
        assert_eq!(py["capacity"]["remaining"]["workspaces"], 0);
        let active = store.installation_quota().await.unwrap().used.sandboxes;
        assert!(active >= 2);
        let sid = Uuid::new_v4();
        let db = store.development_catalog().unwrap();
        let job_1 = Uuid::new_v4();
        let job_2 = Uuid::new_v4();
        let alternate = Uuid::new_v4();
        let now_dt = chrono::Utc::now();
        for (id, run) in [(job_1, sid), (job_2, alternate)] {
            let data = json!({"actor":null,"command":{"argv":["not-in-the-feed"]},"job":{"id":id,"sandbox_id":run,"title":"job",
               "project":"project","agent":"development","phase":"succeeded","priority":1,"preemptible":false,
               "revision":1,"created_at":now_dt,"updated_at":now_dt,"next_at":null,"interval_seconds":null,
               "runs":1,"completed":1,"attempts":[],"elapsed_ms":13,"reason":null,"approval":false,"command_sha256":"9".repeat(64)}});
            sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2)")
                .bind(format!("job-v1.{id}"))
                .bind(data.to_string())
                .execute(&db)
                .await
                .unwrap();
        }
        let (s, a) = call(
            api,
            admin,
            Method::GET,
            "/v1/workbench/tasks?limit=1",
            Value::Null,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(a["items"].as_array().unwrap().len(), 1);
        assert!(!a.to_string().contains("not-in-the-feed"));
        let cursor = a["next_cursor"].as_str().unwrap();
        let (s, b) = call(
            api,
            admin,
            Method::GET,
            &format!("/v1/workbench/tasks?limit=1&after={cursor}"),
            Value::Null,
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert!(b["items"][0]["id"].is_string());
        assert_ne!(a["items"][0]["id"], b["items"][0]["id"]);
        assert!(b["next_cursor"].is_null());
        let mine = store
            .task_commands(&KeyResources::Sandboxes([sid].into()), (i64::MAX, ""), 5)
            .await
            .unwrap();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].1.id, job_1);
        let mut dispatch = goldenhoop_store::disk_queue::Dispatch {
            id: Uuid::new_v4(),
            intent: Uuid::new_v4(),
            actor: store.installation_id(),
            project: sid,
            phase: "queued".into(),
            updated: now,
            worker: None,
            observed: None,
            due: now,
        };
        store.record_disk_task(&dispatch, true).await.unwrap();
        assert!(store.due_disks(now - 1, 8).await.unwrap().is_empty());
        assert_eq!(store.due_disks(now, 8).await.unwrap(), [dispatch.clone()]);
        dispatch.worker = Some(Uuid::new_v4());
        dispatch.phase = "copying".into();
        dispatch.observed = Some(now + 5);
        store.record_disk_task(&dispatch, true).await.unwrap();
        assert_eq!(
            store
                .disk_observations(store.installation_id(), &[dispatch.id])
                .await
                .unwrap(),
            [dispatch.clone()]
        );
        assert!(
            store
                .disk_observations(sid, &[dispatch.id])
                .await
                .unwrap()
                .is_empty()
        );
        let mut stale = dispatch.clone();
        stale.intent = Uuid::new_v4();
        assert!(store.record_disk_task(&stale, false).await.is_err());
        dispatch.phase = "ready".into();
        store.record_disk_task(&dispatch, false).await.unwrap();
        assert!(store.due_disks(now + 60, 8).await.unwrap().is_empty());
        let preview = store.reserve_preview(sid, 60).await.unwrap().unwrap();
        assert!(
            store
                .release_preview(Uuid::new_v4(), preview)
                .await
                .is_err()
        );
        store.release_preview(sid, preview).await.unwrap();
        assert_eq!(
            store.capacity_usage().await.unwrap().installation.previews,
            0
        );
        let viewer = store.reserve_viewer(sid).await.unwrap().unwrap();
        assert_eq!(
            store.reserve_viewer(Uuid::new_v4()).await.unwrap_err().code,
            ErrorCode::QuotaExceeded
        );
        store.renew_viewer(viewer).await.unwrap();
        store.release_viewer(viewer).await.unwrap();
        assert!(store.renew_viewer(viewer).await.is_err());
        assert!(store.reserve_viewer(sid).await.is_ok());
        assert_eq!(
            store.installation_quota().await.unwrap().used.sandboxes,
            active
        );
        // Read a former small batch alongside a wider submission after the
        // schema upgrade, and ensure the legacy endpoint is still bounded.
        let mut sample = CreateSandbox::new(
            "kubernetes-gvisor",
            format!("example.org/agent@sha256:{}", "a".repeat(64)),
        );
        sample.resources = ResourceLimits {
            cpu_millis: 250,
            memory_bytes: 256 << 20,
            pids: 64,
        };
        let raw = json!({"template":sample,"replicas":17});
        assert_eq!(
            call(api, admin, Method::POST, "/v1/sandbox-batches", raw.clone())
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
        let (s, b) = call(
            api,
            admin,
            Method::POST,
            "/v1/workbench/sandbox-batches",
            raw,
        )
        .await;
        assert_eq!(s, StatusCode::ACCEPTED, "{b}");
        assert_eq!(b["members"].as_array().unwrap().len(), 17);
        assert_eq!(
            store
                .sandbox_batch(serde_json::from_value(b["id"].clone()).unwrap())
                .await
                .unwrap()
                .members
                .len(),
            17
        );
    }
    #[tokio::test]
    #[ignore = "requires a disposable PostgreSQL database"]
    async fn single_authority_roundtrip() {
        let url = std::env::var("GOLDENHOOP_TEST_PLANE_URL").unwrap();
        let store = Store::open_postgres(&url).await.unwrap();
        check_legacy_image_migration(&store, &url).await;
        let admin = Uuid::new_v4().to_string();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("control.json");
        let image = format!("example.org/agent@sha256:{}", "a".repeat(64));
        let root = format!("sha256:{}", "b".repeat(64));
        std::fs::write(&path,json!({"installation":store.installation_id(),"public_ip":"192.168.10.2","project_file_root":temp.path().join("flow"),
            "images":{"kubernetes-gvisor":image,"local-firecracker":root},"catalog":{"python":image}}).to_string()).unwrap();
        let api = router(
            goldenhoop_control::api::router(store.clone(), &admin).unwrap(),
            store.clone(),
            &admin,
            &path,
            17893,
            Some(goldenhoop_credentials::VaultKey::from_bytes([37; 32])),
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
        assert_eq!(health["current_inventory"], 1);
        let (status, live) = call(
            &api,
            &admin,
            Method::GET,
            "/v1/sandbox-inventory?view=current",
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(live["current"]["sandboxes"].is_array() && live["current"]["desktops"].is_array());
        let (status, normal) = call(
            &api,
            &admin,
            Method::GET,
            "/v1/sandbox-inventory",
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(normal.get("current").is_none());
        for path in [
            "/v1/overview",
            "/v1/capabilities",
            "/v1/activity",
            "/v1/api-keys",
            "/v1/dev-workspaces",
            "/v1/sandboxes/catalog",
            "/v1/sandbox-inventory",
            "/v1/sandbox-presets",
            "/v1/workbench/tasks",
            "/v1/sandbox-connections",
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
        let policies = "/v1/sandbox-network";
        project_storage_check(&api, &admin, &user.token, &store).await;
        let tune =
            json!({"expected_revision":0,"add":["packages.example.org"],"remove":["pypi.org"]});
        assert_eq!(
            call(&api, &user.token, Method::PUT, policies, tune.clone())
                .await
                .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            call(
                &api,
                &admin,
                Method::PUT,
                policies,
                json!({"expected_revision":0,"add":["127.0.0.1"]})
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            call(&api, &admin, Method::PUT, policies, tune.clone())
                .await
                .0,
            StatusCode::OK
        );
        assert_eq!(
            call(&api, &admin, Method::PUT, policies, tune).await.0,
            StatusCode::CONFLICT
        );
        let (_, catalog) = call(
            &api,
            &admin,
            Method::GET,
            "/v1/sandboxes/catalog",
            Value::Null,
        )
        .await;
        assert!(
            catalog["allowlist"]
                .as_array()
                .unwrap()
                .contains(&json!("packages.example.org"))
        );
        assert!(
            !catalog["allowlist"]
                .as_array()
                .unwrap()
                .contains(&json!("pypi.org"))
        );
        personal_config(&api, &store, &admin, &user.token).await;
        test_version_copy(&api, &store, &admin, &user.token).await;
        for port in [5900, 31808, 31809] {
            assert_eq!(
                call(
                    &api,
                    &admin,
                    Method::POST,
                    &format!("/v1/sandboxes/{}/preview", Uuid::new_v4()),
                    json!({"action":"open","port":port})
                )
                .await
                .0,
                StatusCode::FORBIDDEN
            );
        }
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
            Some(goldenhoop_credentials::VaultKey::from_bytes([37; 32])),
        )
        .await
        .unwrap();
        let (_, items) = call(&api, &admin, Method::GET, "/v1/dev-workspaces", Value::Null).await;
        assert_eq!(items["items"].as_array().unwrap().len(), 1);
        assert_eq!(store.installation_quota().await.unwrap().used.sandboxes, 2);
        let (_, effective) = call(
            &api,
            &admin,
            Method::GET,
            "/v1/sandbox-network",
            Value::Null,
        )
        .await;
        assert_eq!(effective["revision"], 1);
        assert_eq!(effective["added"], json!(["packages.example.org"]));
        assert_eq!(effective["removed"], json!(["pypi.org"]));
        let key = store
            .issue_api_key(
                &CreateApiKey {
                    permissions: [
                        KeyPermission::Read,
                        KeyPermission::Write,
                        KeyPermission::Execute,
                    ]
                    .into(),
                    resources: KeyResources::All,
                    expires_at: chrono::Utc::now() + chrono::Duration::minutes(15),
                },
                Uuid::new_v4(),
            )
            .await
            .unwrap();
        private_disk_scope(
            &api,
            &store,
            &reg("kubernetes-gvisor", Isolation::Gvisor).profiles[0],
            &key.token,
            &admin,
        )
        .await;
        // Both private disk cases admit pending sandbox records in this
        // disposable database, after the empty and restored quota assertions.
        account_isolation(&api, &admin, &store).await;
        let order = Uuid::new_v4();
        let unstarted = Uuid::new_v4();
        let image = Uuid::new_v4();
        let actor = store.installation_id();
        let rec = json!({"id":unstarted,"owner":actor,"generation":0,"version":0,"settings":{"machine":true,"environment":qemu::environment(image)}});
        let order_key = format!("disk-{order}");
        let fp = "f".repeat(64);
        store
            .claim_workspace(
                actor,
                unstarted,
                "cancel-placeholder",
                &rec.to_string(),
                &order_key,
                &fp,
            )
            .await
            .unwrap();
        assert!(
            kube.release_cancelled_disk(actor, order, unstarted, Uuid::new_v4())
                .await
                .is_err()
        );
        assert!(
            kube.release_cancelled_disk(actor, order, Uuid::new_v4(), image)
                .await
                .is_err()
        );
        for _ in 0..2 {
            kube.release_cancelled_disk(actor, order, unstarted, image)
                .await
                .unwrap();
        }
        assert_eq!(
            store
                .claim_workspace(
                    actor,
                    Uuid::new_v4(),
                    "cancel-placeholder",
                    &rec.to_string(),
                    &order_key,
                    &fp
                )
                .await
                .unwrap(),
            unstarted
        );
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM workspaces WHERE id=$1")
            .bind(unstarted.to_string())
            .fetch_one(&store.development_catalog().unwrap())
            .await
            .unwrap();
        assert_eq!(count, 0);
        test_resource_policy(&api, &store, &admin, &key.token).await;
        store.close().await;
        node.close().await;
        kube.close().await;
    }
}
