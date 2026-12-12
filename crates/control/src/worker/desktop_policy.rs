//! Opt-in workspace policies. A restarted worker observes a fresh idle interval.
//! The ordinary snapshot admission path still owns fencing, replay and cleanup.

use super::*;

#[derive(Default)]
struct Observation {
    last_input: Option<Uuid>,
    quiet_since: Option<Instant>,
}

impl Observation {
    fn quiet_for(&mut self, input: Uuid, now: Instant, window: Duration) -> bool {
        if self.last_input != Some(input) {
            self.last_input = Some(input);
            self.quiet_since = Some(now);
        }
        self.quiet_since
            .is_some_and(|start| now.duration_since(start) >= window)
    }
}

impl Worker {
    /// Reconcile enrolled workspaces that explicitly opted into an idle or
    /// retention policy. A connected viewer or a running foreground task keeps
    /// the workspace awake. Collection uses the original generation and nonce.
    pub async fn sweep_desktops(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        if !self.drivers.contains_key("local-firecracker") {
            return;
        }
        let mut activity = HashMap::new();
        let mut seen = std::collections::HashSet::new();
        let mut after = None;
        let mut ticks = tokio::time::interval(Duration::from_secs(10));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        while !*shutdown.borrow() {
            tokio::select! {
                _ = shutdown.changed() => break,
                _ = ticks.tick() => {}
            }
            if self.store.check_worker_ownership().await.is_err() {
                return;
            }
            let page = match self.store.desktop_page(after, 50).await {
                Ok(page) => page,
                Err(error) => {
                    report("workspace_policy_scan_failed", &error);
                    continue;
                }
            };
            for state in page.items {
                if *shutdown.borrow() {
                    return;
                }
                if !matches!(state.phase, DesktopPhase::Active | DesktopPhase::Hibernated) {
                    continue;
                }
                seen.insert(state.sandbox_id);
                if let Err(error) = self.apply_desktop_policy(state, &mut activity).await {
                    activity.remove(&state.sandbox_id);
                    report("workspace_policy_failed", &error);
                }
            }
            after = page.next_cursor;
            if after.is_none() {
                activity.retain(|id, _| seen.contains(id));
                seen.clear();
            }
        }
    }

    async fn apply_desktop_policy(
        &self,
        state: DesktopLifecycleState,
        activity: &mut HashMap<Uuid, Observation>,
    ) -> Result<(), ApiError> {
        let id = state.sandbox_id;
        let policy = self.store.sandbox(id).await?.request.metadata;
        if policy.get("desktop.policy").map(String::as_str) != Some("v1") {
            return Ok(());
        }
        let seconds = |name: &str| policy.get(name).and_then(|v| v.parse::<u32>().ok());
        if state.phase == DesktopPhase::Hibernated {
            if let Some(keep) = seconds("desktop.retention_seconds").filter(|v| *v >= 3600) {
                self.store.check_worker_ownership().await?;
                self.store.expire_desktop_checkpoint(state, keep).await?;
            }
            return Ok(());
        }
        let Some(idle) = seconds("desktop.idle_seconds").filter(|v| (30..=86400).contains(v))
        else {
            return Ok(());
        };
        let window = Duration::from_secs(idle.into());
        let Some(last) = self.store.desktop_activity(id).await? else {
            return Ok(());
        };
        let active = self.store.execution_work(id).await?;
        let display_only = active.len() == 1
            && active[0].execution.state == ExecutionState::Running
            && active[0]
                .spec
                .argv
                .first()
                .is_some_and(|s| s == "/usr/local/bin/goldenhoop-desktop")
            && active[0].spec.argv.get(1).is_some_and(|s| s == "serve");
        if !display_only {
            activity.remove(&id);
            return Ok(());
        }
        if !activity
            .entry(id)
            .or_default()
            .quiet_for(last, Instant::now(), window)
            || !self.desktop_streams.idle(id, window)
        {
            return Ok(());
        }
        self.store.check_worker_ownership().await?;
        if let Some(plan) = self
            .store
            .desktop_hibernate_plan(state.workspace_id, state.generation, &KeyResources::All)
            .await?
        {
            self.admit_snapshot_after_activity(
                plan.source_id,
                &CreateSnapshot {
                    kind: SnapshotKind::MemoryAndDisk,
                },
                &plan.idempotency_key,
                Some((last, window)),
            )
            .await?;
        }
        activity.remove(&id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_completed_input_resets_the_observed_idle_interval() {
        let mut seen = Observation::default();
        let now = Instant::now();
        let idle = Duration::from_secs(60);
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        assert!(!seen.quiet_for(first, now, idle));
        assert!(!seen.quiet_for(second, now + idle, idle));
        assert!(seen.quiet_for(second, now + idle + idle, idle));
    }
}
