//! Read-only, explicitly configured Kubernetes Node observations. The API
//! never accepts an endpoint or a cluster credential from a browser request.
use super::*;
use crate::security::Principal;
use axum::Extension;
use serde_json::Value;
mod monitor;
use monitor::NodeMetrics;

#[derive(Default, serde::Serialize, utoipa::ToSchema)]
pub(crate) struct NodeList {
    enabled: bool,
    items: Vec<Node>,
    /// Reported by the API server. A missing discovery response does not invalidate the nodes.
    #[serde(skip_serializing_if = "Option::is_none")]
    server_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    observed_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    namespace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cluster_uid: Option<uuid::Uuid>,
}

impl NodeList {
    /// Size only speculative gVisor capacity. A capacity sample is in
    /// units of the operator's reference workload, not the pool template.
    /// Placement and all native checks still run for every new allocation.
    pub(crate) fn warm_burst_slots(&self, request: &ResourceLimits) -> Option<u32> {
        if !self.enabled {
            return None;
        }
        let mut total = 0u64;
        for node in &self.items {
            let Some(sample) = &node.estimate else {
                continue;
            };
            if node.command_route == Some(false)
                || !node.ready
                || node.cordoned
                || !node.accepts_standby
                || !sample_is_fresh(sample.timestamp)
                || !node.pressure.is_empty()
                || !matches!(node.capacity_tier.as_deref(), Some("medium" | "high"))
                || !node.handlers.iter().any(|name| name == "runsc-loopback")
            {
                continue;
            }
            let cpu = u64::from(sample.cpu_millis) * u64::from(sample.slots);
            let ram = (u64::from(sample.memory_mib) << 20).saturating_mul(u64::from(sample.slots));
            let cpu_slots = cpu.checked_div(u64::from(request.cpu_millis)).unwrap_or(0);
            let ram_slots = ram.checked_div(request.memory_bytes).unwrap_or(0);
            total = total.saturating_add(cpu_slots.min(ram_slots));
        }
        Some(total.min(u64::from(MAX_WORKBENCH_IDLE)) as u32)
    }
}

/// Read one bounded inventory per adaptive refill pass without taking a
/// database lease while contacting the cluster. If configured but stale or
/// unreachable, withhold speculative growth, preserving the pool minimum.
pub(crate) async fn warm_inventory() -> NodeList {
    match tokio::time::timeout(
        Duration::from_secs(1),
        inventory(false, &monitor::DesktopSource::Skip),
    )
    .await
    {
        Ok(Ok(Json(nodes))) => nodes,
        _ => NodeList {
            enabled: true,
            ..Default::default()
        },
    }
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct Node {
    #[serde(skip)]
    identity: Option<Uuid>,
    #[serde(skip)]
    usage: Option<Usage>,
    #[serde(skip)]
    accepts_standby: bool,
    /// True only when the installed command route matches the observed node identity.
    #[serde(skip_serializing_if = "Option::is_none")]
    command_route: Option<bool>,
    name: String,
    capacity_tier: Option<String>,
    estimate: Option<CapacityEstimate>,
    pressure: Vec<String>,
    /// All three kubelet pressure conditions are explicitly known.
    #[schema(required = false)]
    pressure_known: bool,
    #[schema(required = false)]
    monitor_state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    metrics: Option<NodeMetrics>,
    ready: bool,
    cordoned: bool,
    cpu: Option<String>,
    memory: Option<String>,
    gpus: Option<String>,
    kvm: Option<String>,
    handlers: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kubelet_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    os_image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    architecture: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    container_runtime: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pod_limit: Option<String>,
    /// True only when the Node has a control-plane or legacy master role label.
    #[schema(required = false)]
    control_plane: bool,
    /// A registered pool label, independent of KubeVirt device counts.
    #[schema(required = false)]
    desktop_pool: bool,
    /// A taint restricting new Pods that lack a matching toleration.
    #[schema(required = false)]
    requires_toleration: bool,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct CapacityEstimate {
    #[serde(skip)]
    timestamp: i64,
    cpu_millis: u32,
    memory_mib: u32,
    slots: u32,
}

fn sample_is_fresh(timestamp: i64) -> bool {
    (-10..=120).contains(&chrono::Utc::now().timestamp().saturating_sub(timestamp))
}

fn estimate(entry: &Value) -> Option<CapacityEstimate> {
    let raw = entry["metadata"]["labels"]["goldenhoop.dev.node-restriction.kubernetes.io/capacity-sample"].as_str()?;
    let mut fields = raw.split('.');
    let timestamp = fields.next()?.parse::<i64>().ok()?;
    if !sample_is_fresh(timestamp) {
        return None;
    }
    let cpu_millis = fields.next()?.parse().ok()?;
    let memory_mib = fields.next()?.parse().ok()?;
    let slots = fields.next()?.parse().ok()?;
    (fields.next().is_none() && cpu_millis > 0 && memory_mib > 0).then_some(CapacityEstimate {
        timestamp,
        cpu_millis,
        memory_mib,
        slots,
    })
}

fn unavailable() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "node inventory could not be verified",
    )
}

fn observation(entry: &Value) -> Result<Node, ApiError> {
    let status = &entry["status"];
    let capacity = |key: &str| status["allocatable"][key].as_str().map(str::to_owned);
    let labels = entry["metadata"]["labels"].as_object();
    let has_label = |key: &str| labels.is_some_and(|map| map.contains_key(key));
    let info = |key: &str| {
        status["nodeInfo"][key]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let requires_toleration = entry["spec"]["taints"].as_array().is_some_and(|taints| {
        taints
            .iter()
            .any(|t| matches!(t["effect"].as_str(), Some("NoSchedule" | "NoExecute")))
    });
    let ready = status["conditions"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|c| c["type"] == "Ready" && c["status"] == "True")
    });
    // A cordon, taint or lost health signal can postdate a high-capacity
    // label. Unknown pressure is insufficient for speculative allocation.
    let pressure_known = status["conditions"].as_array().is_some_and(|rows| {
        ["MemoryPressure", "DiskPressure", "PIDPressure"]
            .iter()
            .all(|name| {
                rows.iter().any(|c| {
                    c["type"] == *name && matches!(c["status"].as_str(), Some("True" | "False"))
                })
            })
    });
    let accepts_standby = status["conditions"].as_array().is_some_and(|rows| {
        ["MemoryPressure", "DiskPressure", "PIDPressure"]
            .iter()
            .all(|name| {
                rows.iter()
                    .any(|c| c["type"] == *name && c["status"] == "False")
            })
    }) && !requires_toleration;
    let handlers = status["runtimeHandlers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|handler| handler["name"].as_str())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    let estimate = estimate(entry);
    let sample = &entry["metadata"]["labels"]["goldenhoop.dev.node-restriction.kubernetes.io/capacity-usage"];
    let usage = sample.as_str().and_then(|sample| {
        let mut pieces = sample.split('.');
        let at = pieces.next()?.parse::<i64>().ok()?;
        let cpu = pieces.next()?.parse().ok()?;
        let ram = pieces.next()?.parse().ok()?;
        let cpu_limit = pieces.next()?.parse().ok()?;
        let ram_limit = pieces.next()?.parse().ok()?;
        (pieces.next().is_none() && cpu_limit > 0 && ram_limit > 0 && sample_is_fresh(at))
            .then_some((
                at,
                Usage {
                    count: 1,
                    cpu,
                    ram,
                    cpu_limit,
                    ram_limit,
                },
            ))
    });
    let metrics = usage.and_then(|(at, usage)| NodeMetrics::reported(usage, at));
    Ok(Node {
        identity: entry["metadata"]["uid"]
            .as_str()
            .and_then(|s| s.parse().ok()),
        pressure_known,
        monitor_state: if metrics.is_some() {
            "active"
        } else if !sample.is_null() {
            "unavailable"
        } else {
            "disabled"
        },
        metrics,
        usage: usage.map(|(_, usage)| usage),
        accepts_standby,
        command_route: None,
        capacity_tier: estimate.as_ref().and_then(|_| {
            entry["metadata"]["labels"]["goldenhoop.dev.node-restriction.kubernetes.io/capacity"]
                .as_str()
                .filter(|tier| {
                    matches!(
                        *tier,
                        "high" | "medium" | "low" | "blocked" | "unknown" | "full"
                    )
                })
                .map(str::to_owned)
        }),
        estimate,
        pressure: status["conditions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["status"] == "True")
            .filter_map(|c| c["type"].as_str())
            .filter(|kind| matches!(*kind, "MemoryPressure" | "DiskPressure" | "PIDPressure"))
            .map(str::to_owned)
            .collect(),
        name: entry["metadata"]["name"]
            .as_str()
            .ok_or_else(unavailable)?
            .to_owned(),
        ready: ready && entry["metadata"]["deletionTimestamp"].is_null(),
        cordoned: entry["spec"]["unschedulable"].as_bool().unwrap_or(false),
        cpu: capacity("cpu"),
        memory: capacity("memory"),
        gpus: capacity("nvidia.com/gpu"),
        kvm: capacity("devices.kubevirt.io/kvm"),
        handlers,
        kubelet_version: info("kubeletVersion"),
        os_image: info("osImage"),
        architecture: info("architecture"),
        container_runtime: info("containerRuntimeVersion"),
        pod_limit: capacity("pods"),
        control_plane: has_label("node-role.kubernetes.io/control-plane")
            || has_label("node-role.kubernetes.io/master"),
        desktop_pool: has_label("goldenhoop.io.node-restriction.kubernetes.io/firecracker-pool"),
        requires_toleration,
    })
}

#[utoipa::path(get, path="/v1/nodes", operation_id="listClusterNodes",
    summary="Read reported node status and allocatable resources when configured",
    responses((status=200, description="Sanitized observations", body=NodeList),
              (status="default",description="Access denied or cluster unavailable", body=ApiError)))]
pub(super) async fn list(
    State(app): State<AppState>,
    Extension(principal): Extension<Principal>,
    shared: Option<Extension<SharedControl>>,
) -> Result<Json<NodeList>, HttpError> {
    if principal
        .key
        .as_ref()
        .is_some_and(|k| k.resources != KeyResources::All)
    {
        return Err(ApiError::new(ErrorCode::Forbidden, "global read access required").into());
    }
    let source = if shared.is_some() {
        let current =
            tokio::time::timeout(Duration::from_secs(2), monitor::registered_desktop(&app))
                .await
                .ok()
                .flatten();
        monitor::DesktopSource::Shared(current)
    } else {
        monitor::DesktopSource::Separate
    };
    inventory(true, &source).await
}

#[derive(Clone, Copy, Default)]
pub(super) struct Usage {
    pub count: u64,
    pub cpu: u64,
    pub ram: u64,
    pub cpu_limit: u64,
    pub ram_limit: u64,
}

pub(super) async fn usage() -> Result<Option<Usage>, HttpError> {
    let inventory = inventory(false, &monitor::DesktopSource::Skip).await?.0;
    let mut totals = Usage::default();
    for sample in inventory.items.iter().filter_map(|node| node.usage) {
        totals.count += 1;
        totals.cpu = totals.cpu.saturating_add(sample.cpu);
        totals.ram = totals.ram.saturating_add(sample.ram);
        totals.cpu_limit = totals.cpu_limit.saturating_add(sample.cpu_limit);
        totals.ram_limit = totals.ram_limit.saturating_add(sample.ram_limit);
    }
    Ok(inventory.enabled.then_some(totals))
}

async fn version(client: &reqwest::Client, base: &reqwest::Url, token: &str) -> Option<String> {
    // The same verified origin and bounded credential are used for discovery.
    let mut response = client
        .get(base.join("version").ok()?)
        .bearer_auth(token)
        .timeout(Duration::from_secs(2))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > 65536 {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    value["gitVersion"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .map(str::to_owned)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandRoute {
    uid: Uuid,
    selector: std::collections::BTreeMap<String, String>,
}
type CommandRoutes = std::collections::BTreeMap<String, CommandRoute>;

/// The approved service plan binds the selector and all authenticated node routes together.
fn reviewed_routes(bytes: &[u8]) -> Result<CommandRoutes, ApiError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Placement {
        nodes: std::collections::BTreeMap<String, Uuid>,
        selector: std::collections::BTreeMap<String, String>,
    }
    if bytes.len() >= 65536 {
        return Err(unavailable());
    }
    let Placement { nodes, selector } = serde_json::from_slice(bytes).map_err(|_| unavailable())?;
    if nodes.is_empty() || nodes.len() > 128 || nodes.values().any(Uuid::is_nil) {
        return Err(unavailable());
    }
    Ok(nodes
        .into_iter()
        .map(|(name, uid)| {
            (
                name,
                CommandRoute {
                    uid,
                    selector: selector.clone(),
                },
            )
        })
        .collect())
}

async fn command_routes(dir: &std::path::Path) -> Result<Option<CommandRoutes>, ApiError> {
    if let Some(raw) = std::env::var_os("GOLDENHOOP_COMMAND_PLACEMENT") {
        return reviewed_routes(raw.to_str().ok_or_else(unavailable)?.as_bytes()).map(Some);
    }
    match tokio::fs::read(dir.join("command-routes.json")).await {
        Ok(bytes) => serde_json::from_slice::<CommandRoutes>(&bytes)
            .ok()
            .filter(|routes| !routes.is_empty() && routes.len() <= 128)
            .map(Some)
            .ok_or_else(unavailable),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(unavailable()),
    }
}

fn route_matches(
    node: &Value,
    routes: Option<&CommandRoutes>,
    local: Option<Uuid>,
) -> Option<bool> {
    let meta = &node["metadata"];
    let uid = meta["uid"]
        .as_str()
        .and_then(|v| v.parse::<Uuid>().ok())
        .filter(|id| !id.is_nil());
    match routes {
        Some(set) => Some(
            meta["name"]
                .as_str()
                .and_then(|n| set.get(n))
                .is_some_and(|r| {
                    Some(r.uid) == uid
                        && r.selector.iter().all(|(label, value)| {
                            meta["labels"][label.as_str()].as_str() == Some(value.as_str())
                        })
                }),
        ),
        None => local.map(|id| Some(id) == uid),
    }
}

async fn inventory(
    details: bool,
    desktop: &monitor::DesktopSource,
) -> Result<Json<NodeList>, HttpError> {
    let Some(dir) = std::env::var_os("GOLDENHOOP_NODE_OBSERVER_DIR") else {
        return Ok(Json(NodeList::default()));
    };
    let dir = std::path::PathBuf::from(dir);
    let endpoint = std::env::var("GOLDENHOOP_NODE_OBSERVER_URL")
        .unwrap_or_else(|_| "https://kubernetes.default.svc".into());
    let base = reqwest::Url::parse(&endpoint).map_err(|_| unavailable())?;
    if base.scheme() != "https"
        || base.cannot_be_a_base()
        || !base.username().is_empty()
        || base.password().is_some()
        || base.path() != "/"
        || base.query().is_some()
        || base.fragment().is_some()
    {
        return Err(unavailable().into());
    }
    let ca = tokio::fs::read(dir.join("ca.crt"))
        .await
        .map_err(|_| unavailable())?;
    let token = zeroize::Zeroizing::new(
        tokio::fs::read_to_string(dir.join("token"))
            .await
            .map_err(|_| unavailable())?,
    );
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .add_root_certificate(reqwest::Certificate::from_pem(&ca).map_err(|_| unavailable())?)
        .build()
        .map_err(|_| unavailable())?;
    let url = base.join("api/v1/nodes").map_err(|_| unavailable())?;
    let local = tokio::fs::read_to_string(dir.join("local-node-uid"))
        .await
        .ok()
        .and_then(|s| s.trim().parse::<Uuid>().ok());
    let placement = command_routes(&dir).await?;
    let mut cursor = String::new();
    let mut items = Vec::new();
    for _ in 0..40 {
        let mut reply = client
            .get(url.clone())
            .bearer_auth(token.trim())
            .query(&[("limit", "100"), ("continue", cursor.as_str())])
            .send()
            .await
            .map_err(|_| unavailable())?;
        if !reply.status().is_success() {
            return Err(unavailable().into());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = reply.chunk().await.map_err(|_| unavailable())? {
            if bytes.len() + chunk.len() > 16 * 1024 * 1024 {
                return Err(unavailable().into());
            }
            bytes.extend_from_slice(&chunk);
        }
        let page: Value = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
        if page["kind"] != "NodeList" {
            return Err(unavailable().into());
        }
        for item in page["items"].as_array().ok_or_else(unavailable)? {
            let mut node = observation(item)?;
            node.command_route = route_matches(item, placement.as_ref(), local);
            if let Some(uid) = local {
                monitor::attach(&mut node, item, uid, details, desktop).await;
            }
            items.push(node);
        }
        let next = page["metadata"]["continue"].as_str().unwrap_or("");
        if next.is_empty() {
            let mut report = NodeList {
                enabled: true,
                items,
                ..Default::default()
            };
            if details {
                report.observed_at = Some(chrono::Utc::now());
                report.server_version = version(&client, &base, token.trim()).await;
                report.namespace = std::env::var("GOLDENHOOP_NODE_OBSERVER_NAMESPACE").ok();
                report.cluster_uid = std::env::var("GOLDENHOOP_NODE_OBSERVER_CLUSTER_UID")
                    .ok()
                    .and_then(|s| s.parse().ok());
            }
            return Ok(Json(report));
        }
        if cursor == next {
            break;
        }
        cursor = next.to_owned();
    }
    Err(unavailable().into())
}

// Limit observations to routable, schedulable nodes with explicit pressure
// signals. Never count the host-wide CPU figure as a Kubernetes entitlement.
// Kubernetes emits canonical decimal SI quantities such as "1k" even
// for integral extended resources. Never treat an advertised device count
// as guaranteed concurrency, or a parse failure as infinite capacity.
fn units(raw: &str) -> Option<u64> {
    for (suffix, multiplier) in [
        ("k", 1000u64),
        ("M", 1_000_000),
        ("G", 1_000_000_000),
        ("Ki", 1024),
        ("Mi", 1 << 20),
        ("", 1),
    ] {
        if let Some(v) = raw.strip_suffix(suffix) {
            return v.parse::<u64>().ok()?.checked_mul(multiplier);
        }
    }
    None
}
fn cpu_millicores(raw: &str) -> Option<u64> {
    if let Some(m) = raw.strip_suffix('m') {
        return m.parse().ok();
    }
    raw.parse::<u64>().ok()?.checked_mul(1000)
}
fn memory_mebibytes(raw: &str) -> Option<u64> {
    for (suffix, multiplier) in [
        ("Ki", 1024u64),
        ("Mi", 1 << 20),
        ("Gi", 1 << 30),
        ("Ti", 1 << 40),
        ("K", 1000),
        ("M", 1000000),
        ("G", 1000000000),
        ("T", 1000000000000),
        ("", 1),
    ] {
        if let Some(v) = raw.strip_suffix(suffix) {
            return v
                .parse::<u64>()
                .ok()?
                .checked_mul(multiplier)
                .map(|b| b >> 20);
        }
    }
    None
}
/// Obtain a supply snapshot from the same pinned inventory as the console.
/// No database transaction is held during cluster RPCs. A configured observer
/// cannot silently fall back to an unverified node on a failed read.
pub async fn monitored_supply() -> Result<Option<goldenhoop_protocol::capacity::Supply>, ApiError> {
    let Json(nodes) = tokio::time::timeout(
        Duration::from_secs(8),
        inventory(false, &monitor::DesktopSource::Skip),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    if !nodes.enabled {
        return Ok(None);
    }
    let mut sample = goldenhoop_protocol::capacity::Supply {
        sampled_at: chrono::Utc::now().timestamp(),
        ..Default::default()
    };
    for node in nodes.items {
        if !node.ready
            || node.cordoned
            || node.requires_toleration
            || !node.pressure_known
            || !node.pressure.is_empty()
            || node.command_route != Some(true)
            || !node.handlers.iter().any(|h| h == "runsc-loopback")
        {
            continue;
        }
        let Some(cpu) = node.cpu.as_deref().and_then(cpu_millicores) else {
            continue;
        };
        let Some(memory) = node.memory.as_deref().and_then(memory_mebibytes) else {
            continue;
        };
        let Some(pods) = node.pod_limit.as_deref().and_then(units) else {
            continue;
        };
        if cpu == 0 || memory == 0 || pods == 0 {
            continue;
        }
        let Some(uid) = node.identity else { continue };
        let (free_cpu, free_memory) = if let Some(usage) = node.usage {
            (
                cpu.min(usage.cpu_limit.saturating_sub(usage.cpu)),
                memory.min(usage.ram_limit.saturating_sub(usage.ram) >> 20),
            )
        } else if let Some(c) = node.estimate.filter(|s| sample_is_fresh(s.timestamp)) {
            (
                cpu.min(u64::from(c.cpu_millis) * u64::from(c.slots)),
                memory.min(u64::from(c.memory_mib) * u64::from(c.slots)),
            )
        } else {
            continue;
        };
        if sample
            .hosts
            .iter()
            .any(|h| h.uid == uid || h.name == node.name)
        {
            return Err(unavailable());
        }
        sample.hosts.push(goldenhoop_protocol::capacity::NodeShape {
            uid,
            name: node.name,
            cpu_millis: cpu,
            memory_mib: memory,
            desktop_pool: node.desktop_pool,
            kvm_devices: node.kvm.as_deref().and_then(units).unwrap_or_default(),
            slots: pods,
        });
        sample.nodes += 1;
        sample.cpu_millis = sample.cpu_millis.saturating_add(cpu);
        sample.memory_mib = sample.memory_mib.saturating_add(memory);
        sample.pod_slots = sample.pod_slots.saturating_add(pods);
        sample.observed_free_memory_mib =
            sample.observed_free_memory_mib.saturating_add(free_memory);
        sample.observed_free_cpu = sample.observed_free_cpu.saturating_add(free_cpu);
    }
    sample.blocked = sample.nodes == 0;
    Ok(Some(sample))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_allocatable_numeric_limits_without_rounding_up() {
        assert_eq!(memory_mebibytes("24783756Ki"), Some(24202));
        assert_eq!(memory_mebibytes("2Gi"), Some(2048));
        assert_eq!(memory_mebibytes("24576000000"), Some(23437));
        assert_eq!(memory_mebibytes("1.1Gi"), None);
        assert_eq!(units("1k"), Some(1000));
        assert_eq!(units("1m"), None);
        assert_eq!(cpu_millicores("12"), Some(12000));
        assert_eq!(cpu_millicores("875m"), Some(875));
        assert_eq!(cpu_millicores("-1"), None);
    }

    #[test]
    fn prepared_multi_node_inventory_uses_only_pinned_routes_in_the_matching_pool() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let raw = serde_json::json!({"nodes":{"node-a":a,"node-b":b},"selector":{"pool":"dev"}});
        let routes = reviewed_routes(&serde_json::to_vec(&raw).unwrap()).unwrap();
        for (name, id, pool, expected) in [
            ("node-a", a, "dev", true),
            ("node-b", b, "dev", true),
            ("node-b", b, "other", false),
            ("node-c", b, "dev", false),
            ("node-a", b, "dev", false),
        ] {
            let node =
                serde_json::json!({"metadata":{"name":name,"uid":id,"labels":{"pool":pool}}});
            assert_eq!(route_matches(&node, Some(&routes), None), Some(expected));
        }
    }

    #[test]
    fn capacity_is_bound_to_the_installed_route_and_selector() {
        let id = Uuid::new_v4();
        let selected =
            serde_json::json!({"metadata":{"name":"a","uid":id,"labels":{"pool":"dev"}}});
        let peer = serde_json::json!({"metadata":{"name":"b","uid":Uuid::new_v4(),"labels":{"pool":"dev"}}});
        let routes: CommandRoutes =
            serde_json::from_value(serde_json::json!({"a":{"uid":id,"selector":{"pool":"dev"}}}))
                .unwrap();
        assert_eq!(route_matches(&selected, Some(&routes), None), Some(true));
        assert_eq!(route_matches(&peer, Some(&routes), None), Some(false));
        assert_eq!(route_matches(&peer, None, Some(id)), Some(false));
        let mut replacement = selected.clone();
        replacement["metadata"]["uid"] = serde_json::json!(Uuid::new_v4());
        assert_eq!(
            route_matches(&replacement, Some(&routes), None),
            Some(false)
        );
        replacement["metadata"]["uid"] = serde_json::json!(id);
        replacement["metadata"]["labels"]["pool"] = serde_json::json!("other");
        assert_eq!(
            route_matches(&replacement, Some(&routes), None),
            Some(false)
        );
    }

    #[test]
    fn warm_burst_respects_node_health_sample_expiry_and_template_shape() {
        let mut entry = serde_json::json!({
            "metadata":{"name":"worker-1","labels":{
                "goldenhoop.dev.node-restriction.kubernetes.io/capacity":"high",
                "goldenhoop.dev.node-restriction.kubernetes.io/capacity-sample":
                    format!("{}.1000.1024.3",chrono::Utc::now().timestamp())
            }},
            "status":{"conditions":[{"type":"Ready","status":"True"},{"type":"MemoryPressure","status":"False"},
                {"type":"DiskPressure","status":"False"},{"type":"PIDPressure","status":"False"}],
                "runtimeHandlers":[{"name":"runsc-loopback"}]}
        });
        let limits = ResourceLimits {
            cpu_millis: 500,
            memory_bytes: 2 << 30,
            pids: 256,
        };
        let slots = |entry: &Value| {
            NodeList {
                enabled: true,
                items: vec![observation(entry).unwrap()],
                ..Default::default()
            }
            .warm_burst_slots(&limits)
        };
        assert_eq!(slots(&entry), Some(1));
        entry["spec"] = serde_json::json!({"unschedulable":true});
        assert_eq!(slots(&entry), Some(0));
        entry["spec"]["unschedulable"] = false.into();
        entry["spec"]["taints"] = serde_json::json!([{"effect":"NoSchedule"}]);
        assert_eq!(slots(&entry), Some(0));
        entry["spec"]["taints"] = serde_json::json!([]);
        entry["status"]["conditions"][1]["status"] = "Unknown".into();
        assert_eq!(slots(&entry), Some(0));
        entry["status"]["conditions"][1]["status"] = "True".into();
        assert_eq!(slots(&entry), Some(0));
        entry["status"]["conditions"][1]["status"] = "False".into();
        assert_eq!(slots(&entry), Some(1));
        let mut aged = observation(&entry).unwrap();
        aged.estimate.as_mut().unwrap().timestamp -= 180;
        assert_eq!(
            NodeList {
                enabled: true,
                items: vec![aged],
                ..Default::default()
            }
            .warm_burst_slots(&limits),
            Some(0)
        );
        entry["metadata"]["labels"]["goldenhoop.dev.node-restriction.kubernetes.io/capacity-sample"] =
            "1.1000.1024.99".into();
        assert_eq!(slots(&entry), Some(0));
        entry["metadata"]["labels"]["goldenhoop.dev.node-restriction.kubernetes.io/capacity-sample"] =
            format!("{}.1000.1024.99", chrono::Utc::now().timestamp() + 600).into();
        assert_eq!(slots(&entry), Some(0));
        assert_eq!(NodeList::default().warm_burst_slots(&limits), None);
    }

    #[test]
    fn inventory_omits_host_identifiers_and_never_guesses_support() {
        let node = observation(&serde_json::json!({
            "metadata":{"name":"worker-1","annotations":{"secret":"PRIVATE"},"labels":{
              "node-role.kubernetes.io/control-plane":"true",
              "goldenhoop.io.node-restriction.kubernetes.io/firecracker-pool":"PRIVATE"}},
            "spec":{"taints":[{"effect":"NoSchedule","key":"PRIVATE"}]},
            "status":{"allocatable":{"cpu":"4","nvidia.com/gpu":"1"},
                "conditions":[{"type":"Ready","status":"True"}],
                "runtimeHandlers":[{"name":"runsc-loopback"}],"nodeInfo":{"machineID":"PRIVATE","kubeletVersion":"v1.36.1","osImage":"Ubuntu","architecture":"amd64","containerRuntimeVersion":"containerd://2.3"}}
        }))
        .unwrap();
        assert!(node.ready);
        assert_eq!(node.handlers, ["runsc-loopback"]);
        assert!(node.kvm.is_none());
        assert!(node.control_plane && node.desktop_pool && node.requires_toleration);
        assert_eq!(node.kubelet_version.as_deref(), Some("v1.36.1"));
        assert_eq!(node.os_image.as_deref(), Some("Ubuntu"));
        assert!(!serde_json::to_string(&node).unwrap().contains("PRIVATE"));
    }
}
