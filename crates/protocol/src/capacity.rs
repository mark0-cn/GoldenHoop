//! Resource policy shared by admission, the workbench and the clients. A
//! missing ceiling means inherit. Zero deliberately disables new allocation.
//! Quantities are integers in the named unit; no floating point quota math.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

pub const MIB: u64 = 1 << 20;
/// Transfer and compressed-revision envelopes, independent of reserved disk.
pub const PROJECT_ARCHIVE_BYTES: usize = 256 * 1024 * 1024;
pub const PROJECT_FILES: usize = 4096;
pub const PROJECT_TREE_ENTRIES: usize = 4 * PROJECT_FILES;
pub const GIB: u64 = 1024 * MIB;
pub const BASE_TASKS: u64 = 256;
pub const VMM_OVERHEAD_MIB: u32 = 256;
pub const MANAGER_BASE_MIB: u64 = 768;
pub const MANAGER_SNAPSHOT_MIB: u64 = 128;
pub const DEFAULT_DESKTOP_MIB: u64 = 512;
pub const MAX_TTL: u64 = 86400;

fn allocatable(cpu: u64, mem: u64) -> (u64, u64) {
    (
        cpu.saturating_sub(cpu.div_ceil(6)),
        mem.saturating_sub(mem.div_ceil(5)),
    )
}
/// Plan the native envelope at installation using verified node resources.
/// Live tasks are also checked against the observed installation-wide policy.
/// The rootfs staging slot remains unused even when all guests checkpoint.
pub fn native_plan(
    cpu_millis: u64,
    memory_mib: u64,
    free_mib: u64,
    rootfs_mib: u64,
    commands_only: bool,
) -> Option<serde_json::Value> {
    if rootfs_mib == 0 {
        return None;
    }
    let (cpu, ram) = allocatable(cpu_millis, memory_mib);
    let each = if commands_only {
        1024
    } else {
        DEFAULT_DESKTOP_MIB
    };
    let guests = ram.checked_sub(MANAGER_BASE_MIB + MANAGER_SNAPSHOT_MIB)?;
    let vmm = u64::from(VMM_OVERHEAD_MIB);
    let minimum = rootfs_mib.checked_add(each)?.checked_add(128)?;
    let reserve = free_mib.div_ceil(5).max(rootfs_mib.saturating_mul(2));
    let storage = free_mib.checked_sub(reserve)?;
    let slots = (cpu / 1000)
        .min(guests / (each + vmm))
        .min(storage / minimum.checked_mul(2)?)
        .min(128);
    if slots == 0 {
        return None;
    }
    let native_cpu = slots * 1000;
    let budget = (storage / 2).min(1024 * 1024);
    let bytes = guests
        .checked_sub(vmm)?
        .min(16 * 1024)
        .min(budget.checked_sub(rootfs_mib + 128)?);
    let copies = (budget / minimum).min(128);
    if bytes < each || copies == 0 {
        return None;
    }
    Some(serde_json::json!({
        "capacity":{"cpu_millis":native_cpu,"memory_bytes":ram.checked_mul(MIB)?,"max_vms":slots},
        "max_resources":{"cpu_millis":native_cpu.min(8000),"memory_bytes":bytes*MIB,"pids":BASE_TASKS},
        "checkpoints":{"max_bytes":budget*MIB,"max_checkpoints":copies},
        "max_ttl_seconds":MAX_TTL
    }))
}

pub const MIN_CPU: u64 = 250;
pub const MIN_MEMORY: u64 = 256;
/// Bound work waiting inside one guest, independently of the durable history.
pub const EXECUTION_WINDOW: usize = 256;
pub const MAX_MEMORY_MIB: u64 = 262144;
pub const MAX_CPU_MILLIS: u32 = 64000;
pub const SAMPLE_TTL: i64 = 180;

/// All counters have explicit scope. Protocol frame limits and hardware
/// validation are independent, and cannot be raised with a policy change.
#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub enum Metric {
    Sandboxes,
    CpuMillis,
    MemoryMib,
    Pids,
    Workspaces,
    ArchiveMib,
    Versions,
    WorkingDisks,
    Snapshots,
    DiskMib,
    Copies,
    WorkspaceMib,
    TtlSeconds,
    Executions,
    Presets,
    Connections,
    Batch,
    WarmPools,
    WarmIdle,
    Viewers,
    Jobs,
    Artifacts,
    Checkpoints,
    Contexts,
    CodeRuns,
    Recipients,
    Transfers,
    Previews,
    NativeTemplates,
    NativeVersions,
    RevisionMib,
}
pub type Caps = BTreeMap<Metric, u64>;
#[derive(Clone, Serialize, Deserialize, Debug, Default, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub global: Caps,
    pub users: BTreeMap<Uuid, Caps>,
    pub templates: BTreeMap<String, Caps>,
}
#[derive(Clone, Serialize, Deserialize, Debug, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Document {
    pub revision: u64,
    pub policy: Policy,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NodeShape {
    pub uid: Uuid,
    pub name: String,
    pub cpu_millis: u64,
    pub memory_mib: u64,
    pub slots: u64,
    pub desktop_pool: bool,
    pub kvm_devices: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StoragePlan {
    pub postgres_mib: u64,
    pub object_mib: u64,
    pub shared_local_path: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Supply {
    #[serde(default)]
    pub storage: Option<StoragePlan>,
    #[serde(default)]
    pub database_mib: Option<u64>,
    #[serde(default)]
    pub hosts: Vec<NodeShape>,
    pub sampled_at: i64,
    pub nodes: u32,
    pub cpu_millis: u64,
    pub memory_mib: u64,
    pub pod_slots: u64,
    pub free_mib: u64,
    #[serde(default)]
    pub observed_free_cpu: u64,
    #[serde(default)]
    pub observed_free_memory_mib: u64,
    #[serde(default)]
    pub committed_cpu: u64,
    #[serde(default)]
    pub committed_memory_mib: u64,
    pub storage_known: bool,
    pub blocked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct Usage {
    pub sandboxes: u64,
    pub cpu_millis: u64,
    pub memory_mib: u64,
    pub pids: u64,
    pub workspaces: u64,
    pub archive_bytes: u64,
    pub executions: u64,
    pub viewers: u64,
    pub jobs: u64,
    pub artifacts: u64,
    pub checkpoints: u64,
    pub contexts: u64,
    pub code_runs: u64,
    pub previews: u64,
    pub transfers: u64,
}
impl Usage {
    pub fn add(&mut self, cpu: u64, bytes: u64, pids: u64) {
        self.sandboxes = self.sandboxes.saturating_add(1);
        self.cpu_millis = self.cpu_millis.saturating_add(cpu);
        self.memory_mib = self.memory_mib.saturating_add(bytes.div_ceil(MIB));
        self.pids = self.pids.saturating_add(pids);
    }
    pub fn value(&self, kind: Metric) -> u64 {
        use Metric::*;
        match kind {
            Sandboxes => self.sandboxes,
            CpuMillis => self.cpu_millis,
            MemoryMib => self.memory_mib,
            Pids => self.pids,
            Workspaces => self.workspaces,
            ArchiveMib => self.archive_bytes.div_ceil(MIB),
            Executions => self.executions,
            Viewers => self.viewers,
            Jobs => self.jobs,
            Artifacts => self.artifacts,
            Checkpoints => self.checkpoints,
            Contexts => self.contexts,
            CodeRuns => self.code_runs,
            Transfers => self.transfers,
            Previews => self.previews,
            _ => 0,
        }
    }
}

impl Supply {
    pub fn fresh(&self, now: i64) -> bool {
        (-10..=SAMPLE_TTL).contains(&now.saturating_sub(self.sampled_at))
    }
    /// Node samples are already filtered by identity, readiness and pressure.
    /// Leave a sixth of allocatable CPU and a fifth of RAM for platform services.
    /// A slot uses the smallest admitted shape, not the dashboard example size.
    pub fn automatic(&self, now: i64) -> Caps {
        use Metric::*;
        let ready = self.nodes > 0 && !self.blocked && self.fresh(now);
        let (ceiling_cpu, ceiling_memory) = allocatable(self.cpu_millis, self.memory_mib);
        let cpu = if ready {
            ceiling_cpu.min(self.observed_free_cpu.saturating_add(self.committed_cpu))
        } else {
            0
        };
        let mem = if ready {
            ceiling_memory.min(
                self.observed_free_memory_mib
                    .saturating_add(self.committed_memory_mib),
            )
        } else {
            0
        };
        let slots = (cpu / MIN_CPU)
            .min(mem / MIN_MEMORY)
            .min(self.pod_slots.saturating_sub(self.pod_slots.div_ceil(10)));
        let pid = slots.saturating_mul(BASE_TASKS);
        let mut caps = Caps::from([
            (CpuMillis, cpu),
            (MemoryMib, mem),
            (Sandboxes, slots),
            (Pids, pid),
        ]);
        if ready {
            caps.insert(Viewers, (cpu / 250).min(mem / 96));
            caps.insert(Copies, (cpu / 4000).max(1).min((mem / 1024).max(1)));
            caps.insert(Workspaces, slots.saturating_mul(16));
            caps.insert(Executions, slots.saturating_mul(16));
            caps.insert(Jobs, slots.saturating_mul(16));
            caps.insert(Contexts, slots.saturating_mul(4));
            caps.insert(CodeRuns, slots.saturating_mul(32));
            caps.insert(Recipients, mem / 8);
            caps.insert(Previews, slots.saturating_mul(4));
            caps.insert(Transfers, (cpu / 1000).min(mem / 128).max(1));
            caps.insert(NativeTemplates, slots.saturating_mul(32));
            caps.insert(NativeVersions, slots.saturating_mul(64));
            caps.insert(RevisionMib, (PROJECT_ARCHIVE_BYTES as u64) / MIB);
            caps.insert(Presets, slots.saturating_mul(16));
            caps.insert(Connections, slots.saturating_mul(8));
            caps.insert(WarmPools, slots);
            caps.insert(WarmIdle, slots.min(u64::from(crate::MAX_WORKBENCH_IDLE)));
            caps.insert(Batch, slots.min(u64::from(crate::MAX_WORKBENCH_BATCH)));
            caps.insert(WorkspaceMib, mem);
            // This is the global budget; per-account retention is a separate
            // ceiling. A working disk is always priced by its virtual capacity.
            if self.storage_known {
                caps.insert(Checkpoints, (self.free_mib / 4) / 2560);
            }
            if self.storage_known || self.storage.is_some() {
                let mut db = if self.storage_known {
                    self.free_mib / 20
                } else {
                    u64::MAX
                };
                let mut objects = db;
                if let Some(s) = &self.storage {
                    // A request on local-path documents intent but imposes
                    // no filesystem limit. Enforced volumes must leave half
                    // the capacity for WAL, metadata and transaction headroom.
                    if !s.shared_local_path || !self.storage_known {
                        db = db.min(s.postgres_mib / 2);
                        objects = objects.min(s.object_mib / 2);
                    }
                } else {
                    // QEMU free space alone does not describe a remote database.
                    db = db.min(8192);
                    objects = objects.min(8192);
                }
                caps.insert(Artifacts, objects / 16);
                caps.insert(ArchiveMib, db);
                caps.insert(
                    Versions,
                    db.div_ceil(slots.max(1)).div_ceil(256).clamp(1, 128),
                );
            }
        }
        caps
    }
}

/// The policy is combined by minimum at each scope, never by last writer.
pub fn tighten(target: &mut Caps, ceilings: &Caps) {
    for (&k, &v) in ceilings {
        target
            .entry(k)
            .and_modify(|n| *n = (*n).min(v))
            .or_insert(v);
    }
}
pub fn limit(caps: &Caps, which: Metric, fallback: u64) -> u64 {
    caps.get(&which).copied().unwrap_or(fallback)
}
pub fn remaining(caps: &Caps, used: &Usage) -> Caps {
    caps.iter()
        .map(|(k, v)| (*k, v.saturating_sub(used.value(*k))))
        .collect()
}
impl Policy {
    pub fn valid(&self) -> bool {
        !self.users.keys().any(Uuid::is_nil)
            && self.templates.keys().all(|s| {
                !s.is_empty()
                    && s.len() <= 96
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            })
            && std::iter::once(&self.global)
                .chain(self.users.values())
                .chain(self.templates.values())
                .all(|caps| {
                    caps.iter().all(|(k, n)| {
                        *n <= match k {
                            Metric::Versions => 128,
                            Metric::RevisionMib => (PROJECT_ARCHIVE_BYTES as u64) / MIB,
                            Metric::Batch => u64::from(crate::MAX_WORKBENCH_BATCH),
                            Metric::WarmIdle => u64::from(crate::MAX_WORKBENCH_IDLE),
                            Metric::TtlSeconds => 86400,
                            _ => u64::from(u32::MAX),
                        }
                    })
                })
    }
    pub fn effective(&self, mut caps: Caps, user: Uuid, template: &str) -> Caps {
        tighten(&mut caps, &self.global);
        if let Some(c) = self.users.get(&user) {
            tighten(&mut caps, c)
        }
        if let Some(c) = self.templates.get(template) {
            tighten(&mut caps, c)
        }
        caps
    }
    /// Remaining, unlike total ceilings, must be subtracted per scope first.
    pub fn left(
        &self,
        mut caps: Caps,
        user: Uuid,
        template: &str,
        all: &Usage,
        mine: &Usage,
        environment: &Usage,
    ) -> Caps {
        tighten(&mut caps, &self.global);
        let mut out = remaining(&caps, all);
        if let Some(c) = self.users.get(&user) {
            tighten(&mut out, &remaining(c, mine))
        }
        if let Some(c) = self.templates.get(template) {
            tighten(&mut out, &remaining(c, environment))
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_caps_cover_overhead_and_stop_when_disk_is_too_small() {
        let p = native_plan(12000, 24202, 1200000, 2048, false).unwrap();
        assert_eq!(p["capacity"]["max_vms"], 10);
        assert_eq!(p["capacity"]["cpu_millis"], 10000);
        assert_eq!(p["checkpoints"]["max_checkpoints"], 128);
        assert!(native_plan(12000, 24202, 4000, 2048, false).is_none());
        assert!(native_plan(8000, 1024, 800000, 2048, false).is_none());
        assert!(native_plan(u64::MAX, 1024, u64::MAX, u64::MAX, false).is_none());
        assert_eq!(
            native_plan(16000, 4000, 30000, 2048, false).unwrap()["capacity"]["max_vms"],
            3
        );
    }
    #[test]
    fn account_and_template_usage_are_charged_independently() {
        let user = Uuid::new_v4();
        let mut policy = Policy::default();
        policy
            .users
            .insert(user, Caps::from([(Metric::Sandboxes, 4)]));
        policy
            .templates
            .insert("python".into(), Caps::from([(Metric::Sandboxes, 8)]));
        let sample = Supply {
            sampled_at: 100,
            nodes: 1,
            cpu_millis: 12000,
            memory_mib: 24000,
            pod_slots: 110,
            free_mib: 500000,
            storage_known: true,
            blocked: false,
            observed_free_cpu: 12000,
            observed_free_memory_mib: 24000,
            ..Default::default()
        };
        let auto = sample.automatic(110);
        assert_eq!(auto[&Metric::CpuMillis], 10000);
        let used = |n| Usage {
            sandboxes: n,
            ..Default::default()
        };
        let left = policy.left(auto.clone(), user, "python", &used(12), &used(1), &used(6));
        assert_eq!(left[&Metric::Sandboxes], 2);
        assert_eq!(
            policy.left(auto, user, "python", &used(13), &used(4), &used(3))[&Metric::Sandboxes],
            0
        );
        assert_eq!(sample.automatic(500)[&Metric::Sandboxes], 0);
    }
}
