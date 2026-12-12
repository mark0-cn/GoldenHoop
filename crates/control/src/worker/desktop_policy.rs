//! Opt-in workspace policies. A restarted worker observes a fresh idle interval.
//! The ordinary snapshot admission path still owns fencing, replay and cleanup.

use super::*;
use goldenhoop_store::DesktopPolicy;

struct Observation {
    last_input: Uuid,
    due: Instant,
}

impl Observation {
    fn observe(&mut self, input: Uuid, now: Instant, window: Duration) -> Instant {
        if self.last_input != input {
            self.last_input = input;
            self.due = now + window;
        }
        self.due
    }
}

impl Worker {
    /// Discover active policies without paging through historical workspaces.
    /// Wait for the earliest deadline or refresh the live set after ten seconds.
    pub async fn sweep_desktops(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        if !self.drivers.contains_key("local-firecracker") {
            return;
        }
        let mut activity = HashMap::<Uuid, Observation>::new();
        let mut delay = Duration::ZERO;
        while !*shutdown.borrow() {
            tokio::select! {
                _ = shutdown.changed() => break,
                _ = tokio::time::sleep(delay) => {}
            }
            delay = Duration::from_secs(10);
            if self.store.check_worker_ownership().await.is_err() {
                return;
            }
            let policies = match self.store.desktop_policy_candidates().await {
                Ok(policies) => policies,
                Err(error) => {
                    activity.clear();
                    report("workspace_policy_scan_failed", &error);
                    continue;
                }
            };
            let now = Instant::now();
            let mut next = now + delay;
            let mut observed = HashMap::new();
            let mut due = Vec::new();
            for policy in policies {
                match policy {
                    DesktopPolicy::Expire { .. } => due.push((now, policy)),
                    DesktopPolicy::Idle {
                        desktop,
                        last_input,
                        seconds,
                    } => {
                        let id = desktop.sandbox_id;
                        let window = Duration::from_secs(seconds.into());
                        let mut entry = activity.remove(&id).unwrap_or(Observation {
                            last_input,
                            due: now + window,
                        });
                        let deadline = entry.observe(last_input, now, window);
                        observed.insert(id, entry);
                        if deadline > now {
                            next = next.min(deadline);
                        } else if self.desktop_streams.idle(id, window) {
                            due.push((deadline, policy));
                        }
                    }
                }
            }
            // Foreground work, a missing display, or a generation change restarts idle tracking.
            activity = observed;
            due.sort_by_key(|(deadline, _)| *deadline);
            for (_, policy) in due {
                if *shutdown.borrow() || self.store.check_worker_ownership().await.is_err() {
                    return;
                }
                if let Err(error) = self.apply_desktop_policy(policy).await {
                    report("workspace_policy_failed", &error);
                }
            }
            delay = next.saturating_duration_since(Instant::now());
        }
    }

    async fn apply_desktop_policy(&self, policy: DesktopPolicy) -> Result<(), ApiError> {
        let (state, last, window) = match policy {
            DesktopPolicy::Expire { desktop, seconds } => {
                return self.store.expire_desktop_checkpoint(desktop, seconds).await;
            }
            DesktopPolicy::Idle {
                desktop,
                last_input,
                seconds,
            } => (desktop, last_input, Duration::from_secs(seconds.into())),
        };
        if let Some(plan) = self
            .store
            .desktop_hibernate_plan(state.workspace_id, state.generation, &KeyResources::All)
            .await?
        {
            if plan.source_id != state.sandbox_id {
                return Ok(());
            }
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
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_completed_input_resets_the_observed_idle_interval() {
        let now = Instant::now();
        let idle = Duration::from_secs(60);
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let mut seen = Observation {
            last_input: first,
            due: now + idle,
        };
        assert_eq!(seen.observe(first, now, idle), now + idle);
        assert_eq!(seen.observe(second, now + idle, idle), now + idle + idle);
        assert_eq!(
            seen.observe(second, now + idle + idle, idle),
            now + idle + idle
        );
    }
}
