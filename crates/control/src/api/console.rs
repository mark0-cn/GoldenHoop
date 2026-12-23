//! Immutable, credential-free assets. All instance data is fetched from
//! the ordinary authenticated API, including when served behind a prefix.
use super::{Router, desktop_viewer::asset, get};

#[derive(serde::Serialize, utoipa::ToSchema)]
pub(super) struct HostResources {
    startup_samples: Vec<RuntimeTiming>,
    logical_cpus: Option<usize>,
    memory_bytes: Option<u64>,
    available_memory_bytes: Option<u64>,
    disk_bytes: Option<u64>,
    available_disk_bytes: Option<u64>,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct RuntimeTiming {
    profile: String,
    operation: String,
    count: usize,
    p50_ms: u64,
    p95_ms: u64,
}

/// Aggregate resources visible to the API process. A container's view can
/// differ from its node. Never pass mount paths or raw host data to callers.
#[utoipa::path(get, path="/v1/host-resources", operation_id="getHostResources",
    summary="Read capacity visible to the API process",
    responses((status=200, description="Available system observations", body=HostResources),
              (status="default",description="Access denied", body=goldenhoop_protocol::ApiError)))]
pub(super) async fn resources(
    axum::extract::State(app): axum::extract::State<super::AppState>,
    axum::Extension(principal): axum::Extension<crate::security::Principal>,
) -> Result<axum::Json<HostResources>, super::HttpError> {
    use goldenhoop_protocol::{ApiError, ErrorCode, KeyResources};
    if principal
        .key
        .as_ref()
        .is_some_and(|k| k.resources != KeyResources::All)
    {
        return Err(ApiError::new(ErrorCode::Forbidden, "global read access required").into());
    }
    let mem = tokio::fs::read_to_string("/proc/meminfo")
        .await
        .unwrap_or_default();
    let memory = |field: &str| {
        mem.lines()
            .find_map(|line| line.strip_prefix(field))?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()?
            .checked_mul(1024)
    };
    let disk = tokio::task::spawn_blocking(|| fs2::statvfs("/").ok())
        .await
        .ok()
        .flatten();
    let mut groups = std::collections::BTreeMap::new();
    for (profile, kind, ms) in app.store.startup_samples().await? {
        groups
            .entry((profile, kind))
            .or_insert_with(Vec::new)
            .push(ms);
    }
    let startup_samples = groups
        .into_iter()
        .map(|((profile, operation), mut samples)| {
            samples.sort_unstable();
            let count = samples.len();
            RuntimeTiming {
                profile,
                operation,
                count,
                p50_ms: samples[(count - 1) / 2],
                p95_ms: samples[(count * 95).div_ceil(100) - 1],
            }
        })
        .collect();
    Ok(axum::Json(HostResources {
        startup_samples,
        logical_cpus: std::thread::available_parallelism().ok().map(|n| n.get()),
        memory_bytes: memory("MemTotal:"),
        available_memory_bytes: memory("MemAvailable:"),
        disk_bytes: disk.as_ref().map(|d| d.total_space()),
        available_disk_bytes: disk.as_ref().map(|d| d.available_space()),
    }))
}

/// Static console assets shared by the loopback API and the TLS entry point.
pub fn routes() -> Router {
    let javascript = "application/javascript; charset=utf-8";
    Router::new()
        .route(
            "/console",
            get(|| async { axum::response::Redirect::permanent("console/") }),
        )
        .route(
            "/console/",
            get(|| async { asset("text/html; charset=utf-8", include_str!("console.html")) }),
        )
        .route(
            "/console/app.css",
            get(|| async { asset("text/css; charset=utf-8", concat!(include_str!("console.css"),"\n",include_str!("console_workbench.css"),"\n",include_str!("desktop_tools.css"),"\n",include_str!("console_flow.css"))) }),
        )
        .route(
            "/console/app.js",
            get(move || async move { asset(javascript, include_str!("console.js")) }),
        )
        .route("/console/accounts.js",get(move||async move{asset(javascript,include_str!("console_accounts.js"))}))
        .route("/console/configs.js",get(move||async move{asset(javascript,include_str!("console_configs.js"))}))
        .route("/console/source.js",get(move||async move{asset(javascript,include_str!("console_source.js"))}))
        .route("/console/reconnect.js",get(move||async move{asset(javascript,include_str!("console_reconnect.js"))}))
        .route("/console/drive.js",get(move||async move{asset(javascript,include_str!("console_drive.js"))}))
        .route("/console/team.js",get(move||async move{asset(javascript,include_str!("console_team.js"))}))
        .route("/console/team_access.js",get(move||async move{asset(javascript,include_str!("console_team_access.js"))}))
        .route("/console/team_assets.js",get(move||async move{asset(javascript,include_str!("console_team_assets.js"))}))
        .route("/console/desk.js",get(move||async move{asset(javascript,include_str!("console_desk.js"))}))
        .route("/console/desktop_tools.js",get(move||async move{asset(javascript,include_str!("console_desktop_tools.js"))}))
        .route("/console/recovery.js",get(move||async move{asset(javascript,include_str!("console_recovery.js"))}))
        .route("/console/flow.js",get(move||async move{asset(javascript,include_str!("console_flow.js"))}))
        .route("/console/storage.js",get(move||async move{asset(javascript,include_str!("console_storage.js"))}))
        .route("/console/testing.js",get(move||async move{asset(javascript,include_str!("console_testing.js"))}))
        .route("/console/capacity.js",get(move||async move{asset(javascript,include_str!("console_capacity.js"))}))
        .route("/console/disks.js",get(move||async move{asset(javascript,include_str!("console_disks.js"))}))
        .route("/console/versions.js",get(move||async move{asset(javascript,include_str!("console_versions.js"))}))
        .route("/console/qemu.js",get(move||async move{asset(javascript,include_str!("console_qemu.js"))}))
        .route("/console/workbench.js",get(move||async move{asset(javascript,include_str!("console_workbench.js"))}))
        .route("/console/navigation.js",get(move||async move{asset(javascript,include_str!("console_navigation.js"))}))
        .route("/console/launch.js",get(move||async move{asset(javascript,include_str!("console_launch.js"))}))
        .route("/console/explorer.js",get(move||async move{asset(javascript,include_str!("console_explorer.js"))}))
        .route("/console/agent.js",get(move||async move{asset(javascript,include_str!("console_agent.js"))}))
        .route("/console/operations.js",get(move||async move{asset(javascript,include_str!("console_operations.js"))}))
        .route("/console/preview.html",get(||async{
            let mut page=asset("text/html; charset=utf-8",include_str!("console_preview.html"));
            page.headers_mut().insert(axum::http::header::CONTENT_SECURITY_POLICY,axum::http::HeaderValue::from_static("default-src 'none'; frame-src 'self' blob:; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"));
            page
        }))
        .route("/console/preview.js",get(move||async move{asset(javascript,include_str!("console_preview.js"))}))
        .route("/console/projects.js",get(move||async move {asset(javascript,include_str!("console_projects.js"))}))
        .route("/console/jobs.js",get(move ||async move { asset(javascript,include_str!("console_jobs.js")) }))
        .route(
            "/console/inventory.js",
            get(move || async move { asset(javascript, include_str!("console_inventory.js")) }),
        )
        .route(
            "/console/skill.js",
            get(move || async move { asset(javascript, include_str!("console_skill.js")) }),
        )
        .merge(super::skill::routes())
        .route(
            "/console/panels.js",
            get(move || async move { asset(javascript, include_str!("console_panels.js")) }),
        )
        .route(
            "/console/ui.js",
            get(move || async move { asset(javascript, include_str!("console_ui.js")) }),
        )
        .route(
            "/console/choices.js",
            get(move || async move { asset(javascript, include_str!("console_choices.js")) }),
        )
        .route("/console/terminal.js",get(move || async move {asset(javascript,include_str!("console_terminal.js"))}))
        .route("/console/xterm.mjs",get(move || async move {asset(javascript,include_str!("vendor/xterm/xterm.mjs"))}))
        .route("/console/addon-fit.mjs",get(move || async move {asset(javascript,include_str!("vendor/xterm/addon-fit.mjs"))}))
        .route("/console/xterm.css",get(|| async {asset("text/css; charset=utf-8",include_str!("vendor/xterm/xterm.css"))}))
        .route("/console/xterm-license.txt",get(|| async {asset("text/plain; charset=utf-8",concat!(include_str!("vendor/xterm/LICENSE"),"\n",include_str!("vendor/xterm/LICENSE-fit")))}))
        .route(
            "/console/quota.js",
            get(move || async move { asset(javascript, include_str!("console_quota.js")) }),
        )
        .route(
            "/console/evaluation.js",
            get(move || async move { asset(javascript, include_str!("console_evaluation.js")) }),
        )
        .route(
            "/console/provision.js",
            get(move || async move { asset(javascript, super::desktop_viewer::PROVISION_JS) }),
        )
}
