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
