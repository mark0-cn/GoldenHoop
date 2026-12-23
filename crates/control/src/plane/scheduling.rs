//! Server-side environment admission. The Kubernetes driver and scheduler
//! make the final placement decision. No image, node name or driver can be
//! supplied by the client of the environment endpoint.
use super::*;
use axum::body::Bytes;
use goldenhoop_protocol::{
    CreateSandbox, ErrorCode, RuntimeProfile, SandboxCreated, UpdateInstallationQuota,
};
use goldenhoop_store::{FleetResource, Store};

const GVISOR: &str = "kubernetes-gvisor";
const NATIVE: &str = "local-firecracker";
const INVALID: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Resources {
    cpu_millis: Option<u32>,
    memory_bytes: Option<u64>,
    ttl_seconds: Option<u64>,
}

fn owner_kind(resource: &str) -> Option<FleetResource> {
    match resource {
        "sandboxes" => Some(FleetResource::Sandbox),
        "operations" => Some(FleetResource::Operation),
        "executions" | "sessions" => Some(FleetResource::Execution),
        _ => None,
    }
}

pub(super) fn digest_ref(reference: &str) -> bool {
    reference
        .rsplit_once("@sha256:")
        .is_some_and(|(name, sha)| {
            !name.is_empty()
                && name.len() <= 255
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"/:._-".contains(&b))
                && sha.len() == 64
                && sha
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
}

pub(super) fn valid_catalog(m: &Member) -> bool {
    m.catalog.iter().all(|(name, reference)| {
        matches!(
            name.as_str(),
            "python"
                | "nodejs"
                | "rust"
                | "browser"
                | "office"
                | "ai-coding"
                | "data-analysis"
                | "vscode"
        ) && (m.profiles.iter().any(|p| p == GVISOR) && digest_ref(reference)
            || m.profiles.iter().any(|p| p == "local-gvisor")
                && reference.strip_prefix("sha256:").is_some_and(|sha| {
                    sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit())
                }))
    })
}

fn db_error(error: goldenhoop_protocol::ApiError) -> StatusCode {
    if error.code == ErrorCode::Conflict {
        StatusCode::CONFLICT
    } else {
        UNAVAILABLE
    }
}

fn launch(
    env: &str,
    images: &BTreeMap<String, String>,
    options: Resources,
    p: &RuntimeProfile,
) -> Result<CreateSandbox, StatusCode> {
    use goldenhoop_protocol::Placement;
    if !matches!(
        (p.id.as_str(), p.placement),
        (GVISOR, Placement::Kubernetes) | ("local-gvisor", Placement::Local)
    ) {
        return Err(UNAVAILABLE);
    }
    let image = images
        .get(env)
        .filter(|image| match p.id.as_str() {
            GVISOR => digest_ref(image),
            "local-gvisor" => image
                .strip_prefix("sha256:")
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())),
            _ => false,
        })
        .ok_or(INVALID)?;
    if p.availability != goldenhoop_protocol::Availability::Available {
        return Err(UNAVAILABLE);
    }
    let mut spec = CreateSandbox::new(&p.id, image);
    spec.resources.cpu_millis = options
        .cpu_millis
        .unwrap_or(1000.min(p.max_resources.cpu_millis));
    spec.resources.memory_bytes = options
        .memory_bytes
        .unwrap_or((1 << 30).min(p.max_resources.memory_bytes));
    spec.resources.pids = if p.id == GVISOR {
        p.max_resources.pids
    } else {
        256.min(p.max_resources.pids)
    };
    spec.ttl_seconds = options.ttl_seconds.unwrap_or(1200.min(p.max_ttl_seconds));
    if spec.resources.cpu_millis < 50
        || spec.resources.memory_bytes < 32 << 20
        || !spec.resources.memory_bytes.is_multiple_of(1 << 20)
    {
        return Err(INVALID);
    }
    goldenhoop_core::validate_create(p, &spec).map_err(|_| INVALID)?;
    Ok(spec)
}

impl Unified {
    pub(super) fn validate_cluster(&self, config: &Config) -> bool {
        if !self.kubernetes_only {
            return true;
        }
        self.pick(GVISOR).is_ok()
            && self.members.iter().all(|m| {
                let Some(instance) = config.instances.iter().find(|i| i.port == m.port) else {
                    return false;
                };
                match instance.kind {
                    Kind::Cluster => {
                        m.profiles == [GVISOR]
                            && m.images.get(GVISOR).is_some_and(|i| digest_ref(i))
                    }
                    Kind::Desktop => {
                        m.profiles == [NATIVE] && self.pick(NATIVE).is_ok() && m.scheduled
                    }
                    _ => false,
                }
            })
    }

    pub(super) fn store(&self) -> Result<&Store, StatusCode> {
        self.routing.as_ref().ok_or(UNAVAILABLE)
    }
    fn worker(&self, id: Uuid) -> Result<&Member, StatusCode> {
        self.members
            .iter()
            .find(|m| m.installation == id)
            .ok_or(UNAVAILABLE)
    }

    pub(super) async fn resolve(&self, kind: &str, id: Uuid) -> Result<u16, StatusCode> {
        let index = owner_kind(kind);
        if let (Some(store), Some(scope)) = (&self.routing, index) {
            match store.fleet_owner(scope, id).await {
                Ok(owner) => return Ok(self.worker(owner)?.port),
                Err(error) if error.code == ErrorCode::NotFound => (),
                Err(error) => return Err(db_error(error)),
            }
        }
        let path = format!("/v1/{kind}/{id}");
        let reports =
            futures_util::future::join_all(self.members.iter().map(|m| m.get(&path))).await;
        let mut found = None;
        for (m, row) in self.members.iter().zip(reports) {
            match row {
                Ok(_) if found.is_some() => return Err(StatusCode::CONFLICT),
                Ok(_) => found = Some(m),
                Err(StatusCode::NOT_FOUND) => (),
                Err(_) => return Err(UNAVAILABLE),
            }
        }
        let member = found.ok_or(StatusCode::NOT_FOUND)?;
        if let (Some(store), Some(scope)) = (&self.routing, index) {
            store
                .bind_fleet_resources(member.installation, &[(scope, id)])
                .await
                .map_err(db_error)?;
        }
        Ok(member.port)
    }

    pub(super) fn catalog_profile(&self) -> &'static str {
        if self.kubernetes_only || self.pick("local-gvisor").is_err() {
            GVISOR
        } else {
            "local-gvisor"
        }
    }

    pub(super) async fn environment(
        &self,
        env: &str,
        resource: &str,
        req: Request<Body>,
    ) -> Result<Request<Body>, StatusCode> {
        use sha2::{Digest, Sha256};
        let (mut head, body) = req.into_parts();
        let bytes = axum::body::to_bytes(body, 4096)
            .await
            .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct GroupSize {
            replicas: u32,
        }
        let (options, replicas) = if resource == "sandboxes" {
            (
                serde_json::from_slice::<Resources>(&bytes).map_err(|_| StatusCode::BAD_REQUEST)?,
                0,
            )
        } else {
            let n = serde_json::from_slice::<GroupSize>(&bytes)
                .map_err(|_| StatusCode::BAD_REQUEST)?
                .replicas;
            (
                Resources {
                    cpu_millis: None,
                    memory_bytes: None,
                    ttl_seconds: None,
                },
                n,
            )
        };
        if head.headers.get_all("idempotency-key").iter().count() != 1 {
            return Err(StatusCode::BAD_REQUEST);
        }
        let key = goldenhoop_control::http::idempotency_key(&head.headers)
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        let actor = self.caller.as_ref().map(|k| k.id).unwrap_or(self.id);
        let scope = format!("{:x}", Sha256::digest(format!("{actor}/{resource}/{key}")));
        let digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(env, &options, replicas)).map_err(|_| INVALID)?)
        );
        let db = self.store()?;
        let (owner, spec) = if let Some(stored) = db
            .environment_plan(&scope, &digest, None)
            .await
            .map_err(db_error)?
        {
            stored
        } else {
            let selected = self.catalog_profile();
            let member = self.member(self.pick(selected)?).ok_or(OFFLINE)?;
            let profiles: Vec<RuntimeProfile> =
                member.exchange(Method::GET, "/v1/profiles", None).await?;
            let profile = profiles
                .iter()
                .find(|p| p.id == selected)
                .ok_or(UNAVAILABLE)?;
            let mut approved = member.catalog.clone();
            if let Some(image) = member.images.get(selected) {
                approved.insert("base".into(), image.clone());
            }
            let spec = launch(env, &approved, options, profile)?;
            if resource == "sandbox-pools"
                && !(1..=goldenhoop_protocol::MAX_WORKBENCH_IDLE).contains(&replicas)
                || resource == "sandbox-batches"
                    && !(1..=goldenhoop_protocol::MAX_WORKBENCH_BATCH).contains(&replicas)
            {
                return Err(INVALID);
            }
            db.environment_plan(&scope, &digest, Some((member.installation, spec)))
                .await
                .map_err(db_error)?
                .ok_or(OFFLINE)?
        };
        let member = self.worker(owner)?;
        if self.pick(&spec.profile)? != member.port || spec.profile != self.catalog_profile() {
            return Err(StatusCode::CONFLICT);
        }
        // Isolate downstream reservations made by different principals or resource types.
        head.headers.insert(
            "idempotency-key",
            HeaderValue::from_str(&scope).map_err(|_| INVALID)?,
        );
        let (path, body) = match resource {
            "sandboxes" => ("/v1/sandboxes", json!(spec)),
            "sandbox-batches"
                if (1..=goldenhoop_protocol::MAX_WORKBENCH_BATCH).contains(&replicas) =>
            {
                (
                    "/v1/sandbox-batches",
                    json!({"template":spec,"replicas":replicas}),
                )
            }
            "sandbox-pools"
                if (1..=goldenhoop_protocol::MAX_WORKBENCH_IDLE).contains(&replicas) =>
            {
                (
                    "/v1/sandbox-pools",
                    json!({"template":spec,"idle_replicas":replicas,"min_remaining_seconds":120}),
                )
            }
            _ => return Err(INVALID),
        };
        head.uri = Uri::from_static(path);
        head.extensions
            .insert(goldenhoop_control::api::WorkbenchAdmission);
        head.headers.remove(header::CONTENT_LENGTH);
        head.headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        Ok(Request::from_parts(
            head,
            Body::from(serde_json::to_vec(&body).map_err(|_| OFFLINE)?),
        ))
    }

    // Persist routing before any side effect and pin the returned IDs before
    // the first successful reply. Lost responses may be retried on that owner only.
    pub(super) async fn create(
        &self,
        config: &Config,
        req: Request<Body>,
        limit: Arc<Semaphore>,
    ) -> Result<Response, StatusCode> {
        if let [member] = self.members.as_slice()
            && member.direct.is_some()
        {
            // The native sandbox operation already stores its own idempotency
            // record. No fleet assignment exists inside one installation.
            return member.direct_request(req).await;
        }
        let (head, body) = req.into_parts();
        if head.headers.get_all("idempotency-key").iter().count() != 1 {
            return Err(StatusCode::BAD_REQUEST);
        }
        let key = goldenhoop_control::http::idempotency_key(&head.headers)
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        let bytes = axum::body::to_bytes(body, 1024 * 1024)
            .await
            .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
        let spec: CreateSandbox = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        let digest = goldenhoop_core::request_fingerprint(&spec).map_err(|_| INVALID)?;
        let worker = self.member(self.pick(&spec.profile)?).ok_or(OFFLINE)?;
        let store = self.store()?;
        let owner = store
            .assign_fleet_worker(key, &digest, worker.installation)
            .await
            .map_err(db_error)?;
        if worker.installation != owner {
            return Err(StatusCode::CONFLICT);
        }
        let target = config
            .instances
            .iter()
            .find(|i| i.port == worker.port)
            .ok_or(OFFLINE)?;
        let reply = forward(
            Request::from_parts(head, Body::from(bytes)),
            target,
            limit,
            Some(worker),
            false,
        )
        .await?;
        if !reply.status().is_success() {
            return Ok(reply);
        }
        let (head, body) = reply.into_parts();
        let body: Bytes = axum::body::to_bytes(body, MAX_JSON)
            .await
            .map_err(|_| OFFLINE)?;
        let result: SandboxCreated = serde_json::from_slice(&body).map_err(|_| OFFLINE)?;
        if result.operation.resource_id != result.sandbox.id
            || result.sandbox.image != spec.image
            || result.sandbox.profile != spec.profile
        {
            return Err(OFFLINE);
        }
        store
            .bind_fleet_resources(
                owner,
                &[
                    (FleetResource::Sandbox, result.sandbox.id),
                    (FleetResource::Operation, result.operation.id),
                ],
            )
            .await
            .map_err(db_error)?;
        Ok(Response::from_parts(head, Body::from(body)))
    }

    pub(super) async fn quota_update(
        &self,
        config: &Config,
        req: Request<Body>,
        limit: Arc<Semaphore>,
    ) -> Result<Response, StatusCode> {
        let (head, body) = req.into_parts();
        let bytes = axum::body::to_bytes(body, 8192)
            .await
            .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
        let update: UpdateInstallationQuota =
            serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        let owner = self.worker(update.installation_id)?;
        let target = config
            .instances
            .iter()
            .find(|i| i.port == owner.port)
            .ok_or(OFFLINE)?;
        forward(
            Request::from_parts(head, Body::from(bytes)),
            target,
            limit,
            Some(owner),
            false,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ready() -> RuntimeProfile {
        serde_json::from_value(json!({"id":GVISOR,"placement":"kubernetes","isolation":"gvisor","availability":"available",
          "capabilities":["commands","files","network_isolation"],
          "max_resources":{"cpu_millis":2000,"memory_bytes":2147483648u64,"pids":256},
          "max_ttl_seconds":1200,"reason":null})).unwrap()
    }
    #[tokio::test]
    async fn lost_environment_reply_reuses_original_catalog_and_owner() {
        let db = Store::memory().await.unwrap();
        let first = Uuid::new_v4();
        let spec = CreateSandbox::new(GVISOR, "first");
        db.environment_plan("scope", "original", Some((first, spec)))
            .await
            .unwrap();
        let result = db
            .environment_plan(
                "scope",
                "original",
                Some((Uuid::new_v4(), CreateSandbox::new(GVISOR, "updated"))),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.0, first);
        assert_eq!(result.1.image, "first");
        assert_eq!(
            db.environment_plan("scope", "changed", None)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
    }
    #[test]
    fn environment_pins_profile_and_rejects_client_placement() {
        let images = BTreeMap::from([(
            "python".into(),
            format!("example.invalid/python@sha256:{}", "a".repeat(64)),
        )]);
        let empty = || serde_json::from_value::<Resources>(json!({})).unwrap();
        let p = ready();
        let chosen = launch("python", &images, empty(), &p).unwrap();
        assert_eq!(chosen.profile, GVISOR);
        assert_eq!(chosen.image, images["python"]);
        assert_eq!(chosen.resources.pids, p.max_resources.pids);
        for value in [
            json!({"profile":"local-gvisor"}),
            json!({"image":"other"}),
            json!({"nodeName":"fake"}),
        ] {
            assert!(serde_json::from_value::<Resources>(value).is_err());
        }
        assert_eq!(
            launch("missing", &images, empty(), &p).unwrap_err(),
            INVALID
        );
        assert!(!digest_ref("example.invalid/python:latest"));
        let mut foreign = p.clone();
        foreign.id = "local-gvisor".into();
        assert_eq!(
            launch("python", &images, empty(), &foreign).unwrap_err(),
            UNAVAILABLE
        );
        for value in [
            json!({"cpu_millis":49}),
            json!({"memory_bytes":1}),
            json!({"ttl_seconds":1201}),
        ] {
            assert!(
                launch(
                    "python",
                    &images,
                    serde_json::from_value(value).unwrap(),
                    &p
                )
                .is_err()
            );
        }
    }
}
