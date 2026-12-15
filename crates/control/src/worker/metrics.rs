//! Worker-only observations go over the existing authenticated loopback RPC.
use super::*;
use goldenhoop_store::{LATENCY_MILLIS, WorkClass};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    sync::{Mutex as SyncMutex, OnceLock},
};

#[derive(Default)]
pub(super) struct WorkerMetrics {
    histograms: SyncMutex<BTreeMap<String, Histogram>>,
    queues: SyncMutex<BTreeMap<String, QueueSample>>,
    cleanup_failures: AtomicU64,
    residues: AtomicU64,
    storage: OnceLock<(PathBuf, u64)>,
    #[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes"))]
    desktop: OnceLock<goldenhoop_firecracker::lifecycle::DriverConfig>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Histogram {
    pub buckets: Vec<u64>,
    pub total_ms: u64,
    pub count: u64,
    pub failures: u64,
}

impl Histogram {
    pub(crate) fn add(&mut self, upper_ms: i64, count: u64, total_ms: u64) {
        self.buckets.resize(LATENCY_MILLIS.len(), 0);
        for (bucket, upper) in self.buckets.iter_mut().zip(LATENCY_MILLIS) {
            if upper_ms >= 0 && upper_ms <= *upper {
                *bucket = bucket.saturating_add(count);
            }
        }
        self.total_ms = self.total_ms.saturating_add(total_ms);
        self.count = self.count.saturating_add(count);
    }
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub(crate) struct QueueSample {
    pub depth: usize,
    pub limit: usize,
    #[serde(default)]
    pub active: usize,
    #[serde(default)]
    pub reduced: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Sample {
    pub histograms: BTreeMap<String, Histogram>,
    #[serde(default)]
    pub queues: BTreeMap<String, QueueSample>,
    pub cleanup_failures: u64,
    pub residues: u64,
    pub checkpoint_disk: Option<(u64, u64, u64)>,
}

impl WorkerMetrics {
    pub(super) fn queue(&self, class: WorkClass, sample: QueueSample) {
        let name = match class {
            WorkClass::Command => "command",
            WorkClass::Cleanup => "cleanup",
            WorkClass::Lifecycle => "lifecycle",
            WorkClass::Inspection => "inspection",
            WorkClass::Artifact => "artifact",
        };
        let mut queues = self.queues.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(previous) = queues.get_mut(name) {
            *previous = sample;
        } else {
            queues.insert(name.into(), sample);
        }
    }

    pub(super) fn dispatch(&self, action: &'static str, created_at: chrono::DateTime<Utc>) {
        // API and worker clocks may differ on a remote installation.
        if let Ok(elapsed) = (Utc::now() - created_at).to_std() {
            self.observe(action, elapsed, true);
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn set_checkpoint_storage(&self, path: PathBuf, limit: u64) {
        let _ = self.storage.set((path, limit));
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes"))]
    pub(super) fn set_desktop(&self, config: goldenhoop_firecracker::lifecycle::DriverConfig) {
        let _ = self.desktop.set(config);
    }

    pub(super) fn observe(&self, kind: &'static str, elapsed: Duration, success: bool) {
        let mut values = self
            .histograms
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let histogram = values.entry(kind.into()).or_default();
        let ms = elapsed.as_millis().min(i64::MAX as u128) as i64;
        histogram.add(ms, 1, ms as u64);
        if !success {
            histogram.failures = histogram.failures.saturating_add(1);
        }
    }

    pub(super) fn cleanup_failure(&self) {
        self.cleanup_failures.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn residue(&self) {
        self.residues.fetch_add(1, Ordering::Relaxed);
    }
}

impl Worker {
    pub(super) async fn measure_blob<T>(
        &self,
        action: &'static str,
        call: impl Future<Output = Result<T, ApiError>>,
    ) -> Result<T, ApiError> {
        let started = Instant::now();
        let result = call.await;
        if self.artifacts.local_root().is_none() {
            self.metrics
                .observe(action, started.elapsed(), result.is_ok());
        }
        result
    }
}

/// Internal only. The API binds this observation to the registered worker and
/// the current Kubernetes Node before including any numbers in its response.
#[derive(Serialize, Deserialize)]
pub(crate) struct DesktopCapacity {
    pub installation: Uuid,
    pub worker: Uuid,
    pub node: String,
    pub uid: Uuid,
    pub boot: Uuid,
    pub pool: String,
    pub limit: u32,
    pub reserved: u64,
    pub available: u32,
}

pub(super) async fn desktop_capacity(
    State(worker): State<Arc<Worker>>,
) -> Json<Option<DesktopCapacity>> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes"))]
    {
        Json(worker.desktop_capacity().await)
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes")))]
    {
        let _ = worker;
        Json(None)
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes"))]
impl Worker {
    async fn desktop_capacity(&self) -> Option<DesktopCapacity> {
        use goldenhoop_firecracker::lifecycle::VM_HOST_MEMORY_OVERHEAD_MIB;
        let (node, uid, boot, pool) = self.desktop_placement.as_ref()?.observation_target()?;
        let mut cfg = self.metrics.desktop.get()?.clone();
        let used = self.store.firecracker_reservations().await.ok()?;
        let limit = cfg.guest_limit(1000, 512 << 20);
        // A larger guest can consume several default-size CPU or memory slots.
        // The driver also subtracts its fixed manager and staging budgets.
        let overhead = used
            .sandboxes
            .saturating_mul(u64::from(VM_HOST_MEMORY_OVERHEAD_MIB) << 20);
        let cap = &mut cfg.capacity;
        cap.max_vms = cap
            .max_vms
            .saturating_sub(u32::try_from(used.sandboxes).ok()?);
        cap.cpu_millis = cap
            .cpu_millis
            .saturating_sub(u32::try_from(used.cpu_millis).ok()?);
        cap.memory_bytes = cap
            .memory_bytes
            .saturating_sub(used.memory_bytes.saturating_add(overhead));
        Some(DesktopCapacity {
            installation: cfg.installation_id,
            worker: self.registration.id,
            node: node.to_owned(),
            uid,
            boot,
            pool: pool.to_owned(),
            limit,
            reserved: used.sandboxes,
            available: cfg.guest_limit(1000, 512 << 20),
        })
    }
}

pub(super) async fn read(State(worker): State<Arc<Worker>>) -> Json<Sample> {
    let metrics = &worker.metrics;
    let checkpoint_disk = if let Some((root, limit)) = metrics.storage.get().cloned() {
        tokio::task::spawn_blocking(move || {
            fs2::statvfs(root)
                .ok()
                .map(|disk| (disk.total_space(), disk.available_space(), limit))
        })
        .await
        .ok()
        .flatten()
    } else {
        None
    };
    Json(Sample {
        queues: metrics
            .queues
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone(),
        histograms: metrics
            .histograms
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone(),
        cleanup_failures: metrics.cleanup_failures.load(Ordering::Relaxed),
        residues: metrics.residues.load(Ordering::Relaxed),
        checkpoint_disk,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overflow_and_finite_buckets_are_cumulative() {
        let mut histogram = Histogram::default();
        histogram.add(50, 2, 70);
        histogram.add(250, 1, 220);
        histogram.add(-1, 1, 480000);
        assert_eq!(&histogram.buckets[..7], &[0, 0, 0, 0, 2, 2, 3]);
        assert_eq!(histogram.count, 4);
        assert_eq!(histogram.total_ms, 480290);
    }
}
