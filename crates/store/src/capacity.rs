//! Capacity decisions share the installation writer lock with allocation and
//! cleanup. Role assignment travels on an in-process request extension; user
//! metadata, environment variables and project labels do not identify owners.
use super::*;
use goldenhoop_protocol::capacity::{Caps, Document, Metric, Policy, Supply, Usage};
use std::collections::BTreeMap;

mod inventory;
mod retained;
pub(crate) use retained::check_retained;
mod viewers;
pub(super) use inventory::{check_batch, check_connection, check_preset, pool_ceiling};
pub use viewers::Transient;

const DOC: &str = "capacity-policy.v1";
const OBSERVED: &str = "capacity-observation.v1";
const IMAGES: &str = "capacity-templates.v1";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Scope {
    pub owner: Uuid,
    pub project: Uuid,
    pub template: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Budget {
    pub document: Document,
    pub observation: Option<Supply>,
    pub automatic: Caps,
}
impl Budget {
    pub fn effective(&self, owner: Uuid, template: &str) -> Caps {
        self.document
            .policy
            .effective(self.automatic.clone(), owner, template)
    }
    fn inactive(&self) -> bool {
        self.observation.is_none() && self.document.revision == 0
    }
    pub fn require_fresh(&self) -> Result<(), ApiError> {
        if self
            .observation
            .as_ref()
            .is_some_and(|s| !s.fresh(Utc::now().timestamp()) || s.nodes == 0 || s.blocked)
        {
            return Err(ApiError::new(
                ErrorCode::BackendUnavailable,
                "Node capacity unavailable. Existing resources are preserved",
            ));
        }
        Ok(())
    }
}
pub(crate) async fn read<T: DeserializeOwned>(
    c: &mut sqlx::AnyConnection,
    key: &str,
) -> Result<Option<T>, ApiError> {
    let v: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
        .bind(key)
        .fetch_optional(c)
        .await
        .map_err(db)?;
    v.as_deref().map(decode).transpose()
}
async fn write(tx: &mut MetadataTx<'_>, key: &str, value: &impl Serialize) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2) ON CONFLICT(key) DO UPDATE SET value=excluded.value")
        .bind(key).bind(encode(value)?).execute(&mut **tx).await.map_err(db)?;
    Ok(())
}
pub async fn budget(c: &mut sqlx::AnyConnection) -> Result<Budget, ApiError> {
    let document = read::<Document>(c, DOC).await?.unwrap_or_default();
    if !document.policy.valid() {
        return Err(internal());
    }
    let observation = read::<Supply>(c, OBSERVED).await?;
    let automatic = observation
        .as_ref()
        .map(|s| s.automatic(Utc::now().timestamp()))
        .unwrap_or_default();
    Ok(Budget {
        document,
        observation,
        automatic,
    })
}
fn conflict(message: &str) -> ApiError {
    ApiError::new(ErrorCode::Conflict, message)
}
pub fn exceeded(scope: &str, metric: Metric, used: u64, amount: u64, allowed: u64) -> ApiError {
    ApiError::new(
        ErrorCode::QuotaExceeded,
        format!(
            "capacity {scope} {} {used} {amount} {allowed}",
            serde_json::to_value(metric)
                .ok()
                .as_ref()
                .and_then(serde_json::Value::as_str)
                .unwrap_or("resource")
        ),
    )
}
pub fn check(
    scope: &str,
    caps: &Caps,
    metric: Metric,
    used: u64,
    amount: u64,
) -> Result<(), ApiError> {
    if let Some(&allowed) = caps.get(&metric)
        && amount > 0
        && used.checked_add(amount).is_none_or(|v| v > allowed)
    {
        return Err(exceeded(scope, metric, used, amount, allowed));
    }
    Ok(())
}

#[derive(Default)]
pub struct Totals {
    pub installation: Usage,
    pub owners: BTreeMap<Uuid, Usage>,
    pub templates: BTreeMap<String, Usage>,
}
impl Totals {
    /// Keep all three dimensions distinct. A template limit is shared by
    /// users and a user limit is shared by all of that user's templates.
    pub fn left(&self, plan: &Budget, owner: Uuid, template: &str) -> Caps {
        plan.document.policy.left(
            plan.automatic.clone(),
            owner,
            template,
            &self.installation,
            self.owners.get(&owner).unwrap_or(&Usage::default()),
            self.templates.get(template).unwrap_or(&Usage::default()),
        )
    }
    pub fn check(
        &self,
        plan: &Budget,
        owner: Uuid,
        template: &str,
        metric: Metric,
        amount: u64,
    ) -> Result<(), ApiError> {
        let policy = &plan.document.policy;
        check(
            "node",
            &plan.automatic,
            metric,
            self.installation.value(metric),
            amount,
        )?;
        check(
            "global",
            &policy.global,
            metric,
            self.installation.value(metric),
            amount,
        )?;
        if let Some(c) = policy.users.get(&owner) {
            check(
                "user",
                c,
                metric,
                self.owners.get(&owner).map_or(0, |s| s.value(metric)),
                amount,
            )?;
        }
        if let Some(c) = policy.templates.get(template) {
            check(
                "template",
                c,
                metric,
                self.templates.get(template).map_or(0, |s| s.value(metric)),
                amount,
            )?;
        }
        Ok(())
    }
    pub fn include_project_usage(&mut self, projects: Self) {
        fn merge(u: &mut Usage, s: Usage) {
            u.workspaces = s.workspaces;
            u.archive_bytes = s.archive_bytes;
        }
        merge(&mut self.installation, projects.installation);
        for (id, v) in projects.owners {
            merge(self.owners.entry(id).or_default(), v)
        }
        for (n, v) in projects.templates {
            merge(self.templates.entry(n).or_default(), v)
        }
    }
    pub fn account_project(&mut self, id: Uuid, env: &str, bytes: u64) {
        for u in [
            &mut self.installation,
            self.owners.entry(id).or_default(),
            self.templates.entry(env.to_string()).or_default(),
        ] {
            u.workspaces += 1;
            u.archive_bytes = u.archive_bytes.saturating_add(bytes);
        }
    }
}
pub async fn projects(c: &mut sqlx::AnyConnection) -> Result<Totals, ApiError> {
    let mut total = Totals::default();
    let rows:Vec<(String,String,i64,i64)>=sqlx::query_as(
        "SELECT w.owner,CASE WHEN w.record::jsonb->'settings'->>'memory'='true' AND w.record::jsonb->'settings'->>'environment'='base' THEN 'desktop' ELSE json_extract(w.record,'$.settings.environment') END,COUNT(DISTINCT w.id),CAST(COALESCE(SUM(length(r.archive)),0) AS BIGINT)
         FROM workspaces w LEFT JOIN revisions r ON r.id=w.id GROUP BY 1,2")
        .fetch_all(c).await.map_err(db)?;
    for (owner, template, n, size) in rows {
        let uid = Uuid::parse_str(&owner).map_err(|_| internal())?;
        for u in [
            &mut total.installation,
            total.owners.entry(uid).or_default(),
            total.templates.entry(template).or_default(),
        ] {
            u.workspaces += u64::try_from(n).map_err(|_| internal())?;
            u.archive_bytes = u
                .archive_bytes
                .saturating_add(u64::try_from(size).map_err(|_| internal())?);
        }
    }
    Ok(total)
}
/// Enforce byte budgets without rounding a sub-MiB archive up twice. Callers
/// pass the actual bytes to be discarded by this same transaction.
pub async fn check_project(
    c: &mut sqlx::AnyConnection,
    owner: Uuid,
    template: &str,
    create: bool,
    bytes: u64,
    evict: u64,
) -> Result<(), ApiError> {
    use goldenhoop_protocol::capacity::MIB;
    let mut plan = budget(c).await?;
    if plan.inactive() {
        if create {
            let count: i64 = sqlx::query_scalar("SELECT count(*) FROM workspaces WHERE owner=$1")
                .bind(owner.to_string())
                .fetch_one(&mut *c)
                .await
                .map_err(db)?;
            if count >= 64 {
                return Err(exceeded("user", Metric::Workspaces, count as u64, 1, 64));
            }
        }
        if bytes > 0 {
            let used: i64 =
                sqlx::query_scalar("SELECT COALESCE(sum(length(archive)),0) FROM revisions")
                    .fetch_one(c)
                    .await
                    .map_err(db)?;
            if (used as u64).saturating_sub(evict).saturating_add(bytes)
                > crate::WORKSPACE_ARCHIVE_BUDGET as u64
            {
                return Err(ApiError::new(
                    ErrorCode::QuotaExceeded,
                    "project archive limit reached",
                ));
            }
        }
        return Ok(());
    }
    if create {
        plan.require_fresh()?;
    }
    let stats = projects(c).await?;
    if create {
        stats.check(&plan, owner, template, Metric::Workspaces, 1)?
    }
    if bytes > 0 {
        check(
            "effective",
            &plan.effective(owner, template),
            Metric::RevisionMib,
            0,
            bytes.div_ceil(MIB),
        )?;
        plan.automatic
            .entry(Metric::ArchiveMib)
            .or_insert(crate::WORKSPACE_ARCHIVE_BUDGET as u64 / MIB);
        for (key, scope, used) in [
            (
                "node",
                Some(&plan.automatic),
                stats.installation.archive_bytes,
            ),
            (
                "global",
                Some(&plan.document.policy.global),
                stats.installation.archive_bytes,
            ),
            (
                "user",
                plan.document.policy.users.get(&owner),
                stats.owners.get(&owner).map_or(0, |v| v.archive_bytes),
            ),
            (
                "template",
                plan.document.policy.templates.get(template),
                stats.templates.get(template).map_or(0, |v| v.archive_bytes),
            ),
        ] {
            if let Some(&mib) = scope.and_then(|s| s.get(&Metric::ArchiveMib)) {
                let retained = used.saturating_sub(evict);
                if retained
                    .checked_add(bytes)
                    .is_none_or(|n| n > mib.saturating_mul(MIB))
                {
                    return Err(exceeded(
                        key,
                        Metric::ArchiveMib,
                        retained.div_ceil(MIB),
                        bytes.div_ceil(MIB),
                        mib,
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Share a quota name only for the dedicated Firecracker base desktop.
/// A hibernating Windows guest keeps its image-specific allocation scope.
pub fn template_scope(environment: &str, memory: bool) -> &str {
    if memory && environment == "base" {
        "desktop"
    } else {
        environment
    }
}
pub fn template_name(record: &str) -> Result<String, ApiError> {
    let r: serde_json::Value = decode(record)?;
    let s = &r["settings"];
    Ok(template_scope(
        s["environment"].as_str().ok_or_else(internal)?,
        s["memory"] == true,
    )
    .into())
}
#[test]
fn retained_windows_uses_the_same_scope_for_reservation_and_admission() {
    let id = goldenhoop_protocol::qemu::environment(Uuid::new_v4());
    for (env, memory, want) in [
        ("base", true, "desktop"),
        ("base", false, "base"),
        (id.as_str(), true, id.as_str()),
        (id.as_str(), false, id.as_str()),
    ] {
        let raw = serde_json::json!({"settings":{"memory":memory,"environment":env}}).to_string();
        assert_eq!(template_name(&raw).unwrap(), want);
    }
}
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct CatalogItem {
    pub profile: String,
    pub image: String,
    pub name: String,
}
pub async fn live(c: &mut sqlx::AnyConnection) -> Result<Totals, ApiError> {
    let mut t = Totals::default();
    let rows:Vec<(i64,i64,i64,String)>=sqlx::query_as("SELECT s.cpu_millis,s.memory_bytes,s.pids,COALESCE(m.value,'') FROM sandboxes s LEFT JOIN meta m ON m.key='capacity-run.' || s.id WHERE s.cleanup<>'complete'").fetch_all(&mut *c).await.map_err(db)?;
    for (cpu, memory, pids, tag) in rows {
        let add = |r: &mut Usage| r.add(cpu as u64, memory as u64, pids as u64);
        add(&mut t.installation);
        if !tag.is_empty() {
            let v: Scope = decode(&tag)?;
            add(t.owners.entry(v.owner).or_default());
            add(t.templates.entry(v.template).or_default());
        }
    }
    inflight(c, &mut t).await?;
    viewers::count(c, &mut t).await?;
    // Detailed resource gauges are collected separately for reporting.
    Ok(t)
}
pub(super) async fn attach(
    tx: &mut MetadataTx<'_>,
    id: Uuid,
    scope: &Scope,
) -> Result<(), ApiError> {
    write(tx, &format!("capacity-run.{id}"), scope).await
}
pub(super) async fn charged(tx: &mut MetadataTx<'_>, id: Uuid) -> Result<Option<Scope>, ApiError> {
    read(tx, &format!("capacity-run.{id}")).await
}
pub(super) async fn charge(
    tx: &mut MetadataTx<'_>,
    id: Uuid,
    scope: Option<&Scope>,
    spec: &CreateSandbox,
    cost: &ResourceLimits,
    already_live: bool,
) -> Result<(), ApiError> {
    let plan = budget(tx).await?;
    if plan.inactive() && scope.is_none() {
        return Ok(());
    }
    let mut scope = scope.cloned();
    if let Some(s) = &scope
        && !s.project.is_nil()
    {
        let row: Option<String> =
            sqlx::query_scalar("SELECT record FROM workspaces WHERE id=$1 AND owner=$2")
                .bind(s.project.to_string())
                .bind(s.owner.to_string())
                .fetch_optional(&mut **tx)
                .await
                .map_err(db)?;
        let raw = row.ok_or_else(|| conflict("Workspace no longer exists"))?;
        crate::team::admission(tx, &raw, s.owner, id).await?;
        if template_name(&raw)? != s.template {
            return Err(conflict("Workspace template changed"));
        }
    } else {
        let name = inventory::infer(tx, spec).await?;
        if let Some(template) = name {
            scope = Some(Scope {
                owner: Uuid::nil(),
                project: Uuid::nil(),
                template,
            });
        }
    }
    plan.require_fresh()?;
    if let Some(s) = plan.observation.as_ref().filter(|s| !s.hosts.is_empty())
        && !s.hosts.iter().any(|node| {
            node.cpu_millis >= u64::from(cost.cpu_millis)
                && node.memory_mib >= cost.memory_bytes.div_ceil(1 << 20)
                && (spec.profile != "local-firecracker" || node.desktop_pool)
                && (!qemu::profile(&spec.profile) || node.kvm_devices > 0)
        })
    {
        return Err(ApiError::new(
            ErrorCode::QuotaExceeded,
            "No eligible node can fit this workload",
        ));
    }
    let owner = scope.as_ref().map_or(Uuid::nil(), |s| s.owner);
    let name = scope.as_ref().map_or("", |s| s.template.as_str());
    let mut stats = live(tx).await?;
    if already_live && let Some(old) = read::<Scope>(tx, &format!("capacity-run.{id}")).await? {
        if !old.project.is_nil() && Some(&old) != scope.as_ref() {
            return Err(conflict("Warm instance already assigned"));
        }
        if let Some(old_stats) = stats.templates.get_mut(&old.template) {
            old_stats.sandboxes = old_stats.sandboxes.saturating_sub(1);
            old_stats.cpu_millis = old_stats.cpu_millis.saturating_sub(cost.cpu_millis.into());
            old_stats.memory_mib = old_stats
                .memory_mib
                .saturating_sub(cost.memory_bytes.div_ceil(1 << 20));
            old_stats.pids = old_stats.pids.saturating_sub(cost.pids.into());
        }
    }
    for (k, n) in [
        (Metric::Sandboxes, 1),
        (Metric::CpuMillis, cost.cpu_millis.into()),
        (Metric::MemoryMib, cost.memory_bytes.div_ceil(1 << 20)),
        (Metric::Pids, cost.pids.into()),
    ] {
        if already_live {
            if let Some(cap) = plan.document.policy.users.get(&owner) {
                check(
                    "user",
                    cap,
                    k,
                    stats.owners.get(&owner).map_or(0, |s| s.value(k)),
                    n,
                )?
            }
            if let Some(cap) = plan.document.policy.templates.get(name) {
                check(
                    "template",
                    cap,
                    k,
                    stats.templates.get(name).map_or(0, |s| s.value(k)),
                    n,
                )?
            }
        } else {
            stats.check(&plan, owner, name, k, n)?;
        }
    }
    let effective = plan.effective(owner, name);
    check(
        "effective",
        &effective,
        Metric::TtlSeconds,
        0,
        spec.ttl_seconds,
    )?;
    if spec.profile == "kubernetes-gvisor" && name != "base" && !name.is_empty() {
        let default = (spec.resources.memory_bytes / (2 * goldenhoop_protocol::capacity::MIB))
            .clamp(64, 4096);
        check("effective", &effective, Metric::WorkspaceMib, 0, default)?;
    }
    if let Some(scope) = scope {
        write(tx, &format!("capacity-run.{id}"), &scope).await?
    }
    Ok(())
}
impl Store {
    pub async fn budget(&self) -> Result<Budget, ApiError> {
        budget(&mut *self.pool.acquire().await.map_err(db)?).await
    }
    /// Serialize the original workspace route with clone and launch.
    pub async fn insert_workspace(
        &self,
        id: Uuid,
        owner: Uuid,
        name: &str,
        record: &str,
    ) -> Result<bool, ApiError> {
        self.development_catalog()?;
        let mut tx = self.begin_write().await?;
        let old: Option<String> =
            sqlx::query_scalar("SELECT id FROM workspaces WHERE owner=$1 AND name=$2")
                .bind(owner.to_string())
                .bind(name)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db)?;
        if old.is_some() {
            return Ok(false);
        }
        check_project(&mut tx, owner, &template_name(record)?, true, 0, 0).await?;
        let made=sqlx::query("INSERT INTO workspaces(id,owner,name,record) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
            .bind(id.to_string()).bind(owner.to_string()).bind(name).bind(record)
            .execute(&mut *tx).await.map_err(db)?.rows_affected();
        tx.commit().await.map_err(db)?;
        Ok(made == 1)
    }
    /// The device reports its measured ceiling independently of the policy.
    /// Always allow queries after a policy reduction. Never shrink a live mount.
    pub async fn workspace_limit(
        &self,
        id: Uuid,
        request: Option<u32>,
    ) -> Result<Option<u32>, ApiError> {
        let mut c = self.pool.acquire().await.map_err(db)?;
        let plan = budget(&mut c).await?;
        let tag = read::<Scope>(&mut c, &format!("capacity-run.{id}")).await?;
        let caps = plan.effective(
            tag.as_ref().map_or(Uuid::nil(), |s| s.owner),
            tag.as_ref().map_or("", |s| s.template.as_str()),
        );
        if let Some(n) = request {
            plan.require_fresh()?;
            check("effective", &caps, Metric::WorkspaceMib, 0, n.into())?;
        }
        Ok(caps
            .get(&Metric::WorkspaceMib)
            .map(|n| u32::try_from(*n).unwrap_or(u32::MAX)))
    }
    pub async fn capacity_usage(&self) -> Result<Totals, ApiError> {
        let mut c = self.pool.acquire().await.map_err(db)?;
        let mut total = live(&mut c).await?;
        if self.development_catalog().is_ok() {
            for k in [
                Metric::Jobs,
                Metric::Checkpoints,
                Metric::Artifacts,
                Metric::Contexts,
                Metric::CodeRuns,
            ] {
                retained::usage(&mut c, &mut total, k).await?;
            }
        }
        Ok(total)
    }
    /// Only the API's authenticated local observer writes this inventory.
    pub async fn record_supply(
        &self,
        observation: &Supply,
        images: &[CatalogItem],
    ) -> Result<(), ApiError> {
        self.development_catalog()?;
        let mut tx = self.begin_write().await?;
        let mut snapshot = observation.clone();
        let old = read::<Supply>(&mut tx, OBSERVED).await?;
        if old
            .as_ref()
            .is_some_and(|v| v.sampled_at > snapshot.sampled_at)
        {
            return Ok(());
        }
        let used = super::quota::usage(&mut tx).await?;
        snapshot.committed_cpu = used.cpu_millis;
        snapshot.committed_memory_mib = used.memory_bytes.div_ceil(1 << 20);
        if read::<Document>(&mut tx, DOC).await?.is_none() {
            let q = super::quota::policy(&mut tx).await?;
            let mut doc = Document {
                revision: 1,
                ..Default::default()
            };
            if q.revision != 0 {
                set_installation(&mut doc.policy.global, q.limits);
            }
            write(&mut tx, DOC, &doc).await?;
        }
        write(&mut tx, OBSERVED, &snapshot).await?;
        refresh_quota(&mut tx).await?;
        write(&mut tx, IMAGES, &images).await?;
        tx.commit().await.map_err(db)?;
        Ok(())
    }
    pub async fn update_budget(&self, expected: u64, policy: Policy) -> Result<Document, ApiError> {
        self.development_catalog()?;
        if !policy.valid() {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "Invalid resource policy",
            ));
        }
        let mut tx = self.begin_write().await?;
        let current = budget(&mut tx).await?.document;
        if current.revision != expected {
            if current.revision == expected.saturating_add(1) && current.policy == policy {
                return Ok(current);
            }
            return Err(conflict(
                "Resource policy changed. Refresh to review the latest revision",
            ));
        }
        let doc = Document {
            revision: current.revision.checked_add(1).ok_or_else(internal)?,
            policy,
        };
        write(&mut tx, DOC, &doc).await?;
        refresh_quota(&mut tx).await?;
        tx.commit().await.map_err(db)?;
        Ok(doc)
    }
}

fn set_installation(caps: &mut Caps, q: InstallationQuota) {
    caps.insert(Metric::Sandboxes, q.max_sandboxes.into());
    caps.insert(Metric::CpuMillis, u64::from(q.cpu_cores) * 1000);
    caps.insert(Metric::MemoryMib, u64::from(q.memory_gib) * 1024);
    caps.insert(Metric::Pids, q.max_pids.into());
}
/// Maintain the existing quota endpoint as a projection of the new policy.
/// Unavailable monitoring never zeroes a durable ceiling or evicts work.
async fn refresh_quota(tx: &mut MetadataTx<'_>) -> Result<(), ApiError> {
    let plan = budget(tx).await?;
    if plan.observation.is_none() || plan.require_fresh().is_err() {
        return Ok(());
    }
    let mut current = super::quota::policy(tx).await?;
    let caps = plan.effective(Uuid::nil(), "");
    let value = |key, scale: u64| -> u32 {
        let v = caps.get(&key).copied().unwrap_or_default();
        u32::try_from(v.div_ceil(scale)).unwrap_or(u32::MAX).max(1)
    };
    let limits = InstallationQuota {
        max_sandboxes: value(Metric::Sandboxes, 1),
        cpu_cores: value(Metric::CpuMillis, 1000),
        memory_gib: value(Metric::MemoryMib, 1024),
        max_pids: value(Metric::Pids, 1),
    };
    if current.limits != limits {
        current.limits = limits;
        current.revision = current.revision.checked_add(1).ok_or_else(internal)?;
        write(tx, "installation_quota_v1", &current).await?;
    }
    Ok(())
}
pub(super) async fn existing_api_limits(
    tx: &mut MetadataTx<'_>,
    next: InstallationQuota,
) -> Result<(), ApiError> {
    let Some(mut doc) = read::<Document>(tx, DOC).await? else {
        return Ok(());
    };
    set_installation(&mut doc.policy.global, next);
    if !doc.policy.valid() {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "Capacity exceeds supported range",
        ));
    }
    doc.revision = doc.revision.checked_add(1).ok_or_else(internal)?;
    write(tx, DOC, &doc).await
}

async fn inflight(c: &mut sqlx::AnyConnection, t: &mut Totals) -> Result<(), ApiError> {
    let rows:Vec<(i64,String)>=sqlx::query_as("SELECT COUNT(*),COALESCE(m.value,'') FROM executions e
        JOIN sandboxes s ON e.sandbox_id=s.id LEFT JOIN meta m ON m.key='capacity-run.' || e.sandbox_id
        WHERE e.state IN ('pending','running','unknown') AND s.cleanup<>'complete' GROUP BY 2")
        .fetch_all(c).await.map_err(db)?;
    for (amount, tag) in rows {
        let n = u64::try_from(amount).map_err(|_| internal())?;
        t.installation.executions += n;
        if !tag.is_empty() {
            let scope: Scope = decode(&tag)?;
            t.owners.entry(scope.owner).or_default().executions += n;
            t.templates.entry(scope.template).or_default().executions += n;
        }
    }
    Ok(())
}

/// Unknown outcomes consume their slot until their terminal receipt or
/// resource cleanup is confirmed. No history is discarded on admission.
pub(super) async fn command_slot(tx: &mut MetadataTx<'_>, sid: Uuid) -> Result<(), ApiError> {
    let count:i64=sqlx::query_scalar("SELECT COUNT(*) FROM executions WHERE sandbox_id=$1 AND state IN ('pending','running','unknown')")
        .bind(sid.to_string()).fetch_one(&mut **tx).await.map_err(db)?;
    if count >= goldenhoop_protocol::capacity::EXECUTION_WINDOW as i64 {
        return Err(ApiError::new(
            ErrorCode::QuotaExceeded,
            "sandbox command queue is full",
        ));
    }
    let plan = budget(tx).await?;
    if plan.inactive() {
        return Ok(());
    }
    let tag = charged(tx, sid).await?;
    let mut totals = Totals::default();
    inflight(tx, &mut totals).await?;
    totals.check(
        &plan,
        tag.as_ref().map_or(Uuid::nil(), |s| s.owner),
        tag.as_ref().map_or("", |s| s.template.as_str()),
        Metric::Executions,
        1,
    )
}
