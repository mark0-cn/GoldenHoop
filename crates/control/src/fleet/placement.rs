//! Health, quota and locality guide new placements only. An existing
//! idempotency binding always outranks the latest health sample.
use super::*;
use goldenhoop_core::{allocation_envelope, validate_create};

#[derive(Deserialize)]
struct Timing {
    profile: String,
    operation: String,
    p95_ms: u64,
}

#[derive(Deserialize, Default)]
struct Host {
    available_memory_bytes: Option<u64>,
    available_disk_bytes: Option<u64>,
    startup_samples: Vec<Timing>,
}

pub(super) struct Sample {
    at: Instant,
    rtt_ms: u128,
    quota: InstallationQuotaStatus,
    accepted: BTreeSet<Uuid>,
    profiles: Vec<RuntimeProfile>,
    host: Host,
}

impl Worker {
    async fn probe(&self) -> Result<Sample, ApiError> {
        let at = Instant::now();
        let (quota, mut profiles, host) = tokio::try_join!(
            self.fetch::<InstallationQuotaStatus>("/v1/quota"),
            self.fetch::<Vec<RuntimeProfile>>("/v1/profiles"),
            self.fetch::<Host>("/v1/host-resources"),
        )?;
        if quota.installation_id != self.config.installation_id {
            return Err(unavailable());
        }
        for profile in &mut profiles {
            profile.capabilities.retain(|c| {
                matches!(
                    c,
                    Capability::Commands
                        | Capability::Files
                        | Capability::NetworkIsolation
                        | Capability::Pause
                        | Capability::Diagnostics
                )
            });
            profile.code_languages.clear();
        }
        Ok(Sample {
            at,
            rtt_ms: at.elapsed().as_millis(),
            quota,
            profiles,
            host,
            accepted: BTreeSet::new(),
        })
    }
}

pub(super) async fn refresh(fleet: &Fleet) {
    stream::iter(fleet.members.values())
        .for_each_concurrent(MAX_WORKERS, |worker| async move {
            let before = worker
                .sample
                .read()
                .await
                .as_ref()
                .map_or(0, |s| s.accepted.len());
            let mut next = timeout(Duration::from_secs(3), worker.probe())
                .await
                .ok()
                .and_then(Result::ok);
            let mut current = worker.sample.write().await;
            // A create may have committed between the quota read and this
            // update. Neither miss the charge nor subtract it twice. A later
            // uncontested sample restores credits released during the probe.
            if let (Some(old), Some(new)) = (current.as_ref(), next.as_mut())
                && old.accepted.len() > before
            {
                let previous = &old.quota.available;
                let free = &mut new.quota.available;
                free.sandboxes = free.sandboxes.min(previous.sandboxes);
                free.cpu_millis = free.cpu_millis.min(previous.cpu_millis);
                free.memory_bytes = free.memory_bytes.min(previous.memory_bytes);
                free.pids = free.pids.min(previous.pids);
            }
            *current = next;
        })
        .await;
}

impl Sample {
    fn fresh(&self) -> bool {
        self.at.elapsed() < Duration::from_secs(15)
    }

    // Deduct recent acknowledgements until the next authoritative quota
    // sample, including each concurrent replay at most once. Every worker
    // still charges the actual allocation in its own admission transaction.
    pub(super) fn account_for_create(&mut self, id: Uuid, spec: &CreateSandbox) {
        if !self.accepted.insert(id) {
            return;
        }
        let free = &mut self.quota.available;
        free.sandboxes = free.sandboxes.saturating_sub(1);
        for resources in std::iter::once(&spec.resources).chain(spec.child_budget.iter()) {
            free.cpu_millis = free.cpu_millis.saturating_sub(resources.cpu_millis.into());
            free.memory_bytes = free.memory_bytes.saturating_sub(resources.memory_bytes);
            free.pids = free.pids.saturating_sub(resources.pids.into());
        }
    }

    fn score(
        &self,
        worker: &Worker,
        request: &CreateSandbox,
        envelope: &ResourceLimits,
    ) -> Option<i64> {
        let free = self.quota.available;
        let limits = self.quota.limits;
        if free.sandboxes == 0
            || free.cpu_millis < u64::from(envelope.cpu_millis)
            || free.memory_bytes < envelope.memory_bytes
            || free.pids < u64::from(envelope.pids)
            || self.host.available_disk_bytes.unwrap_or(0) < worker.config.reserve_disk_bytes
        {
            return None;
        }
        let low_memory = self
            .host
            .available_memory_bytes
            .is_some_and(|m| m < envelope.memory_bytes);
        let startup = self
            .host
            .startup_samples
            .iter()
            .find(|t| t.profile == request.profile && t.operation == "create")
            .map_or(500, |t| t.p95_ms.min(5000));
        let headroom = [
            (free.cpu_millis, u64::from(limits.cpu_cores) * 1000),
            (free.memory_bytes, u64::from(limits.memory_gib) << 30),
            (free.pids, u64::from(limits.max_pids)),
            (free.sandboxes, u64::from(limits.max_sandboxes)),
        ]
        .into_iter()
        .map(|(left, total)| (u128::from(left) * 1000 / u128::from(total.max(1))).min(1000) as i64)
        .min()?;
        let cached = worker.config.cached_images.contains(&request.image);
        let pending = (RPC_SLOTS - worker.in_flight.available_permits()) as i64;
        Some(
            headroom + 150 * i64::from(cached)
                - 500 * i64::from(low_memory)
                - 100 * pending
                - (startup / 10) as i64
                - self.rtt_ms.min(500) as i64,
        )
    }
}

impl Fleet {
    pub(super) async fn choose(&self, spec: &CreateSandbox, key: &str) -> Result<Uuid, ApiError> {
        let envelope = allocation_envelope(&spec.resources, spec.child_budget.as_ref())?;
        let mut winner = None;
        let mut identity = None;
        let mut refusal = unavailable();
        let mut capacity_limited = false;
        for (&id, worker) in &self.members {
            if worker.config.drain {
                continue;
            }
            let guard = worker.sample.read().await;
            let Some(sample) = guard.as_ref().filter(|s| s.fresh()) else {
                continue;
            };
            let Some(profile) = sample.profiles.iter().find(|p| p.id == spec.profile) else {
                continue;
            };
            let actual = (profile.isolation, profile.placement);
            if identity
                .replace(actual)
                .is_some_and(|previous| previous != actual)
            {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "profile identity disagrees across workers",
                ));
            }
            if worker.in_flight.available_permits() == 0 {
                continue;
            }
            if let Err(error) = validate_create(profile, spec) {
                refusal = error;
                continue;
            }
            let Some(score) = sample.score(worker, spec, &envelope) else {
                capacity_limited = true;
                continue;
            };
            // Rendezvous tie-breaks spread concurrent requests consistently
            // across equally suitable workers, even on different gateways.
            winner = winner.max(Some((score, fingerprint(&(key, id))?, id)));
        }
        if let Some((_, _, id)) = winner {
            return Ok(id);
        }
        if capacity_limited {
            refusal = ApiError::new(
                ErrorCode::QuotaExceeded,
                "no healthy worker has enough unreserved capacity",
            );
            refusal.retryable = true;
        }
        Err(refusal)
    }

    async fn profiles(&self) -> Result<Vec<RuntimeProfile>, ApiError> {
        let mut results: BTreeMap<String, RuntimeProfile> = BTreeMap::new();
        for worker in self.members.values().filter(|m| !m.config.drain) {
            let guard = worker.sample.read().await;
            let Some(sample) = guard.as_ref().filter(|s| s.fresh()) else {
                continue;
            };
            for profile in &sample.profiles {
                if let Some(existing) = results.get(&profile.id) {
                    if existing.isolation != profile.isolation
                        || existing.placement != profile.placement
                    {
                        return Err(ApiError::new(
                            ErrorCode::Conflict,
                            "profile identity disagrees across workers",
                        ));
                    }
                    if existing.availability == Availability::Available {
                        continue;
                    }
                }
                results.insert(profile.id.clone(), profile.clone());
            }
        }
        Ok(results.into_values().collect())
    }
}

pub(super) async fn profiles(
    State(fleet): State<Shared>,
) -> Result<Json<Vec<RuntimeProfile>>, HttpError> {
    Ok(Json(fleet.profiles().await?))
}

async fn available(fleet: &Fleet) -> bool {
    if !matches!(
        timeout(Duration::from_secs(2), fleet.store.fleet_sandboxes(None, 1)).await,
        Ok(Ok(_))
    ) {
        return false;
    }
    fleet
        .profiles()
        .await
        .is_ok_and(|p| p.iter().any(|r| r.availability == Availability::Available))
}

pub(super) async fn metrics(State(fleet): State<Shared>) -> impl IntoResponse {
    use std::fmt::Write;
    let mut body = String::new();
    fleet.admission.metrics(&mut body);
    for (id, worker) in &fleet.members {
        let guard = worker.sample.read().await;
        let sample = guard.as_ref().filter(|v| v.fresh());
        let ready = sample.is_some_and(|v| {
            v.profiles
                .iter()
                .any(|p| p.availability == Availability::Available)
        });
        for (name, value) in [
            ("ready", u64::from(ready)),
            ("draining", u64::from(worker.config.drain)),
            (
                "inflight",
                (RPC_SLOTS - worker.in_flight.available_permits()) as u64,
            ),
            (
                "event_streams",
                (EVENT_SLOTS - worker.events.available_permits()) as u64,
            ),
            (
                "file_transfers",
                (FILE_SLOTS - worker.transfers.available_permits()) as u64,
            ),
            (
                "free_sandboxes",
                sample.map_or(0, |v| v.quota.available.sandboxes),
            ),
        ] {
            writeln!(
                body,
                "goldenhoop_fleet_{name}{{installation=\"{id}\"}} {value}"
            )
            .expect("string write");
        }
    }
    ([("content-type", "text/plain; version=0.0.4")], body)
}

pub(super) async fn ready(State(fleet): State<Shared>) -> StatusCode {
    if available(&fleet).await {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    }
}

pub(super) async fn health(State(fleet): State<Shared>) -> Json<serde_json::Value> {
    Json(
        serde_json::json!({"version":env!("CARGO_PKG_VERSION"),"installation_id":fleet.store.installation_id(),"worker_ready":available(&fleet).await}),
    )
}
