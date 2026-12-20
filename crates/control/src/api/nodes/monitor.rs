//! Authenticated, read-only observations. The API may be on a different
//! machine from every worker, so only the installation-pinned node with
//! this kernel's boot ID may receive host data.
use super::{Node, Usage};
use crate::worker::metrics::DesktopCapacity;
use serde_json::Value;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use uuid::Uuid;

#[derive(serde::Serialize, utoipa::ToSchema)]
pub(super) struct NodeMetrics {
    source: &'static str,
    sampled_at: chrono::DateTime<chrono::Utc>,
    cpu_millis: u64,
    cpu_total_millis: u64,
    memory_used_bytes: u64,
    memory_total_bytes: u64,
    /// Root filesystem only. No projection from ephemeral storage requests.
    disk_used_bytes: Option<u64>,
    disk_total_bytes: Option<u64>,
    /// Device access and API version, independent of KubeVirt resource counts.
    kvm_available: Option<bool>,
    /// Native upper bound for the default 1 core / 512 MiB desktop.
    desktop_limit: Option<u32>,
    desktop_installation_id: Option<Uuid>,
    /// Native VM reservations only, including prewarmed and uncollected instances.
    #[serde(skip_serializing_if = "Option::is_none")]
    desktop_reserved: Option<u64>,
    /// Remaining default VM slots before shared quota and node pressure checks.
    #[serde(skip_serializing_if = "Option::is_none")]
    desktop_available: Option<u32>,
}

impl NodeMetrics {
    pub(super) fn reported(usage: Usage, at: i64) -> Option<Self> {
        Some(Self {
            source: "capacity",
            sampled_at: chrono::DateTime::from_timestamp(at, 0)?,
            cpu_millis: usage.cpu,
            cpu_total_millis: usage.cpu_limit,
            memory_used_bytes: usage.ram,
            memory_total_bytes: usage.ram_limit,
            disk_used_bytes: None,
            disk_total_bytes: None,
            kvm_available: None,
            desktop_limit: None,
            desktop_installation_id: None,
            desktop_reserved: None,
            desktop_available: None,
        })
    }
}

#[derive(Clone, Copy)]
struct Ticks {
    total: u64,
    idle: u64,
    cores: u64,
}
fn ticks(stat: &str) -> Option<Ticks> {
    let mut lines = stat.lines();
    let mut fields = lines.next()?.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    // user and nice already include guest time. iowait is idle.
    let t = fields
        .take(8)
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    if t.len() != 8 {
        return None;
    }
    let cores = lines
        .take_while(|line| {
            line.starts_with("cpu") && line.as_bytes().get(3).is_some_and(u8::is_ascii_digit)
        })
        .count() as u64;
    let idle = t[3].checked_add(t[4])?;
    (cores > 0).then_some(Ticks {
        total: t.into_iter().try_fold(0u64, u64::checked_add)?,
        idle,
        cores,
    })
}

fn cpu_usage(prev: Ticks, next: Ticks) -> Option<(u64, u64)> {
    if prev.cores != next.cores {
        return None;
    }
    let total = next.total.checked_sub(prev.total)?;
    let busy = total.checked_sub(next.idle.checked_sub(prev.idle)?)?;
    let max = next.cores.checked_mul(1000)?;
    Some((busy.checked_mul(max)?.checked_div(total)?, max))
}

async fn cpu() -> Option<(u64, u64)> {
    struct Reading {
        at: Instant,
        ticks: Ticks,
        usage: (u64, u64),
    }
    static LAST: Mutex<Option<Reading>> = Mutex::const_new(None);
    let mut last = LAST.lock().await;
    if let Some(r) = last
        .as_ref()
        .filter(|r| r.at.elapsed() < Duration::from_secs(2))
    {
        return Some(r.usage);
    }
    let prev = if let Some(r) = last
        .as_ref()
        .filter(|r| r.at.elapsed() < Duration::from_secs(25))
    {
        r.ticks
    } else {
        let first = ticks(&tokio::fs::read_to_string("/proc/stat").await.ok()?)?;
        tokio::time::sleep(Duration::from_millis(250)).await;
        first
    };
    let next = ticks(&tokio::fs::read_to_string("/proc/stat").await.ok()?)?;
    let usage = cpu_usage(prev, next)?;
    *last = Some(Reading {
        at: Instant::now(),
        ticks: next,
        usage,
    });
    Some(usage)
}

fn memory(info: &str) -> Option<(u64, u64)> {
    let read = |name: &str| {
        let mut value = info
            .lines()
            .find_map(|l| l.strip_prefix(name))?
            .split_whitespace();
        let amount = value.next()?.parse::<u64>().ok()?;
        (value.next()? == "kB").then_some(amount.checked_mul(1024)?)
    };
    let total = read("MemTotal:")?;
    let available = read("MemAvailable:")?;
    (total > 0).then_some((total.checked_sub(available)?, total))
}

fn identity_matches(node: &Value, uid: Uuid, boot: Option<Uuid>) -> bool {
    !uid.is_nil()
        && node["metadata"]["uid"]
            .as_str()
            .and_then(|v| v.parse().ok())
            == Some(uid)
        && boot.is_some_and(|b| {
            !b.is_nil()
                && node["status"]["nodeInfo"]["bootID"]
                    .as_str()
                    .and_then(|v| v.parse().ok())
                    == Some(b)
        })
}

pub(super) enum DesktopSource {
    Skip,
    Separate,
    Shared(Option<DesktopCapacity>),
}

pub(super) async fn registered_desktop(app: &super::App) -> Option<DesktopCapacity> {
    use goldenhoop_protocol::Availability;
    let worker = app
        .store
        .worker_for_profile("local-firecracker")
        .await
        .ok()?;
    if !worker
        .profiles
        .iter()
        .any(|p| p.id == "local-firecracker" && p.availability == Availability::Available)
    {
        return None;
    }
    let sample = super::call_selected::<Option<DesktopCapacity>>(
        app,
        &worker,
        "/internal/desktop-capacity",
        &(),
    )
    .await
    .ok()??;
    (sample.worker == worker.id
        && sample.installation == app.store.installation_id()
        && sample.available <= sample.limit)
        .then_some(sample)
}

fn native_pool(entry: &Value) -> Option<&str> {
    entry["metadata"]["labels"]["goldenhoop.io.node-restriction.kubernetes.io/firecracker-pool"]
        .as_str()
        .filter(|p| !p.is_empty())
}

impl DesktopSource {
    fn verified(&self, entry: &Value, uid: Uuid) -> Option<&DesktopCapacity> {
        let Self::Shared(Some(sample)) = self else {
            return None;
        };
        (sample.uid == uid
            && entry["metadata"]["name"] == sample.node
            && native_pool(entry) == Some(sample.pool.as_str())
            && identity_matches(entry, uid, Some(sample.boot)))
        .then_some(sample)
    }
}

#[cfg(target_os = "linux")]
fn desktop(pool: &str, name: &str, uid: Uuid) -> Option<(Uuid, u32)> {
    use goldenhoop_firecracker::lifecycle::DriverConfig;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;
    let dir = Path::new("/etc/goldenhoop-desktop");
    let path = dir.join("kubernetes.json");
    for p in [dir, path.as_path()] {
        let meta = std::fs::symlink_metadata(p).ok()?;
        if meta.uid() != 0 || meta.mode() & 0o022 != 0 || meta.file_type().is_symlink() {
            return None;
        }
    }
    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() > 65536 || pool.is_empty() {
        return None;
    }
    let placement: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    if placement["node"] != name
        || placement["scope"]["pool"] != pool
        || placement["scope"]["eligibleNodes"][name] != uid.to_string()
    {
        return None;
    }
    let cfg = DriverConfig::read(&dir.join("firecracker.json")).ok()?;
    cfg.desktop_rootfs_sha256.as_ref()?;
    Some((cfg.installation_id, cfg.guest_limit(1000, 512 << 20)))
}

async fn sample(entry: &Value, uid: Uuid, source: &DesktopSource) -> Option<NodeMetrics> {
    let (cpu_millis, cpu_total_millis) = cpu().await?;
    let (memory_used_bytes, memory_total_bytes) =
        memory(&tokio::fs::read_to_string("/proc/meminfo").await.ok()?)?;
    #[cfg(target_os = "linux")]
    let (kvm_available, limits) = {
        let name = entry["metadata"]["name"].as_str()?.to_owned();
        // Only older federated deployments can combine a separate installation
        // with the API node. Never consult that path in a shared deployment.
        let pool = native_pool(entry)
            .filter(|_| matches!(source, DesktopSource::Separate))
            .map(str::to_owned);
        tokio::task::spawn_blocking(move || {
            (
                goldenhoop_firecracker::kvm::device_available(),
                pool.and_then(|p| desktop(&p, &name, uid)),
            )
        })
        .await
        .ok()?
    };
    #[cfg(not(target_os = "linux"))]
    let (kvm_available, limits) = {
        let _ = (entry, uid);
        (None, None::<(Uuid, u32)>)
    };
    let disk = tokio::task::spawn_blocking(|| fs2::statvfs("/").ok())
        .await
        .ok()
        .flatten();
    let shared = source.verified(entry, uid);
    // A restricted API pod should never receive /dev/kvm. Only an authenticated
    // capacity report for this exact node and boot can confirm its availability.
    let kvm_available = if std::env::var_os("GOLDENHOOP_POD_READY_DIR").is_some() {
        shared.map(|_| true)
    } else {
        kvm_available
    };
    let (desktop_installation_id, desktop_limit) =
        shared.map(|s| (s.installation, s.limit)).or(limits).unzip();
    Some(NodeMetrics {
        source: "host",
        sampled_at: chrono::Utc::now(),
        cpu_millis,
        cpu_total_millis,
        memory_used_bytes,
        memory_total_bytes,
        disk_used_bytes: disk
            .as_ref()
            .and_then(|d| d.total_space().checked_sub(d.free_space())),
        disk_total_bytes: disk.as_ref().map(|d| d.total_space()),
        kvm_available,
        desktop_limit,
        desktop_installation_id,
        desktop_reserved: shared.map(|s| s.reserved),
        desktop_available: shared.map(|s| s.available),
    })
}

pub(super) async fn attach(
    node: &mut Node,
    entry: &Value,
    uid: Uuid,
    details: bool,
    desktop: &DesktopSource,
) {
    if entry["metadata"]["uid"] != uid.to_string() {
        return;
    }
    let boot = tokio::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .await
        .ok()
        .and_then(|s| s.trim().parse().ok());
    node.monitor_state = "unavailable";
    if !identity_matches(entry, uid, boot) {
        return;
    }
    if let Some(m) = sample(entry, uid, desktop).await {
        node.monitor_state = "active";
        node.usage = Some(Usage {
            count: 1,
            cpu: m.cpu_millis,
            ram: m.memory_used_bytes,
            cpu_limit: m.cpu_total_millis,
            ram_limit: m.memory_total_bytes,
        });
        // This is a display estimate only. Do not feed raw CPU usage into
        // adaptive prewarming or overwrite reservation-aware operator hints.
        if details && node.estimate.is_none() && node.pressure_known {
            let cpu = m.cpu_total_millis.saturating_sub(m.cpu_millis);
            let ram = m.memory_total_bytes.saturating_sub(m.memory_used_bytes);
            let blocked =
                !node.ready || !node.accepts_standby || node.cordoned || !node.pressure.is_empty();
            let slots = if blocked {
                0
            } else {
                (cpu / 1000).min(ram >> 30)
            };
            let headroom = (cpu as f64 / m.cpu_total_millis as f64)
                .min(ram as f64 / m.memory_total_bytes as f64);
            let tier = if blocked {
                "blocked"
            } else if slots == 0 {
                "full"
            } else if headroom >= 0.6 {
                "high"
            } else if headroom >= 0.3 {
                "medium"
            } else {
                "low"
            };
            node.capacity_tier = Some(tier.into());
            node.estimate = Some(super::CapacityEstimate {
                timestamp: m.sampled_at.timestamp(),
                cpu_millis: 1000,
                memory_mib: 1024,
                slots: slots.min(u64::from(u32::MAX)) as u32,
            });
        }
        node.metrics = Some(m);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn measured_usage_excludes_idle_and_double_counted_guest() {
        let a = ticks("cpu  10 0 20 90 5 0 0 0 8 0\ncpu0 1\ncpu1 2").unwrap();
        let b = ticks("cpu  30 0 30 150 15 0 0 0 28 0\ncpu0 1\ncpu1 2").unwrap();
        assert_eq!(cpu_usage(a, b), Some((600, 2000)));
        assert_eq!(cpu_usage(b, a), None);
        assert_eq!(cpu_usage(a, a), None);
        assert_eq!(
            memory("MemTotal: 100 kB\nMemAvailable: 55 kB"),
            Some((45 * 1024, 100 * 1024))
        );
        assert_eq!(memory("MemTotal: 70 kB"), None);
        assert_eq!(memory("MemTotal: 100 kB\nMemAvailable: 101 kB"), None);
    }

    #[test]
    fn shared_capacity_belongs_to_one_boot_of_the_selected_pool_member() {
        let uid = Uuid::new_v4();
        let boot = Uuid::new_v4();
        let cap = DesktopSource::Shared(Some(DesktopCapacity {
            installation: Uuid::new_v4(),
            worker: Uuid::new_v4(),
            node: "worker".into(),
            uid,
            boot,
            pool: "pool-a".into(),
            limit: 4,
            reserved: 1,
            available: 2,
        }));
        let entry = serde_json::json!({
            "metadata":{"name":"worker","uid":uid,"labels":{"goldenhoop.io.node-restriction.kubernetes.io/firecracker-pool":"pool-a"}},
            "status":{"nodeInfo":{"bootID":boot}}
        });
        assert_eq!(cap.verified(&entry, uid).unwrap().available, 2);
        assert!(cap.verified(&entry, Uuid::new_v4()).is_none());
        assert!(DesktopSource::Shared(None).verified(&entry, uid).is_none());
        for pointer in [
            "/metadata/name",
            "/metadata/uid",
            "/metadata/labels/goldenhoop.io.node-restriction.kubernetes.io~1firecracker-pool",
            "/status/nodeInfo/bootID",
        ] {
            let mut other = entry.clone();
            *other.pointer_mut(pointer).unwrap() = serde_json::json!(Uuid::new_v4());
            assert!(cap.verified(&other, uid).is_none());
        }
    }

    #[test]
    fn matching_name_alone_cannot_attribute_host_usage() {
        let uid = Uuid::new_v4();
        let boot = Uuid::new_v4();
        let node = serde_json::json!({"metadata":{"name":"worker","uid":uid},"status":{"nodeInfo":{"bootID":boot}}});
        assert!(identity_matches(&node, uid, Some(boot)));
        assert!(!identity_matches(&node, Uuid::new_v4(), Some(boot)));
        assert!(!identity_matches(&node, uid, Some(Uuid::new_v4())));
        assert!(!identity_matches(&node, uid, None));
    }
}
