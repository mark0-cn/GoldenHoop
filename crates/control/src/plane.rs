//! Control API for project policy, environment planning and desktop lifecycle.
//! The shared installation dispatches native routes in-process. Federated
//! deployments use independently authenticated, installation-pinned members.
mod accounts;
mod activity;
pub(super) mod development;
mod keys;
mod live;
mod resource;
mod scheduling;
pub(crate) mod shared;
mod tasks;
mod vm_images;
use crate::gateway::{Config, Error, FORBIDDEN, Instance, Kind, OFFLINE, START, forward, open};
use axum::{
    Json, Router,
    body::Body,
    http::{HeaderMap, HeaderValue, Method, Request, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use goldenhoop_control::http::BearerAuth;
use hyper::body::Incoming;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::{
    collections::HashSet,
    net::{Ipv4Addr, SocketAddrV4},
    path::Path,
    sync::Arc,
    time::Duration,
};
#[cfg(test)]
use tokio::net::TcpListener;
use tokio::{net::TcpStream, sync::Semaphore, time::timeout};
use tower::ServiceExt;
use uuid::Uuid;
use zeroize::Zeroizing;

const INSTALLATION: &str = "x-goldenhoop-installation";
const MAX_JSON: usize = 16 * 1024 * 1024;
const UNAVAILABLE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
type Sender = hyper::client::conn::http1::SendRequest<Body>;
type IdleReads = Arc<std::sync::Mutex<Vec<(std::time::Instant, Sender)>>>;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Unified {
    id: Uuid,
    #[serde(deserialize_with = "login")]
    auth: BearerAuth,
    members: Vec<Member>,
    #[serde(default)]
    kubernetes_only: bool,
    #[serde(skip)]
    pub(super) routing: Option<goldenhoop_store::Store>,
    #[serde(skip)]
    caller: Option<goldenhoop_protocol::ApiKey>,
    #[serde(skip)]
    principal: Option<Uuid>,
    // A console user's web traffic is governed by the application gateway.
    // This never grants raw network-policy or host network access.
    #[serde(skip)]
    browser_web: Option<development::Network>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Member {
    port: u16,
    installation: Uuid,
    profiles: Vec<String>,
    #[serde(default)]
    images: BTreeMap<String, String>,
    #[serde(default)]
    catalog: BTreeMap<String, String>,
    #[serde(default)]
    scheduled: bool,
    #[serde(deserialize_with = "credential")]
    authorization: HeaderValue,
    #[serde(skip)]
    reads: IdleReads,
    #[serde(skip)]
    pub(super) direct: Option<Router>,
}

fn login<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BearerAuth, D::Error> {
    let secret = Zeroizing::new(String::deserialize(d)?);
    BearerAuth::new(&secret).map_err(serde::de::Error::custom)
}

fn credential<'de, D: serde::Deserializer<'de>>(d: D) -> Result<HeaderValue, D::Error> {
    let secret = Zeroizing::new(String::deserialize(d)?);
    BearerAuth::new(&secret).map_err(serde::de::Error::custom)?;
    let mut result = HeaderValue::from_str(&format!("Bearer {}", secret.as_str()))
        .map_err(serde::de::Error::custom)?;
    result.set_sensitive(true);
    Ok(result)
}

async fn response(
    sender: &mut Sender,
    request: Request<Body>,
) -> Result<hyper::Response<Incoming>, StatusCode> {
    timeout(START, sender.send_request(request))
        .await
        .map_err(|_| UNAVAILABLE)?
        .map_err(|_| UNAVAILABLE)
}

impl Member {
    fn request(&self, method: Method, path: &str) -> Result<Request<Body>, StatusCode> {
        Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, format!("127.0.0.1:{}", self.port))
            .header(INSTALLATION, self.installation.to_string())
            .body(Body::empty())
            .map_err(|_| OFFLINE)
    }

    // Verify the installation fence on the same connection before presenting
    // the downstream credential. The API repeats the fence on the actual call.
    pub(super) async fn authorize(
        &self,
        sender: &mut Sender,
        headers: &mut HeaderMap,
    ) -> Result<(), StatusCode> {
        let check = response(sender, self.request(Method::HEAD, "/healthz")?).await?;
        let id = self.installation.to_string();
        if (headers.contains_key("x-goldenhoop-grant")
            && check
                .headers()
                .get("x-goldenhoop-grants")
                .is_none_or(|v| v != "1"))
            || check.status() != StatusCode::UNAUTHORIZED
            || check
                .headers()
                .get(INSTALLATION)
                .is_none_or(|v| v.as_bytes() != id.as_bytes())
        {
            return Err(UNAVAILABLE);
        }
        drop(check);
        timeout(START, sender.ready())
            .await
            .map_err(|_| UNAVAILABLE)?
            .map_err(|_| UNAVAILABLE)?;
        headers.insert(
            INSTALLATION,
            HeaderValue::from_str(&id).map_err(|_| OFFLINE)?,
        );
        headers.insert(header::AUTHORIZATION, self.authorization.clone());
        Ok(())
    }

    fn take_read(&self) -> Option<Sender> {
        let mut pool = self.reads.lock().ok()?;
        while let Some((since, sender)) = pool.pop() {
            if since.elapsed() < Duration::from_secs(20) && !sender.is_closed() {
                return Some(sender);
            }
        }
        None
    }

    async fn get(&self, path: &str) -> Result<Value, StatusCode> {
        self.exchange(Method::GET, path, None).await
    }

    async fn exchange<T: serde::de::DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<T, StatusCode> {
        self.member_request(method, path, body, None).await
    }

    async fn member_request<T: serde::de::DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
        grant: Option<Uuid>,
    ) -> Result<T, StatusCode> {
        let reusable = method == Method::GET && body.is_none() && grant.is_none();
        let mut req = self.request(method, path)?;
        if let Some(id) = grant {
            req.headers_mut().insert(
                "x-goldenhoop-grant",
                HeaderValue::from_str(&id.to_string()).map_err(|_| OFFLINE)?,
            );
        }
        if let Some(bytes) = body {
            *req.body_mut() = Body::from(bytes);
            req.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            req.headers_mut().insert(
                "idempotency-key",
                HeaderValue::from_str(&grant.unwrap_or_else(Uuid::new_v4).to_string())
                    .map_err(|_| OFFLINE)?,
            );
        }
        if self.direct.is_some() {
            let res = self.direct_request(req).await?;
            if !res.status().is_success() {
                return Err(res.status());
            }
            if res.status() == StatusCode::NO_CONTENT {
                return serde_json::from_value(Value::Null).map_err(|_| OFFLINE);
            }
            let body = axum::body::to_bytes(res.into_body(), MAX_JSON)
                .await
                .map_err(|_| OFFLINE)?;
            return serde_json::from_slice(&body).map_err(|_| OFFLINE);
        }
        // A sender cannot reconnect. Only the same installation-verified TCP stream
        // can skip the extra identity probe. Authentication still runs on each call.
        let cached = if reusable { self.take_read() } else { None };
        let mut sender = if let Some(mut existing) = cached
            && matches!(timeout(START, existing.ready()).await, Ok(Ok(())))
        {
            req.headers_mut()
                .insert(header::AUTHORIZATION, self.authorization.clone());
            existing
        } else {
            let mut fresh = open(self.port).await?;
            self.authorize(&mut fresh, req.headers_mut()).await?;
            fresh
        };
        let res = response(&mut sender, req).await?;
        if !res.status().is_success() {
            return Err(res.status());
        }
        if res
            .headers()
            .get(INSTALLATION)
            .is_none_or(|h| h.as_bytes() != self.installation.to_string().as_bytes())
        {
            return Err(UNAVAILABLE);
        }
        if res.status() == StatusCode::NO_CONTENT {
            return serde_json::from_value(Value::Null).map_err(|_| OFFLINE);
        }
        let body = timeout(
            START,
            axum::body::to_bytes(Body::new(res.into_body()), MAX_JSON),
        )
        .await
        .map_err(|_| UNAVAILABLE)?
        .map_err(|_| UNAVAILABLE)?;
        let decoded = serde_json::from_slice(&body).map_err(|_| OFFLINE)?;
        if reusable
            && !sender.is_closed()
            && let Ok(mut pool) = self.reads.lock()
            && pool.len() < 4
        {
            pool.push((std::time::Instant::now(), sender));
        }
        Ok(decoded)
    }
}

fn url_has_sandbox(query: &str) -> bool {
    // Decode escaped parameter names using the same form semantics as Axum.
    reqwest::Url::parse(&format!("http://localhost/?{query}"))
        .is_ok_and(|u| u.query_pairs().any(|(k, _)| k == "sandbox_id"))
}

fn merged_page(path: &str, pages: Vec<Value>, limit: usize) -> Result<Value, StatusCode> {
    let (cursor, identity) = match path {
        "/v1/sessions" => ("next_after", "/execution/id"),
        "/v1/code-contexts" => ("next_after", "/id"),
        _ => ("next_cursor", "/id"),
    };
    let mut all = BTreeMap::new();
    let mut more = false;
    for page in pages {
        more |= !page.get(cursor).ok_or(OFFLINE)?.is_null();
        let values = page["items"].as_array().ok_or(OFFLINE)?;
        for entry in values {
            let id = entry
                .pointer(identity)
                .ok_or(OFFLINE)?
                .as_str()
                .ok_or(OFFLINE)?
                .parse::<Uuid>()
                .map_err(|_| OFFLINE)?;
            if all.insert(id, entry.clone()).is_some() {
                return Err(StatusCode::CONFLICT);
            }
        }
    }
    more |= all.len() > limit;
    let items: Vec<_> = all.into_values().take(limit).collect();
    let next = if more {
        items
            .last()
            .and_then(|v| v.pointer(identity))
            .ok_or(OFFLINE)?
            .clone()
    } else {
        Value::Null
    };
    Ok(json!({"items":items,(cursor):next}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    after: Option<Uuid>,
    limit: Option<usize>,
}

fn quota_total(reports: Vec<Value>) -> Result<Value, StatusCode> {
    let mut out = json!({"aggregate":true,"limits":{},"available":{},"used":{}});
    for row in reports {
        for group in ["limits", "used", "available"] {
            let names = if group == "limits" {
                ["max_sandboxes", "cpu_cores", "memory_gib", "max_pids"]
            } else {
                ["sandboxes", "cpu_millis", "memory_bytes", "pids"]
            };
            for field in names {
                let value = row[group][field].as_u64().ok_or(OFFLINE)?;
                let total = out[group][field]
                    .as_u64()
                    .unwrap_or(0)
                    .checked_add(value)
                    .ok_or(OFFLINE)?;
                out[group][field] = json!(total);
            }
        }
    }
    Ok(out)
}

impl Unified {
    pub(super) fn validate(&self, config: &Config) -> Result<(), Error> {
        let mut ids = HashSet::from([self.id]);
        if !self.validate_cluster(config)
            || self.id.is_nil()
            || self.members.len() != config.instances.len()
            || !self.members.iter().all(|m| {
                let mut h = HeaderMap::new();
                h.insert(header::AUTHORIZATION, m.authorization.clone());
                !self.auth.accepts(&h)
                    && !m.installation.is_nil()
                    && ids.insert(m.installation)
                    && !m.profiles.is_empty()
                    && m.profiles.len() <= 64
                    && scheduling::valid_catalog(m)
                    && m.images.iter().all(|(p, reference)| {
                        m.profiles.contains(p)
                            && reference.len() <= 1024
                            && reference.bytes().all(|c| c.is_ascii_graphic())
                    })
            })
            || config
                .instances
                .iter()
                .any(|i| self.member(i.port).is_none())
        {
            return Err("invalid unified gateway membership".into());
        }
        Ok(())
    }
    pub(super) fn has_development(&self) -> bool {
        self.kubernetes_only
            && self.members.iter().any(|m| {
                !m.catalog.is_empty() && m.profiles.iter().any(|p| p == "kubernetes-gvisor")
            })
    }
    pub(super) fn installation(&self) -> Uuid {
        self.id
    }
    pub(super) fn member(&self, port: u16) -> Option<&Member> {
        self.members.iter().find(|m| m.port == port)
    }
    pub(super) fn authenticated(&self, h: &HeaderMap) -> bool {
        self.auth.accepts(h)
    }
    fn pick(&self, profile: &str) -> Result<u16, StatusCode> {
        let mut matches = self
            .members
            .iter()
            .filter(|m| m.profiles.iter().any(|p| p == profile));
        let chosen = matches.next().ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
        if matches.next().is_some() {
            return Err(StatusCode::CONFLICT);
        }
        Ok(chosen.port)
    }

    async fn owner(&self, resource: &str, id: &str) -> Result<u16, StatusCode> {
        let id = Uuid::parse_str(id).map_err(|_| StatusCode::BAD_REQUEST)?;
        self.resolve(resource, id).await
    }

    async fn read_all(&self, path: &str) -> Result<Vec<Value>, StatusCode> {
        futures_util::future::try_join_all(self.members.iter().map(|m| m.get(path)))
            .await
            .map_err(|e| {
                if e == FORBIDDEN {
                    FORBIDDEN
                } else {
                    UNAVAILABLE
                }
            })
    }

    async fn overview(&self) -> Result<Response, StatusCode> {
        use goldenhoop_protocol::SandboxOverview;
        let reports = futures_util::future::join_all(self.members.iter().map(async |m| {
            let data = tokio::try_join!(
                m.get("/v1/quota"),
                m.get("/v1/host-resources"),
                m.exchange::<SandboxOverview>(Method::GET, "/v1/sandbox-overview", None)
            );
            (m.installation, data)
        }))
        .await;
        let (mut missing, mut pools, mut observations) = (vec![], vec![], vec![]);
        let mut recent = SandboxOverview::default();
        for (id, result) in reports {
            match result {
                Ok((quota, host, rows)) => {
                    if quota["installation_id"] != json!(id) {
                        return Err(OFFLINE);
                    }
                    recent.merge(rows).map_err(|_| OFFLINE)?;
                    pools.push(quota);
                    observations.push(host);
                }
                Err(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => return Err(FORBIDDEN),
                Err(_) => missing.push(id),
            }
        }
        if pools.is_empty() {
            return Err(UNAVAILABLE);
        }
        let quota = if self.members.len() == 1 && self.members[0].direct.is_some() {
            let mut projection = pools[0].clone();
            let current = self.store()?.budget().await.map_err(|_| UNAVAILABLE)?;
            projection["exact_limits"] = json!(current.effective(Uuid::nil(), ""));
            projection
        } else if missing.is_empty() {
            quota_total(pools.clone())?
        } else {
            Value::Null
        };
        Ok(Json(
            json!({"quota":quota,"pools":pools,"observations":observations,"recent":recent,
            "complete":missing.is_empty(),"unavailable":missing}),
        )
        .into_response())
    }

    async fn inventory(&self, config: &Config) -> Result<Value, StatusCode> {
        let mut ready = false;
        let mut list = Vec::new();
        let allowed: Vec<_> = config
            .instances
            .iter()
            .filter(|i| self.member(i.port).is_some())
            .collect();
        let health = futures_util::future::join_all(
            allowed
                .iter()
                .map(async |i| self.member(i.port).ok_or(OFFLINE)?.get("/healthz").await),
        )
        .await;
        for (instance, report) in allowed.into_iter().zip(health) {
            let member = self.member(instance.port).ok_or(OFFLINE)?;
            let data = report.ok();
            let live = data.is_some();
            let worker = data.is_some_and(|h| h["worker_ready"] == true);
            ready |= worker;
            list.push(json!({"installation_id":member.installation,"port":instance.port,
                "kind":instance.kind,"profiles":member.profiles,"images":member.images,"catalog":member.catalog,"online":live,"worker_ready":worker}));
        }
        Ok(
            json!({"installation_id":self.id,"version":env!("CARGO_PKG_VERSION"),
                  "worker_ready":ready,"instances":list,"kubernetes_only":self.kubernetes_only,"dev_workspaces":config.dev.is_some()}),
        )
    }

    async fn capabilities(&self, config: &Config) -> Result<Response, StatusCode> {
        use goldenhoop_protocol::{AgentCapabilities, InstallationQuotaStatus, RuntimeProfile};
        let mut report =
            AgentCapabilities::new(self.id, self.caller.as_ref(), env!("CARGO_PKG_VERSION"));
        let global = report.global_access;
        let rows = futures_util::future::join_all(self.members.iter().map(async |m| {
            let (profiles, quota) = tokio::join!(
                m.exchange::<Vec<RuntimeProfile>>(Method::GET, "/v1/profiles", None),
                async {
                    if !global {
                        return None;
                    }
                    m.exchange::<InstallationQuotaStatus>(Method::GET, "/v1/quota", None)
                        .await
                        .ok()
                        .filter(|q| q.installation_id == m.installation)
                }
            );
            (m, profiles, quota)
        }))
        .await;
        let mut unavailable_profiles = HashSet::new();
        let mut unknown_quota = HashSet::new();
        for (member, profiles, quota) in rows {
            let profiles = match profiles {
                Ok(p) => p,
                Err(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => return Err(FORBIDDEN),
                Err(_) => {
                    unavailable_profiles.extend(member.profiles.iter().cloned());
                    continue;
                }
            };
            if global && quota.is_none() {
                unknown_quota.extend(member.profiles.iter().cloned());
            }
            for p in profiles {
                if self.pick(&p.id) != Ok(member.port) {
                    continue;
                }
                let mut names = Vec::new();
                if p.id == self.catalog_profile() {
                    names.extend(member.catalog.keys().cloned());
                    if member.images.contains_key(&p.id) {
                        names.push("base".into());
                    }
                }
                report.add(&p, quota.as_ref().map(|q| &q.available), &names);
            }
        }
        let desktop = config.instances.iter().any(|i| {
            matches!(i.kind, Kind::Desktop | Kind::Control) && self.member(i.port).is_some()
        });
        let mut report = report.finish(desktop);
        if self
            .browser_web
            .is_some_and(|m| m != development::Network::Offline)
        {
            report
                .permissions
                .insert(goldenhoop_protocol::KeyPermission::Network);
        }
        if config.dev.is_some() {
            let allowed = self.dev_permit(true, development::Network::Offline).is_ok();
            let ready = report
                .actions
                .iter()
                .any(|a| a.id == "environment_create" && a.ready);
            report.actions.push(goldenhoop_protocol::AgentAction {
                id: "dev_workspace".into(),
                authorized: allowed,
                ready: ready && allowed,
                profiles: vec![self.catalog_profile().to_owned()],
                reason: if !allowed {
                    Some("permission_denied".into())
                } else if !ready {
                    Some("service_unavailable".into())
                } else {
                    None
                },
            });
        }
        if self.members.iter().any(|m| m.direct.is_some()) {
            use goldenhoop_protocol::AgentAction;
            let profile = self.catalog_profile();
            let allowed = self.dev_permit(true, development::Network::Offline).is_ok();
            let eligible = report
                .runtimes
                .iter()
                .any(|r| r.profile == profile && r.ready);
            let desktop = config.dev.as_ref().is_some_and(|h| !h.displays.is_empty());
            let published = if let Some(vms) = config.dev.as_ref().and_then(|h| h.qemu.as_ref()) {
                vms.list()
                    .map_err(|_| UNAVAILABLE)?
                    .into_iter()
                    .filter(|i| i.selectable(self.caller.is_none()))
                    .map(|i| i.profile())
                    .collect::<HashSet<_>>()
            } else {
                HashSet::new()
            };
            for (name, supported) in [
                ("sandbox_launch", true),
                ("workspace_variables", true),
                ("workspace_versions", true),
                ("workspace_presets", true),
                (
                    "service_connections",
                    config.dev.as_ref().is_some_and(|hub| hub.vault.is_some()),
                ),
                (
                    "workspace_resize",
                    self.members.iter().any(|m| !m.catalog.is_empty()),
                ),
                ("development_desktop", desktop),
            ] {
                let allowed = match name {
                    "workspace_presets" => self
                        .dev_permit(false, development::Network::Offline)
                        .is_ok(),
                    "service_connections" => self
                        .dev_permit(true, development::Network::Allowlist)
                        .is_ok(),
                    _ => allowed,
                };
                let mut supported_profiles = vec![];
                if eligible && supported {
                    supported_profiles.push(profile.into());
                }
                if matches!(
                    name,
                    "sandbox_launch"
                        | "development_desktop"
                        | "workspace_variables"
                        | "workspace_versions"
                        | "workspace_presets"
                ) {
                    for vm in &report.runtimes {
                        if vm.ready
                            && published.contains(vm.profile.as_str())
                            && (vm.profile == goldenhoop_protocol::qemu::MANAGED
                                || matches!(
                                    name,
                                    "sandbox_launch" | "development_desktop" | "workspace_presets"
                                ))
                        {
                            supported_profiles.push(vm.profile.clone());
                        }
                    }
                }
                let ready = allowed && !supported_profiles.is_empty();
                report.actions.push(AgentAction {
                    id: name.into(),
                    authorized: allowed,
                    ready,
                    profiles: if ready { supported_profiles } else { vec![] },
                    reason: if ready {
                        None
                    } else if !allowed {
                        Some("permission_denied".into())
                    } else if !supported {
                        Some("unsupported".into())
                    } else if !eligible {
                        Some("runtime_unavailable".into())
                    } else {
                        None
                    },
                });
            }
        }
        if config.dev.as_ref().is_some_and(|hub| hub.has_workflow()) {
            use goldenhoop_protocol::KeyPermission;
            let has = |permission| report.permissions.contains(&permission);
            let read = has(KeyPermission::Read);
            let write = read && has(KeyPermission::Write);
            let dispatch = write && has(KeyPermission::Execute);
            let ready = report.runtimes.iter().any(|r| r.ready);
            for (id, access, available) in [
                ("storage_list", read, true),
                ("project_files", write, true),
                ("storage_distribute", dispatch, ready),
                ("test_workflows", dispatch && global, ready),
            ] {
                report.actions.push(goldenhoop_protocol::AgentAction {
                    id: id.into(),
                    authorized: access,
                    ready: available && access,
                    profiles: report.runtimes.iter().map(|r| r.profile.clone()).collect(),
                    reason: (!access)
                        .then_some("permission_denied")
                        .or_else(|| (!available).then_some("runtime_unavailable"))
                        .map(str::to_string),
                });
            }
        }
        for a in &mut report.actions {
            if !a.authorized {
                continue;
            }
            let admission = matches!(
                a.id.as_str(),
                "desktop_create"
                    | "desktop_resume"
                    | "sandbox_create"
                    | "environment_create"
                    | "batch"
                    | "template_use"
                    | "project_open"
            );
            if admission && a.ready && a.profiles.iter().all(|p| unknown_quota.contains(p)) {
                a.ready = false;
                a.reason = Some("unverified".into());
            }
            let lost = if a.id.starts_with("desktop_") {
                unavailable_profiles.contains("local-firecracker")
            } else if a.id == "environment_create" {
                unavailable_profiles.contains(self.catalog_profile())
            } else {
                false
            };
            if lost {
                a.ready = false;
                a.reason = Some("service_unavailable".into());
            }
        }
        Ok(([(header::CACHE_CONTROL, "no-store")], Json(report)).into_response())
    }

    pub(super) async fn route(
        &self,
        config: &Config,
        req: Request<Body>,
        limit: Arc<Semaphore>,
    ) -> Result<Response, StatusCode> {
        let path = req.uri().path().to_owned();
        let get = req.method() == Method::GET;
        let parts: Vec<_> = path.trim_start_matches('/').split('/').collect();
        let instance = |kind| {
            config
                .instances
                .iter()
                .find(|i| i.kind == kind)
                .ok_or(StatusCode::NOT_FOUND)
        };
        let desktop = || instance(Kind::Desktop);
        let viewer = matches!(
            parts.as_slice(),
            [
                "v1",
                "workspaces",
                _,
                "desktop",
                _,
                "viewer" | "viewer.js" | "viewer.css" | "recorder.js" | "exchange" | "socket"
            ]
        );
        if path == "/livez" && get {
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        let public_desktop = viewer
            || (get
                && (path.starts_with("/desktop-assets/")
                    || matches!(
                        path.as_str(),
                        "/desktop/"
                            | "/desktop/app.js"
                            | "/desktop/app.css"
                            | "/desktop/provision.js"
                    )));
        if let ["preview", installation] = parts.as_slice()
            && req.method() == Method::POST
        {
            if req.headers().contains_key(header::AUTHORIZATION)
                || req.headers().contains_key(header::COOKIE)
                || req.headers().contains_key(header::UPGRADE)
            {
                return Err(FORBIDDEN);
            }
            let id = Uuid::parse_str(installation).map_err(|_| OFFLINE)?;
            let target = config
                .instances
                .iter()
                .find(|i| self.member(i.port).is_some_and(|m| m.installation == id))
                .ok_or(StatusCode::NOT_FOUND)?;
            return forward(req, target, limit, None, false).await;
        }
        if public_desktop && !req.headers().contains_key(header::AUTHORIZATION) {
            return forward(req, desktop()?, limit, None, false).await;
        }
        if req.headers().contains_key(header::COOKIE) {
            return Err(FORBIDDEN);
        }
        let admin = self.authenticated(req.headers());
        if admin && matches!(parts.as_slice(), ["v1", "api-keys"] | ["v1", "api-keys", _]) {
            return self.manage_keys(req).await;
        }
        if admin && get && path == "/v1/activity" {
            return self.activity(req.uri()).await;
        }
        // A scoped request is served by a copy with *only* delegated
        // credentials. None of the routes below can borrow an admin member.
        if !admin {
            let delegated = self.delegated(req.headers(), req.method(), &path).await?;
            return delegated.route_member(config, req, limit).await;
        }
        self.route_member(config, req, limit).await
    }

    async fn route_member(
        &self,
        config: &Config,
        mut req: Request<Body>,
        limit: Arc<Semaphore>,
    ) -> Result<Response, StatusCode> {
        let path = req.uri().path().to_owned();
        let get = req.method() == Method::GET;
        let parts: Vec<_> = path.trim_start_matches('/').split('/').collect();
        let instance = |kind| {
            config
                .instances
                .iter()
                .find(|i| i.kind == kind && self.member(i.port).is_some())
                .ok_or(FORBIDDEN)
        };
        let desktop = || instance(Kind::Desktop);
        if let ["v1", "dev-workspaces", rest @ ..] = parts.as_slice() {
            let mut res = self
                .dev_route(config, req, limit, rest)
                .await
                .unwrap_or_else(IntoResponse::into_response);
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return Ok(res);
        }
        if let Some(hub) = config.dev.as_ref()
            && req.method() == Method::POST
            && let [
                "v1",
                "sandboxes",
                sid,
                action @ ("commands" | "sessions" | "jobs"),
            ] = parts.as_slice()
        {
            let id = Uuid::parse_str(sid).map_err(|_| StatusCode::BAD_REQUEST)?;
            req = match self.dev_command(hub, id, req, action).await {
                Ok(req) => req,
                Err(err) => return Ok(err.into_response()),
            };
        }
        if let ["v1", "sandboxes", id, "interactive-previews", rest @ ..] = parts.as_slice() {
            return self
                .preview_app(config.live.as_ref().ok_or(UNAVAILABLE)?, req, id, rest)
                .await;
        }
        if get && path == "/healthz" {
            return Ok(Json(self.inventory(config).await?).into_response());
        }
        if get && path == "/readyz" {
            self.read_all("/readyz").await?;
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        if get && path == "/v1/capabilities" {
            return self.capabilities(config).await;
        }
        if let [
            "v1",
            "environments",
            name,
            resource @ ("sandboxes" | "sandbox-batches" | "sandbox-pools"),
        ] = parts.as_slice()
            && req.method() == Method::POST
        {
            let create = self.environment(name, resource, req).await?;
            if *resource == "sandboxes" {
                return self.create(config, create, limit).await;
            }
            let port = self.pick(self.catalog_profile())?;
            let server = config
                .instances
                .iter()
                .find(|i| i.port == port)
                .ok_or(OFFLINE)?;
            return forward(
                create,
                server,
                limit,
                Some(self.member(port).ok_or(OFFLINE)?),
                false,
            )
            .await;
        }
        if self.kubernetes_only {
            if path == "/v1/sandboxes" && req.method() == Method::POST {
                return self.create(config, req, limit).await;
            }
            if path == "/v1/quota" && req.method() == Method::PUT {
                return self.quota_update(config, req, limit).await;
            }
            if get && path == "/v1/overview" {
                return self.overview().await;
            }
        }
        if get && path == "/v1/sandbox-overview" {
            let mut result = goldenhoop_protocol::SandboxOverview::default();
            for value in self.read_all(&path).await? {
                result
                    .merge(serde_json::from_value(value).map_err(|_| OFFLINE)?)
                    .map_err(|_| OFFLINE)?;
            }
            return Ok(Json(result).into_response());
        }
        if get && path == "/v1/quota" {
            return Ok(Json(quota_total(self.read_all(&path).await?)?).into_response());
        }
        if get && path == "/v1/profiles" {
            let mut values = Vec::new();
            for m in &self.members {
                let data = match m.get(&path).await {
                    Ok(r) => r,
                    Err(
                        StatusCode::SERVICE_UNAVAILABLE
                        | StatusCode::BAD_GATEWAY
                        | StatusCode::GATEWAY_TIMEOUT,
                    ) => continue,
                    Err(e) => return Err(e),
                };
                for row in data.as_array().ok_or(OFFLINE)? {
                    let name = row["id"].as_str().ok_or(OFFLINE)?;
                    if m.profiles.iter().any(|p| p == name) && self.pick(name).is_ok() {
                        values.push(row.clone());
                    }
                }
            }
            return Ok(Json(values).into_response());
        }
        let filtered = req.uri().query().is_some_and(url_has_sandbox);
        if get
            && ((!filtered
                && matches!(
                    path.as_str(),
                    "/v1/artifacts" | "/v1/code-contexts" | "/v1/snapshots" | "/v1/sessions"
                ))
                || matches!(
                    path.as_str(),
                    "/v1/sandboxes"
                        | "/v1/sandbox-pools"
                        | "/v1/jobs"
                        | "/v1/projects"
                        | "/v1/templates"
                        | "/v1/sandbox-batches"
                        | "/v1/volumes"
                ))
        {
            let axum::extract::Query(query) =
                axum::extract::Query::<Cursor>::try_from_uri(req.uri())
                    .map_err(|_| StatusCode::BAD_REQUEST)?;
            let count = query.limit.unwrap_or(50);
            if !(1..=100).contains(&count) {
                return Err(StatusCode::BAD_REQUEST);
            }
            // All backends support pages of 50. Never advance past an item
            // that might still be on the next page of a smaller upstream.
            let count = count.min(50);
            let mut full = format!("{path}?limit={count}");
            if let Some(id) = query.after {
                full.push_str(&format!("&after={id}"));
            }
            let pages = self.read_all(&full).await?;
            return Ok(Json(merged_page(&path, pages, count)?).into_response());
        }
        if get
            && matches!(
                path.as_str(),
                "/v1/sessions" | "/v1/code-contexts" | "/v1/artifacts" | "/v1/snapshots"
            )
        {
            #[derive(Deserialize)]
            struct Sessions {
                sandbox_id: Uuid,
            }
            let axum::extract::Query(query) =
                axum::extract::Query::<Sessions>::try_from_uri(req.uri())
                    .map_err(|_| StatusCode::BAD_REQUEST)?;
            let port = self
                .owner("sandboxes", &query.sandbox_id.to_string())
                .await?;
            let server = config
                .instances
                .iter()
                .find(|i| i.port == port)
                .ok_or(OFFLINE)?;
            return forward(
                req,
                server,
                limit,
                Some(self.member(port).ok_or(OFFLINE)?),
                false,
            )
            .await;
        }
        let port = match parts.as_slice() {
            ["v1", "workspaces", ..] | ["desktop", "defaults.json"] => desktop()?.port,
            ["v1", "nodes"] => {
                instance(Kind::Cluster)
                    .or_else(|_| {
                        config
                            .instances
                            .iter()
                            .find(|i| self.member(i.port).is_some())
                            .ok_or(FORBIDDEN)
                    })?
                    .port
            }
            [
                "v1",
                "sandboxes" | "sandbox-pools" | "sandbox-batches" | "volumes",
            ] if req.method() == Method::POST => {
                let (head, body) = req.into_parts();
                let bytes = axum::body::to_bytes(body, 1024 * 1024)
                    .await
                    .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
                let payload: Value =
                    serde_json::from_slice(&bytes).map_err(|_| StatusCode::BAD_REQUEST)?;
                let profile = if matches!(path.as_str(), "/v1/sandboxes" | "/v1/volumes") {
                    &payload["profile"]
                } else {
                    &payload["template"]["profile"]
                };
                let selected = self.pick(profile.as_str().ok_or(StatusCode::BAD_REQUEST)?)?;
                req = Request::from_parts(head, Body::from(bytes));
                selected
            }
            [
                "v1",
                kind @ ("sandboxes" | "operations" | "executions" | "sessions" | "snapshots"
                | "templates" | "sandbox-pools" | "artifacts" | "sandbox-batches"
                | "volumes" | "code-contexts" | "code-runs"),
                id,
                ..,
            ] => self.owner(kind, id).await?,
            ["v1", "templates"] if req.method() == Method::POST => {
                config.instances.first().ok_or(OFFLINE)?.port
            }
            _ => return Err(StatusCode::NOT_FOUND),
        };
        let i = config
            .instances
            .iter()
            .find(|i| i.port == port)
            .ok_or(OFFLINE)?;
        forward(
            req,
            i,
            limit,
            Some(self.member(port).ok_or(OFFLINE)?),
            false,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn repeated_dashboard_reads_use_one_fenced_stream_and_authenticate_each_get() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        let id = Uuid::new_v4();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let member:Member=serde_json::from_value(json!({"installation":id,"port":port,"profiles":["kubernetes-gvisor"],"authorization":"b".repeat(42)})).unwrap();
        let router = Router::new().fallback(move |req: Request<Body>| {
            let seen = seen.clone();
            async move {
                assert_eq!(req.headers()[INSTALLATION], id.to_string());
                let status = if req.method() == Method::HEAD {
                    assert!(!req.headers().contains_key(header::AUTHORIZATION));
                    seen.fetch_add(1, Ordering::Relaxed);
                    StatusCode::UNAUTHORIZED
                } else {
                    assert!(req.headers().contains_key(header::AUTHORIZATION));
                    StatusCode::OK
                };
                (
                    status,
                    [(INSTALLATION, id.to_string())],
                    Json(json!({"ok":true})),
                )
            }
        });
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        for _ in 0..3 {
            assert_eq!(member.get("/v1/quota").await.unwrap()["ok"], true);
        }
        assert_eq!(count.load(Ordering::Relaxed), 1);
        server.abort();
    }

    #[test]
    fn merge_preserves_interpreter_and_session_cursors() {
        let id = Uuid::new_v4();
        let empty = json!({"items":[],"next_after":null});
        for (path, item) in [
            ("/v1/code-contexts", json!({"id":id})),
            ("/v1/sessions", json!({"execution":{"id":id}})),
        ] {
            let p = json!({"items":[item],"next_after":id});
            assert_eq!(
                merged_page(path, vec![p.clone(), empty.clone()], 1).unwrap(),
                p
            );
        }
    }
    #[test]
    fn quota_counts_every_member_and_never_invents_headroom() {
        let quota = |used: u64| {
            json!({"limits":{"max_sandboxes":16,"cpu_cores":16,"memory_gib":32,"max_pids":4096},
          "used":{"sandboxes":used,"cpu_millis":used*1000,"memory_bytes":used*536870912,"pids":used*256},
          "available":{"sandboxes":16-used,"cpu_millis":16000-used*1000,"memory_bytes":34359738368u64-used*536870912,"pids":4096-used*256}})
        };
        let total = quota_total(vec![quota(0), quota(1)]).unwrap();
        assert_eq!(total["used"]["sandboxes"], 1);
        assert_eq!(total["used"]["memory_bytes"], 536870912);
        assert_eq!(total["available"]["sandboxes"], 31);
        assert!(quota_total(vec![quota(1), Value::Null]).is_err());
    }
    #[test]
    fn stable_merge_retains_boundaries_and_rejects_ambiguous_owners() {
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        let page = |id| json!({"items":[{"id":id}],"next_cursor":null});
        let first = merged_page("/v1/sandboxes", vec![page(b), page(a)], 1).unwrap();
        assert_eq!(first["items"][0]["id"], a.to_string());
        assert_eq!(first["next_cursor"], a.to_string());
        assert_eq!(
            merged_page("/v1/sandboxes", vec![page(b), page(b)], 1).unwrap_err(),
            StatusCode::CONFLICT
        );
    }
}
