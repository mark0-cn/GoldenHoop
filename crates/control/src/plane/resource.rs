//! Policy administration is scoped to the installation. The same snapshot
//! drives the administrator view, personal catalog and transactional admission.
use super::*;
mod retire;
use goldenhoop_control::{api::monitored_supply, http::HttpError};
use goldenhoop_protocol::{
    ApiError, AuditAction, AuditActor, AuditEvent, AuditPhase, ErrorCode, capacity::*, qemu,
};
use goldenhoop_store::{
    Store,
    capacity::{Budget, CatalogItem, Totals},
};

fn bad(message: &str) -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, message)
}

async fn sample(
    store: &Store,
    catalog: &[CatalogItem],
    images: Option<&goldenhoop_control::qemu::Registry>,
    storage: Option<&StoragePlan>,
) -> Result<(), ApiError> {
    let Some(mut observation) = monitored_supply().await? else {
        return Ok(());
    };
    // The same physical volume may be visible to several roles. Sample the
    // installation's storage once, never add duplicate node root filesystems.
    if let Some(registry) = images
        && let Some(bytes) = registry.local_budget(&registry.list()?)?
    {
        observation.free_mib = bytes / MIB;
        observation.storage_known = true;
    }
    observation.storage = storage.cloned();
    let pool = store.development_catalog()?;
    let size: i64 = sqlx::query_scalar("SELECT pg_database_size(current_database())")
        .fetch_one(&pool)
        .await
        .map_err(|_| ApiError::new(ErrorCode::BackendUnavailable, "Metadata size unavailable"))?;
    observation.database_mib = u64::try_from(size).ok().map(|n| n.div_ceil(MIB));
    store.record_supply(&observation, catalog).await?;
    if let Some(registry) = images {
        registry.set_copy_budget(store.budget().await?)?;
    }
    Ok(())
}

pub(super) async fn start_observer(
    store: &Store,
    member: &Member,
    hub: &development::Hub,
) -> Result<(), Error> {
    if std::env::var_os("GOLDENHOOP_NODE_OBSERVER_DIR").is_none() {
        return Ok(());
    }
    let storage = std::env::var_os("GOLDENHOOP_STORAGE_PLAN")
        .map(|v| serde_json::from_slice::<StoragePlan>(v.as_encoded_bytes()))
        .transpose()?;
    if storage.as_ref().is_some_and(|s| {
        s.postgres_mib == 0
            || s.object_mib == 0
            || s.postgres_mib > 1 << 30
            || s.object_mib > 1 << 30
    }) {
        return Err("Invalid reviewed storage geometry".into());
    }
    let mut catalog: Vec<_> = member
        .catalog
        .iter()
        .map(|(name, v)| CatalogItem {
            profile: "kubernetes-gvisor".into(),
            image: v.clone(),
            name: name.clone(),
        })
        .collect();
    for (profile, name) in [
        ("kubernetes-gvisor", "base"),
        ("local-firecracker", "desktop"),
    ] {
        if let Some(v) = member.images.get(profile) {
            catalog.push(CatalogItem {
                profile: profile.into(),
                image: v.clone(),
                name: name.into(),
            });
        }
    }
    let images = hub.qemu.clone();
    let store = store.clone();
    let initial = sample(&store, &catalog, images.as_ref(), storage.as_ref()).await;
    if initial.is_err() {
        eprintln!("Capacity observer could not confirm the current inventory");
        if store.budget().await?.observation.is_none() {
            // Keep diagnostics, cleanup and account management available.
            // A blocked sample rejects new allocations until inventory returns.
            store
                .record_supply(
                    &Supply {
                        sampled_at: chrono::Utc::now().timestamp(),
                        blocked: true,
                        ..Default::default()
                    },
                    &catalog,
                )
                .await?;
        }
    }
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            if !store
                .development_catalog()
                .is_ok_and(|pool| !pool.is_closed())
            {
                return;
            }
            if let Err(error) = sample(&store, &catalog, images.as_ref(), storage.as_ref()).await {
                eprintln!("Resource observation unavailable ({:?})", error.code);
            }
        }
    });
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    installation_id: Uuid,
    expected_revision: u64,
    policy: Policy,
}

/// Return only the authenticated caller's effective limits. Quota applies
/// independently of the concrete runtime and single-node placement ceiling.
pub(super) fn resource_view(
    plan: &Budget,
    live: &Totals,
    owner: Uuid,
    template: &str,
    profile: Option<&goldenhoop_protocol::RuntimeProfile>,
) -> Value {
    let mut caps = plan.effective(owner, template);
    let left = live.left(plan, owner, template);
    let fresh = plan.require_fresh().is_ok();
    let vm = qemu::version(template).is_some();
    let memory = template == "desktop";
    let mut runtime = Caps::new();
    if let Some(p) = profile {
        runtime.extend([
            (Metric::CpuMillis, u64::from(p.max_resources.cpu_millis)),
            (Metric::MemoryMib, p.max_resources.memory_bytes / MIB),
            (Metric::Pids, u64::from(p.max_resources.pids)),
            (Metric::TtlSeconds, p.max_ttl_seconds.min(86400)),
        ]);
    }
    let mut eligible = None;
    if let Some(s) = plan.observation.as_ref().filter(|s| !s.hosts.is_empty()) {
        let mut count = 0;
        let mut cpu = 0;
        let mut ram = 0;
        let mut devices = 0u64;
        for host in s
            .hosts
            .iter()
            .filter(|h| (!memory || h.desktop_pool) && (!vm || h.kvm_devices > 0))
        {
            cpu = cpu.max(host.cpu_millis);
            ram = ram.max(host.memory_mib);
            devices = devices.saturating_add(host.kvm_devices);
            count += 1;
        }
        eligible = Some(count);
        let mut node = Caps::from([(Metric::CpuMillis, cpu), (Metric::MemoryMib, ram)]);
        if vm {
            node.insert(Metric::Sandboxes, devices);
        }
        tighten(&mut runtime, &node);
    }
    tighten(&mut caps, &runtime);
    // All estimates use the defaults published in this very response.
    let cpu = if memory { 1000u64 } else { 2000 };
    let ram = if memory {
        512u64
    } else if vm {
        4096
    } else {
        2048
    };
    let ttl = limit(&caps, Metric::TtlSeconds, 86400).min(if memory { 1200 } else { 28800 });
    let mut slots = left.get(&Metric::Sandboxes).copied();
    for (metric, amount) in [
        (Metric::CpuMillis, cpu),
        (Metric::MemoryMib, ram),
        (Metric::Pids, BASE_TASKS),
    ] {
        if limit(&runtime, metric, u64::MAX) < amount {
            slots = Some(0);
        }
        if let Some(&v) = left.get(&metric) {
            slots = Some((v / amount).min(slots.unwrap_or(u64::MAX)));
        }
    }
    if !fresh || profile.is_none() || ttl < 120 || limit(&left, Metric::Workspaces, 1) == 0 {
        slots = Some(0);
    }
    json!({"limits":caps,"remaining":left,"fresh":fresh,"revision":plan.document.revision,
        "eligible_nodes":eligible,"default_slots":slots,"defaults":{"cpu_millis":cpu,"memory_mib":ram,"pids":BASE_TASKS,"ttl_seconds":ttl}})
}

fn permitted(name: &str) -> bool {
    matches!(
        name,
        "base"
            | "desktop"
            | "python"
            | "nodejs"
            | "browser"
            | "rust"
            | "office"
            | "ai-coding"
            | "data-analysis"
            | "vscode"
    ) || qemu::version(name).is_some()
}

impl Unified {
    async fn resource_action(
        &self,
        hub: &development::Hub,
        req: Request<Body>,
        parts: &[&str],
    ) -> Result<Response, ApiError> {
        let store = hub
            .registry
            .as_ref()
            .ok_or_else(|| bad("Shared control is required"))?;
        if let ["disabled", raw] = parts {
            let owner = raw.parse::<Uuid>().map_err(|_| bad("Invalid account id"))?;
            return retire::resource(hub, store, owner, req).await;
        }
        if !parts.is_empty() {
            return Err(bad("Invalid policy action"));
        }
        if req.method() == Method::PUT {
            if req
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_none_or(|x| x.split(';').next() != Some("application/json"))
            {
                return Err(bad("A JSON policy is required"));
            }
            let data = axum::body::to_bytes(req.into_body(), 1024 * 1024)
                .await
                .map_err(|_| bad("Resource policy document too large"))?;
            let change: Change =
                serde_json::from_slice(&data).map_err(|_| bad("Invalid resource policy"))?;
            if change.installation_id != self.id || !change.policy.valid() {
                return Err(bad("Invalid installation or resource limit"));
            }
            let users = accounts::recipients(store).await?;
            if change
                .policy
                .users
                .keys()
                .any(|id| *id != self.id && !users.iter().any(|u| u["id"] == id.to_string()))
            {
                return Err(bad("Select an account in this installation"));
            }
            for name in change.policy.templates.keys() {
                if !permitted(name) {
                    return Err(bad("Unknown template"));
                }
                if let Some(id) = qemu::version(name) {
                    let known = hub
                        .qemu
                        .as_ref()
                        .ok_or_else(|| bad("Template unavailable"))?
                        .list()?;
                    if !known.iter().any(|i| i.id == id) {
                        return Err(bad("Unknown disk version"));
                    }
                }
            }
            store
                .update_budget(change.expected_revision, change.policy)
                .await?;
        } else if req.method() != Method::GET {
            return Err(bad("Unsupported method"));
        }
        let snapshot = store.budget().await?;
        let disks = if let Some(vm) = &hub.qemu {
            vm.set_copy_budget(snapshot.clone())?;
            vm.disk_usage()?
        } else {
            Value::Null
        };
        let users = accounts::recipients(store).await?;
        let all = store.capacity_usage().await?;
        let projects = goldenhoop_store::capacity::projects(
            &mut *store
                .development_catalog()?
                .acquire()
                .await
                .map_err(|_| bad("Workspace service unavailable"))?,
        )
        .await?;
        let mut templates: Vec<_> = self.members[0]
            .catalog
            .keys()
            .map(|env| json!({"id":env,"name":env}))
            .collect();
        templates.push(json!({"id":"base","name":"base"}));
        templates.push(json!({"id":"desktop","name":"desktop"}));
        if let Some(vm) = &hub.qemu {
            for image in vm
                .list()?
                .iter()
                .filter(|i| i.selectable(true) || i.phase == qemu::Phase::Retired)
            {
                templates.push(json!({"id":qemu::environment(image.id),"name":image.spec.name,"image_version":image.image_version}));
            }
        }
        let quota = store.installation_quota().await?;
        let policy = &snapshot.document.policy;
        Ok(Json(json!({"installation_id":self.id,"revision":snapshot.document.revision,"policy":policy,
          "observation":snapshot.observation,"automatic":snapshot.automatic,"fresh":snapshot.require_fresh().is_ok(),
          "users":users,"templates":templates,"disks":disks,"reserved":all.installation,"account_usage":all.owners,"template_usage":all.templates,
          "projects":projects.installation,"account_projects":projects.owners,"template_projects":projects.templates,"quota":quota})).into_response())
    }
    pub(super) async fn resource_policy(
        &self,
        hub: &development::Hub,
        req: Request<Body>,
        parts: &[&str],
    ) -> Response {
        let Some(store) = hub.registry.as_ref() else {
            return UNAVAILABLE.into_response();
        };
        let writing = req.method() != Method::GET;
        let target = match parts {
            ["disabled", id] => id.parse().unwrap_or(self.id),
            _ => self.id,
        };
        let audit = AuditEvent {
            actor: AuditActor::Bootstrap,
            key_id: None,
            request_id: Some(Uuid::new_v4()),
            target_id: Some(target),
            sandbox_id: None,
            action: AuditAction::Write,
            phase: AuditPhase::RequestStarted,
            http_status: None,
        };
        if writing && store.append_audit(&audit).await.is_err() {
            return UNAVAILABLE.into_response();
        }
        let mut response = self
            .resource_action(hub, req, parts)
            .await
            .unwrap_or_else(|e| HttpError::from(e).into_response());
        if writing
            && store
                .append_audit(&AuditEvent {
                    phase: AuditPhase::HttpReturned,
                    http_status: Some(response.status().as_u16()),
                    ..audit
                })
                .await
                .is_err()
        {
            return UNAVAILABLE.into_response();
        }
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response
    }
}
