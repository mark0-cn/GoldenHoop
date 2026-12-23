//! Bounded, restart-safe dispatch. A notification only shortens a wait. Each
//! pass walks the durable ID index once, regardless of changing slot counts.
use super::*;
use goldenhoop_store::WorkClass;
use std::collections::VecDeque;

const MAINTENANCE_PERIOD: Duration = Duration::from_millis(250);
const RETRY_PERIOD: Duration = Duration::from_millis(50);
const PRESSURE_HOLD: Duration = Duration::from_secs(5);

pub(super) async fn wake(State(worker): State<Arc<Worker>>) -> Json<()> {
    worker.wake.notify_one();
    Json(())
}

struct Lane {
    class: WorkClass,
    slots: Arc<Semaphore>,
    capacity: usize,
    ready: VecDeque<Uuid>,
    after: Option<Uuid>,
    next_scan: Instant,
}

impl Lane {
    fn new(class: WorkClass, slots: Arc<Semaphore>) -> Self {
        Self {
            class,
            capacity: slots.available_permits(),
            slots,
            ready: VecDeque::new(),
            after: None,
            next_scan: Instant::now(),
        }
    }

    fn limit(&self, pressure: bool) -> usize {
        if pressure && self.class != WorkClass::Cleanup {
            self.capacity.div_ceil(2)
        } else {
            self.capacity
        }
    }

    fn available(&self, pressure: bool) -> bool {
        self.capacity - self.slots.available_permits() < self.limit(pressure)
    }

    fn due(&self, now: Instant, pressure: bool) -> bool {
        self.available(pressure) && (!self.ready.is_empty() || self.next_scan <= now)
    }

    fn wake(&mut self) {
        if self.class != WorkClass::Inspection {
            // Never rewind the cursor on a wakeup. A continuous stream of new
            // requests must not keep older keys at the end from being served.
            self.next_scan = Instant::now();
        }
    }

    fn accept_page(&mut self, ids: Vec<Uuid>, size: usize, now: Instant) {
        let interval = match self.class {
            WorkClass::Inspection => Duration::from_secs(1),
            _ if self.after.is_some() || !ids.is_empty() => RETRY_PERIOD,
            WorkClass::Cleanup => Duration::from_millis(200),
            _ => Duration::from_millis(500),
        };
        self.after = if ids.len() == size {
            ids.last().copied()
        } else {
            None
        };
        self.next_scan = if self.after.is_some() {
            now
        } else {
            now + interval
        };
        self.ready = ids.into();
    }

    async fn dispatch(
        &mut self,
        worker: &Arc<Worker>,
        tasks: &mut JoinSet<()>,
        pressure: bool,
    ) -> Result<(), ApiError> {
        if self.ready.is_empty() {
            let size = self.limit(pressure) * 2;
            self.next_scan = Instant::now() + MAINTENANCE_PERIOD;
            let ids = worker
                .store
                .work_page(self.class, self.after, size as u32)
                .await?;
            self.accept_page(ids, size, Instant::now());
        }
        while self.available(pressure) {
            let Some(id) = self.ready.pop_front() else {
                break;
            };
            // A snapshot, a synchronous RPC or another lane may own this
            // sandbox. Never enqueue waiters on its mutex or block other IDs.
            let Ok(guard) = worker.lock(id).await.try_lock_owned() else {
                self.next_scan = self.next_scan.min(Instant::now() + RETRY_PERIOD);
                continue;
            };
            let Ok(permit) = self.slots.clone().try_acquire_owned() else {
                self.ready.push_front(id);
                break;
            };
            let worker = worker.clone();
            let class = self.class;
            tasks.spawn(async move {
                let (_guard, _permit) = (guard, permit);
                worker.dispatch_one(class, id).await;
            });
        }
        Ok(())
    }

    fn sample(&self, pressure: bool) -> metrics::QueueSample {
        metrics::QueueSample {
            depth: self.ready.len(),
            limit: self.limit(pressure),
            active: self.capacity - self.slots.available_permits(),
            reduced: self.limit(pressure) < self.capacity,
        }
    }
}

struct Maintenance {
    next_scan: Instant,
    next_slow_scan: Instant,
    snapshot_offset: usize,
    template_offset: usize,
    job_slots: Arc<Semaphore>,
    volume_slots: Arc<Semaphore>,
    disk_slot: Arc<Semaphore>,
    pool_slots: Arc<Semaphore>,
    volume_cursor: Option<Uuid>,
}

impl Maintenance {
    fn new() -> Self {
        Self {
            next_scan: Instant::now(),
            next_slow_scan: Instant::now(),
            snapshot_offset: 0,
            template_offset: 0,
            job_slots: Arc::new(Semaphore::new(1)),
            volume_slots: Arc::new(Semaphore::new(1)),
            disk_slot: Arc::new(Semaphore::new(1)),
            pool_slots: Arc::new(Semaphore::new(1)),
            volume_cursor: None,
        }
    }

    async fn schedule(&mut self, worker: &Arc<Worker>, tasks: &mut JoinSet<()>, pressure: bool) {
        let now = Instant::now();
        self.next_scan = now + MAINTENANCE_PERIOD;
        if now >= self.next_slow_scan {
            self.next_slow_scan = now + Duration::from_secs(1);
            if worker.store.worker_role() != goldenhoop_store::WorkerRole::DesktopNode
                && let Ok(permit) = self.job_slots.clone().try_acquire_owned()
            {
                let worker = worker.clone();
                tasks.spawn(async move {
                    let _permit = permit;
                    if let Err(error) = worker.store.advance_jobs(pressure).await {
                        report("job_reconciliation_failed", &error);
                    }
                });
            }
            if let Some(provider) = worker
                .drivers
                .get(goldenhoop_protocol::qemu::CONSOLE)
                .and_then(|d| d.copy_provider())
                .cloned()
                && let Ok(permit) = self.disk_slot.clone().try_acquire_owned()
            {
                let worker = worker.clone();
                tasks.spawn(async move {
                    let _permit = permit;
                    if let Err(e) = provider
                        .poll_disks(&worker.store, worker.registration.id, pressure)
                        .await
                    {
                        report("disk_reconciliation_failed", &e);
                    }
                });
            }
            if !pressure && let Ok(permit) = self.pool_slots.clone().try_acquire_owned() {
                let worker = worker.clone();
                tasks.spawn(async move {
                    let _permit = permit;
                    if let Err(error) = worker.refill_warm_pools().await {
                        report("sandbox_pool_refill_failed", &error);
                    }
                });
            }
            if let Err(error) = worker
                .schedule_volume_work(tasks, &self.volume_slots, &mut self.volume_cursor)
                .await
            {
                report("volume_work_scan_failed", &error);
            }
        }
        if worker.snapshot_concurrency.available_permits() > 0
            && let Err(error) = worker
                .schedule_snapshot_work(tasks, &mut self.snapshot_offset)
                .await
        {
            report("snapshot_work_scan_failed", &error);
        }
        if worker.template_concurrency.available_permits() > 0
            && let Err(error) = worker
                .schedule_template_work(tasks, &mut self.template_offset)
                .await
        {
            report("template_work_scan_failed", &error);
        }
        if worker.store.worker_role() != goldenhoop_store::WorkerRole::DesktopNode
            && let Err(error) = worker.store.settle_network_policy_changes().await
        {
            report("network_policy_change_settlement_failed", &error);
        }
    }
}

impl Worker {
    async fn dispatch_one(&self, class: WorkClass, id: Uuid) {
        if class == WorkClass::Artifact {
            if let Err(error) = self.reconcile_artifact(id).await {
                self.artifact_error(id, &error).await;
                report("artifact_reconciliation_failed", &error);
            }
            return;
        }
        let started = Instant::now();
        let result = self.reconcile(id).await;
        self.metrics
            .observe("reconcile", started.elapsed(), result.is_ok());
        if let Err(error) = result {
            if class == WorkClass::Cleanup {
                self.metrics.cleanup_failure();
            }
            if let Err(persist) = self.record_error(id, &error).await {
                report("observation_persist_failed", &persist);
            }
            report("reconciliation_failed", &error);
        }
    }

    /// Run one scheduler for the installed worker. Separate capacity for
    /// cleanup and commands protects both from slow boots and storage jobs.
    pub async fn run(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        use WorkClass::*;
        #[cfg(feature = "postgres-metadata")]
        let _listener = {
            let mut listeners = JoinSet::new();
            let worker = self.clone();
            listeners.spawn(async move { worker.store.watch_work(&worker.wake).await });
            listeners
        };
        let mut lanes = [
            Lane::new(Cleanup, Arc::new(Semaphore::new(2))),
            Lane::new(Command, Arc::new(Semaphore::new(4))),
            Lane::new(Lifecycle, Arc::new(Semaphore::new(4))),
            Lane::new(Inspection, Arc::new(Semaphore::new(2))),
            Lane::new(Artifact, self.artifact_concurrency.clone()),
        ];
        let mut tasks = JoinSet::new();
        let mut maintenance = Maintenance::new();
        let mut pressure_until = Instant::now();
        let mut pressure_check = Instant::now();
        while !*shutdown.borrow() {
            let now = Instant::now();
            let pressure = now < pressure_until;
            for lane in &lanes {
                self.metrics.queue(lane.class, lane.sample(pressure));
            }
            if !lanes.iter().any(|lane| lane.due(now, pressure)) && maintenance.next_scan > now {
                let next = lanes
                    .iter()
                    .filter(|lane| lane.available(pressure))
                    .map(|lane| lane.next_scan)
                    .fold(maintenance.next_scan, Instant::min);
                tokio::select! {
                    result = shutdown.changed() => if result.is_err() { break; },
                    _ = self.wake.notified() => lanes.iter_mut().for_each(Lane::wake),
                    result = tasks.join_next(), if !tasks.is_empty() => report_join(result),
                    _ = tokio::time::sleep_until(next.into()) => {}
                }
                continue;
            }
            if let Err(error) = self.store.check_worker_ownership().await {
                if error.code == ErrorCode::BackendUnavailable {
                    report("worker_ownership_unverified", &error);
                    tokio::select! {
                        result = shutdown.changed() => if result.is_err() { break; },
                        _ = tokio::time::sleep(MAINTENANCE_PERIOD) => {}
                    }
                    continue;
                }
                report("worker_ownership_lost", &error);
                tasks.shutdown().await;
                return;
            }
            if now >= pressure_check {
                pressure_check = now + Duration::from_secs(2);
                if resource_pressure().await {
                    pressure_until = now + PRESSURE_HOLD;
                }
            }
            for lane in &mut lanes {
                let pressure = Instant::now() < pressure_until;
                if lane.due(now, pressure) {
                    let started = Instant::now();
                    if let Err(error) = lane.dispatch(&self, &mut tasks, pressure).await {
                        report("work_scan_failed", &error);
                        pressure_until = Instant::now() + PRESSURE_HOLD;
                    }
                    if started.elapsed() > Duration::from_millis(100) {
                        pressure_until = Instant::now() + PRESSURE_HOLD;
                    }
                }
            }
            if now >= maintenance.next_scan {
                maintenance
                    .schedule(&self, &mut tasks, Instant::now() < pressure_until)
                    .await;
            }
            while let Some(result) = tasks.try_join_next() {
                report_join(Some(result));
            }
        }
        // Allow in-flight operations to finish. Crash recovery still uses owned labels.
        let drain = async { while tasks.join_next().await.is_some() {} };
        if tokio::time::timeout(Duration::from_secs(30), drain)
            .await
            .is_err()
        {
            tasks.shutdown().await;
        }
        let ids = self
            .network_tasks
            .lock()
            .await
            .keys()
            .copied()
            .collect::<Vec<_>>();
        for id in ids {
            if let Err(error) = self.stop_network_task(id).await {
                report("network_session_shutdown_unconfirmed", &error);
            }
        }
    }
}

fn report_join(result: Option<Result<(), tokio::task::JoinError>>) {
    if matches!(result, Some(Err(_))) {
        eprintln!("{{\"event\":\"reconciliation_task_failed\"}}");
    }
}

// Linux PSI reports the fraction of time all non-idle tasks were stalled.
// Missing signals (older kernels, other platforms) keep fixed caps in force.
async fn resource_pressure() -> bool {
    if cfg!(target_os = "linux") {
        for path in ["/proc/pressure/memory", "/proc/pressure/io"] {
            if let Ok(sample) = tokio::fs::read_to_string(path).await
                && stalled(&sample)
            {
                return true;
            }
        }
    }
    false
}

fn stalled(sample: &str) -> bool {
    sample
        .lines()
        .find_map(|line| line.strip_prefix("full avg10="))
        .and_then(|value| value.split_whitespace().next())
        .and_then(|value| value.parse::<f64>().ok())
        .is_some_and(|average| average >= 10.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wakeups_do_not_rewind_the_page_or_steal_cleanup_slots() {
        let mut commands = Lane::new(WorkClass::Command, Arc::new(Semaphore::new(4)));
        let cleanup = Lane::new(WorkClass::Cleanup, Arc::new(Semaphore::new(2)));
        let ids: Vec<_> = (1..=8).map(Uuid::from_u128).collect();
        commands.accept_page(ids.clone(), 8, Instant::now());
        let occupied = commands.slots.clone().try_acquire_many_owned(4).unwrap();
        for _ in 0..104 {
            commands.wake();
        }
        assert!(!commands.due(Instant::now(), false));
        assert_eq!(commands.after, ids.last().copied());
        assert_eq!(commands.ready.len(), 8);
        assert!(cleanup.due(Instant::now(), true));
        assert_eq!(cleanup.limit(true), 2);
        assert_eq!(commands.limit(true), 2);
        assert_eq!(commands.sample(true).active, 4);
        assert!(commands.sample(true).reduced);
        assert!(!cleanup.sample(true).reduced);
        drop(occupied);
        assert!(commands.due(Instant::now(), false));
        assert_eq!(commands.sample(false).active, 0);
        assert_eq!(commands.sample(false).limit, 4);
    }

    #[test]
    fn pressure_requires_a_measured_full_stall() {
        assert!(!stalled(
            "some avg10=58.25 avg60=32.61\nfull avg10=0.50 avg60=4.20"
        ));
        assert!(stalled(
            "some avg10=58.25 avg60=32.61\nfull avg10=10.50 avg60=4.20"
        ));
        assert!(!stalled("unavailable"));
    }
}
