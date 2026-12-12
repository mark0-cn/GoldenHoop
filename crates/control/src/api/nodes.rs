//! Read-only, explicitly configured Kubernetes Node observations. The API
//! never accepts an endpoint or a cluster credential from a browser request.
use super::*;
use crate::security::Principal;
use axum::Extension;
use serde_json::Value;

#[derive(serde::Serialize, utoipa::ToSchema)]
pub(super) struct NodeList {
    enabled: bool,
    items: Vec<Node>,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct Node {
    #[serde(skip)]
    usage: Option<Usage>,
    name: String,
    capacity_tier: Option<String>,
    estimate: Option<CapacityEstimate>,
    pressure: Vec<String>,
    ready: bool,
    cordoned: bool,
    cpu: Option<String>,
    memory: Option<String>,
    gpus: Option<String>,
    kvm: Option<String>,
    handlers: Vec<String>,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct CapacityEstimate {
    cpu_millis: u32,
    memory_mib: u32,
    slots: u32,
}

fn estimate(entry: &Value) -> Option<CapacityEstimate> {
    let raw = entry["metadata"]["labels"]["goldenhoop.dev.node-restriction.kubernetes.io/capacity-sample"].as_str()?;
    let mut fields = raw.split('.');
    let timestamp = fields.next()?.parse::<i64>().ok()?;
    if !(-10..=120).contains(&chrono::Utc::now().timestamp().saturating_sub(timestamp)) {
        return None;
    }
    let cpu_millis = fields.next()?.parse().ok()?;
    let memory_mib = fields.next()?.parse().ok()?;
    let slots = fields.next()?.parse().ok()?;
    (fields.next().is_none() && cpu_millis > 0 && memory_mib > 0).then_some(CapacityEstimate {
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
    let ready = status["conditions"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|c| c["type"] == "Ready" && c["status"] == "True")
    });
    let handlers = status["runtimeHandlers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|handler| handler["name"].as_str())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    let estimate = estimate(entry);
    let usage =
        entry["metadata"]["labels"]["goldenhoop.dev.node-restriction.kubernetes.io/capacity-usage"]
            .as_str()
            .and_then(|sample| {
                let mut pieces = sample.split('.');
                let at = pieces.next()?.parse::<i64>().ok()?;
                let cpu = pieces.next()?.parse().ok()?;
                let ram = pieces.next()?.parse().ok()?;
                let cpu_limit = pieces.next()?.parse().ok()?;
                let ram_limit = pieces.next()?.parse().ok()?;
                (pieces.next().is_none()
                    && cpu_limit > 0
                    && ram_limit > 0
                    && (-10..=120).contains(&chrono::Utc::now().timestamp().saturating_sub(at)))
                .then_some(Usage {
                    count: 1,
                    cpu,
                    ram,
                    cpu_limit,
                    ram_limit,
                })
            });
    Ok(Node {
        usage,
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
    })
}

#[utoipa::path(get, path="/v1/nodes", operation_id="listClusterNodes",
    summary="Read reported node status and allocatable resources when configured",
    responses((status=200, description="Sanitized observations", body=NodeList),
              (status="default",description="Access denied or cluster unavailable", body=ApiError)))]
pub(super) async fn list(
    Extension(principal): Extension<Principal>,
) -> Result<Json<NodeList>, HttpError> {
    if principal
        .key
        .as_ref()
        .is_some_and(|k| k.resources != KeyResources::All)
    {
        return Err(ApiError::new(ErrorCode::Forbidden, "global read access required").into());
    }
    inventory().await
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
    let inventory = inventory().await?.0;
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

async fn inventory() -> Result<Json<NodeList>, HttpError> {
    let Some(dir) = std::env::var_os("GOLDENHOOP_NODE_OBSERVER_DIR") else {
        return Ok(Json(NodeList {
            enabled: false,
            items: vec![],
        }));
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
            items.push(observation(item)?);
        }
        let next = page["metadata"]["continue"].as_str().unwrap_or("");
        if next.is_empty() {
            return Ok(Json(NodeList {
                enabled: true,
                items,
            }));
        }
        if cursor == next {
            break;
        }
        cursor = next.to_owned();
    }
    Err(unavailable().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_omits_host_identifiers_and_never_guesses_support() {
        let node = observation(&serde_json::json!({
            "metadata":{"name":"worker-1","annotations":{"secret":"PRIVATE"}},
            "status":{"allocatable":{"cpu":"4","nvidia.com/gpu":"1"},
                "conditions":[{"type":"Ready","status":"True"}],
                "runtimeHandlers":[{"name":"runsc-loopback"}],"nodeInfo":{"machineID":"PRIVATE"}}
        }))
        .unwrap();
        assert!(node.ready);
        assert_eq!(node.handlers, ["runsc-loopback"]);
        assert!(node.kvm.is_none());
        assert!(!serde_json::to_string(&node).unwrap().contains("PRIVATE"));
    }
}
