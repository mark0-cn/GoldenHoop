//! Scheduled command jobs use the same transactional dispatch queue as interactive commands.
//! Submission, cancellation, new execution IDs and schedule changes share the metadata write lock.
use super::*;
use crate::executions::insert_pending;
type Tx<'a> = MetadataTx<'a>;

#[derive(Serialize, Deserialize)]
struct Record {
    job: Job,
    command: CommandSpec,
    actor: Option<Uuid>,
}

fn invalid(msg: &'static str) -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, msg)
}
fn denied() -> ApiError {
    ApiError::new(ErrorCode::Forbidden, "job is outside the caller's grant")
}
fn conflict() -> ApiError {
    ApiError::new(ErrorCode::Conflict, "job changed, refresh before acting")
}
fn live(phase: JobPhase) -> bool {
    matches!(
        phase,
        JobPhase::Scheduled | JobPhase::Running | JobPhase::Cancelling | JobPhase::AwaitingApproval
    )
}

fn validate(spec: &JobSpec) -> Result<(), ApiError> {
    goldenhoop_core::validate_command(&spec.command)?;
    goldenhoop_core::variables::validate(&spec.command.env, 128)?;
    if [&spec.title, &spec.project, &spec.agent]
        .into_iter()
        .any(|s| s.trim().is_empty() || s.len() > 160 || s.chars().any(char::is_control))
        || encode(&spec.command)?.len() > 16384
        || spec.batch_id.is_some_and(|id| id.is_nil())
        || spec.priority > 9
        || !(1..=100).contains(&spec.runs)
        || spec
            .interval_seconds
            .is_some_and(|n| !(60..=2_592_000).contains(&n))
        || (spec.runs > 1) != spec.interval_seconds.is_some()
    {
        return Err(invalid(
            "expected a title, project, agent, literal command without environment credentials, 1..100 runs and an interval of at least 60 seconds for repeats",
        ));
    }
    Ok(())
}

async fn put(tx: &mut Tx<'_>, name: String, value: &str) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2) ON CONFLICT(key) DO UPDATE SET value=excluded.value")
        .bind(name).bind(value).execute(&mut **tx).await.map_err(db)?;
    Ok(())
}

async fn read(tx: &mut Tx<'_>, id: Uuid) -> Result<Record, ApiError> {
    let raw: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
        .bind(format!("job-v1.{id}"))
        .fetch_optional(&mut **tx)
        .await
        .map_err(db)?;
    decode(&raw.ok_or_else(|| not_found("job"))?)
}

async fn save(tx: &mut Tx<'_>, record: &mut Record, now: DateTime<Utc>) -> Result<(), ApiError> {
    let job = &mut record.job;
    job.updated_at = now;
    job.revision += 1;
    let id = job.id;
    let slot = format!("job-owner.{}", job.sandbox_id);
    if matches!(job.phase, JobPhase::Running | JobPhase::Cancelling) {
        put(tx, slot, &id.to_string()).await?;
    } else {
        sqlx::query("DELETE FROM meta WHERE key=$1 AND value=$2")
            .bind(slot)
            .bind(id.to_string())
            .execute(&mut **tx)
            .await
            .map_err(db)?;
    }
    let key = format!("job-live.{id}");
    if live(job.phase) {
        let due = match job.phase {
            JobPhase::Running | JobPhase::Cancelling => now + chrono::Duration::seconds(1),
            _ => job
                .next_at
                .unwrap_or(now)
                .min(now + chrono::Duration::seconds(30)),
        };
        put(tx, key, &format!("{:020}", due.timestamp_millis())).await?;
    } else {
        job.next_at = None;
        sqlx::query("DELETE FROM meta WHERE key=$1")
            .bind(key)
            .execute(&mut **tx)
            .await
            .map_err(db)?;
    }
    put(tx, format!("job-v1.{id}"), &encode(record)?).await
}

async fn permitted(tx: &mut Tx<'_>, actor: Option<Uuid>, sandbox: Uuid) -> Result<bool, ApiError> {
    let Some(id) = actor else { return Ok(true) };
    let row: Option<String> = sqlx::query_scalar("SELECT payload FROM api_keys WHERE id=$1")
        .bind(id.to_string())
        .fetch_optional(&mut **tx)
        .await
        .map_err(db)?;
    let Some(raw) = row else { return Ok(false) };
    let mut key: ApiKey = decode(&raw)?;
    crate::security::browser_scope(tx, &mut key).await?;
    Ok(key.revoked_at.is_none()
        && key.expires_at > Utc::now()
        && key.resources.permits(sandbox)
        && key.permissions.contains(&KeyPermission::Execute)
        && key.permissions.contains(&KeyPermission::Read))
}

impl Store {
    /// Reserve a stable job ID. Duplicate submissions never add another scheduled run.
    pub async fn submit_job(
        &self,
        sandbox: Uuid,
        spec: &JobSpec,
        key: &str,
        actor: Option<Uuid>,
    ) -> Result<Job, ApiError> {
        validate(spec)?;
        let mut tx = self.begin_write().await?;
        if !permitted(&mut tx, actor, sandbox).await? {
            return Err(denied());
        }
        let id = Uuid::new_v4();
        if let Some(existing) = reserve(
            &mut tx,
            &format!("jobs:{sandbox}:{}", actor.unwrap_or_default()),
            key,
            &fingerprint(spec)?,
            id,
        )
        .await?
        {
            return Ok(read(&mut tx, existing).await?.job);
        }
        crate::capacity::check_retained(
            &mut tx,
            sandbox,
            goldenhoop_protocol::capacity::Metric::Jobs,
        )
        .await?;
        isolated::require_work(&mut tx, sandbox, Capability::Commands).await?;
        let now = Utc::now();
        let start = spec.start_at.unwrap_or(now).max(now);
        let raw: String = sqlx::query_scalar("SELECT payload FROM sandboxes WHERE id=$1")
            .bind(sandbox.to_string())
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
        let end = decode::<Sandbox>(&raw)?.expires_at;
        let span = i64::from(spec.runs - 1) * i64::from(spec.interval_seconds.unwrap_or(0));
        if start
            .checked_add_signed(chrono::Duration::seconds(span))
            .is_none_or(|v| v >= end)
        {
            return Err(invalid(
                "last scheduled start must precede sandbox expiration",
            ));
        }
        let job = Job {
            id,
            batch_id: spec.batch_id,
            sandbox_id: sandbox,
            title: spec.title.clone(),
            project: spec.project.clone(),
            agent: spec.agent.clone(),
            created_at: now,
            updated_at: now,
            revision: 0,
            priority: spec.priority,
            preemptible: spec.preemptible,
            phase: if spec.approval {
                JobPhase::AwaitingApproval
            } else {
                JobPhase::Scheduled
            },
            next_at: Some(start),
            interval_seconds: spec.interval_seconds,
            runs: spec.runs,
            completed: 0,
            attempts: vec![],
            elapsed_ms: 0,
            reason: None,
            approval: spec.approval,
            command_sha256: fingerprint(&spec.command)?,
        };
        let mut record = Record {
            job,
            command: spec.command.clone(),
            actor,
        };
        put(
            &mut tx,
            format!("job-box.{sandbox}.{id}"),
            &format!("job-v1.{id}"),
        )
        .await?;
        save(&mut tx, &mut record, now).await?;
        tx.commit().await.map_err(db)?;
        Ok(record.job)
    }

    /// Read visible task summaries in creation order. Scope filtering occurs
    /// before pagination. Only the public job is returned, never the command.
    pub async fn task_commands(
        &self,
        allowed: &KeyResources,
        before: (i64, &str),
        limit: u32,
    ) -> Result<Vec<(i64, Job)>, ApiError> {
        if !(1..=101).contains(&limit) {
            return Err(invalid("Invalid workbench task page"));
        }
        let pool = self.development_catalog()?;
        let ids = match allowed {
            KeyResources::All => None,
            KeyResources::Sandboxes(s) if s.is_empty() => return Ok(Vec::new()),
            KeyResources::Sandboxes(s) => Some(encode(s)?),
        };
        let rows:Vec<(i64,String)>=sqlx::query_as(
           "WITH listed AS MATERIALIZED (SELECT value::jsonb->'job' AS job FROM meta
             WHERE key>='job-v1.' AND key<'job-v1/'),
            visible AS (SELECT job,CAST(extract(epoch FROM (job->>'created_at')::timestamptz)*1000000 AS BIGINT) AS created
             FROM listed WHERE $1::text IS NULL OR job->>'sandbox_id' IN
                 (SELECT jsonb_array_elements_text($1::text::jsonb)))
            SELECT created,job::text FROM visible
            WHERE (created,((job->>'id')||'.command') COLLATE \"C\") < ($2,$3)
            ORDER BY created DESC, ((job->>'id')||'.command') COLLATE \"C\" DESC LIMIT $4")
            .bind(ids).bind(before.0).bind(before.1).bind(i64::from(limit)).fetch_all(&pool).await.map_err(db)?;
        rows.into_iter()
            .map(|(time, row)| {
                let job: Job = decode(&row)?;
                if !allowed.permits(job.sandbox_id) {
                    return Err(internal());
                }
                Ok((time, job))
            })
            .collect()
    }

    /// A scoped listing never includes another sandbox or the command arguments.
    pub async fn jobs(
        &self,
        sandbox: Option<Uuid>,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<JobPage, ApiError> {
        if !(1..=100).contains(&limit) {
            return Err(invalid("job page limit must be 1..100"));
        }
        let prefix = sandbox
            .map(|id| format!("job-box.{id}"))
            .unwrap_or_else(|| "job-v1".into());
        let rows:Vec<String>=sqlx::query_scalar(if sandbox.is_some(){
            "SELECT r.value FROM meta i JOIN meta r ON r.key=i.value WHERE i.key>$1 AND i.key<$2 ORDER BY i.key LIMIT $3"
        }else{"SELECT value FROM meta WHERE key>$1 AND key<$2 ORDER BY key LIMIT $3"})
            .bind(format!("{prefix}.{}",after.unwrap_or_default())).bind(format!("{prefix}/")).bind(i64::from(limit)+1)
            .fetch_all(&self.pool).await.map_err(db)?;
        let mut items = Vec::new();
        for raw in rows.iter().take(limit as usize) {
            let record: Record = decode(raw)?;
            if sandbox.is_some_and(|id| id != record.job.sandbox_id) {
                return Err(internal());
            }
            items.push(record.job);
        }
        let next_cursor = if rows.len() > items.len() {
            items.last().map(|j| j.id)
        } else {
            None
        };
        Ok(JobPage { items, next_cursor })
    }

    /// Full command inspection is restricted to the original principal and bootstrap approvers.
    pub async fn job_command(
        &self,
        sandbox: Uuid,
        id: Uuid,
        actor: Option<Uuid>,
    ) -> Result<CommandSpec, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let record = read(&mut tx, id).await?;
        if record.job.sandbox_id != sandbox || (actor.is_some() && actor != record.actor) {
            return Err(denied());
        }
        Ok(record.command)
    }

    /// Apply an operator action once at the observed revision. A retry creates a new execution
    /// only after the previous one is definitively finished. Approval is administrator-only.
    pub async fn control_job(
        &self,
        sandbox: Uuid,
        id: Uuid,
        change: &JobControl,
        key: &str,
        actor: Option<Uuid>,
    ) -> Result<Job, ApiError> {
        let mut tx = self.begin_write().await?;
        let mut record = read(&mut tx, id).await?;
        let j = &mut record.job;
        if j.sandbox_id != sandbox
            || actor.is_some() && (actor != record.actor || change.action == JobAction::Approve)
            || !permitted(&mut tx, actor, sandbox).await?
        {
            return Err(denied());
        }
        if reserve(
            &mut tx,
            &format!("job-change:{id}:{}", actor.unwrap_or_default()),
            key,
            &fingerprint(change)?,
            id,
        )
        .await?
        .is_some()
        {
            return Ok(record.job);
        }
        if change.expected_revision != j.revision {
            return Err(conflict());
        }
        let now = Utc::now();
        match change.action {
            JobAction::Approve if j.phase == JobPhase::AwaitingApproval => {
                j.phase = JobPhase::Scheduled
            }
            JobAction::Cancel
                if matches!(j.phase, JobPhase::Scheduled | JobPhase::AwaitingApproval) =>
            {
                j.phase = JobPhase::Cancelled
            }
            JobAction::Cancel if j.phase == JobPhase::Running => {
                let execution = j.attempts.last().ok_or_else(internal)?.execution_id;
                snapshots::require_dispatch(&mut tx, sandbox).await?;
                sqlx::query(
                    "UPDATE executions SET cancel_requested=1 WHERE id=$1 AND sandbox_id=$2",
                )
                .bind(execution.to_string())
                .bind(sandbox.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
                j.phase = JobPhase::Cancelling;
            }
            JobAction::Retry
                if matches!(j.phase, JobPhase::Cancelled | JobPhase::Failed)
                    && j.attempts.len() < 256 =>
            {
                crate::capacity::check_retained(
                    &mut tx,
                    sandbox,
                    goldenhoop_protocol::capacity::Metric::Jobs,
                )
                .await?;
                isolated::require_work(&mut tx, sandbox, Capability::Commands).await?;
                j.phase = if j.approval {
                    JobPhase::AwaitingApproval
                } else {
                    JobPhase::Scheduled
                };
                j.reason = None;
                j.next_at = Some(now);
            }
            _ => return Err(conflict()),
        }
        save(&mut tx, &mut record, now).await?;
        tx.commit().await.map_err(db)?;
        Ok(record.job)
    }

    /// Monitor only active entries. Aggregate all principals and never export job names.
    pub async fn job_metrics(&self, now: DateTime<Utc>) -> Result<[i64; 4], ApiError> {
        let rows:Vec<String>=sqlx::query_scalar("SELECT r.value FROM meta i JOIN meta r ON r.key='job-v1.' || substr(i.key,10) WHERE i.key>='job-live.' AND i.key<'job-live/'")
            .fetch_all(&self.pool).await.map_err(db)?;
        let mut totals = [0i64; 4];
        for row in rows {
            let j = decode::<Record>(&row)?.job;
            match j.phase {
                JobPhase::AwaitingApproval => totals[0] += 1,
                JobPhase::Scheduled => {
                    totals[1] += 1;
                    if let Some(at) = j.next_at {
                        totals[3] = totals[3].max((now - at).num_seconds());
                    }
                }
                JobPhase::Running | JobPhase::Cancelling => totals[2] += 1,
                _ => {}
            }
        }
        Ok(totals)
    }

    /// Poll only indexed live jobs. The worker rechecks its session and the creator's
    /// authorization before enqueueing a command in the same transaction as the attempt.
    pub async fn advance_jobs(&self, pressure: bool) -> Result<(), ApiError> {
        let now = Utc::now();
        let rows:Vec<String>=sqlx::query_scalar("SELECT r.value FROM meta i JOIN meta r ON r.key='job-v1.' || substr(i.key,10) WHERE i.key>='job-live.' AND i.key<'job-live/' AND i.value<=$1 ORDER BY i.value,i.key LIMIT 256")
            .bind(format!("{:020}",now.timestamp_millis())).fetch_all(&self.pool).await.map_err(db)?;
        let mut due = rows
            .iter()
            .map(|raw| decode::<Record>(raw).map(|r| r.job))
            .collect::<Result<Vec<_>, _>>()?;
        due.sort_by_key(|j| {
            (
                j.phase == JobPhase::Scheduled,
                std::cmp::Reverse(j.priority),
                j.created_at,
            )
        });
        let mut failure = None;
        for entry in due {
            if let Err(error) = self.advance_job(entry.id, pressure).await {
                failure = Some(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }

    async fn advance_job(&self, id: Uuid, pressure: bool) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        let mut record = read(&mut tx, id).await?;
        let now = Utc::now();
        let j = &mut record.job;
        if !live(j.phase) {
            return Ok(());
        }
        if matches!(j.phase, JobPhase::Running | JobPhase::Cancelling) {
            let attempt = j.attempts.last_mut().ok_or_else(internal)?;
            let raw: String =
                sqlx::query_scalar("SELECT payload FROM executions WHERE id=$1 AND sandbox_id=$2")
                    .bind(attempt.execution_id.to_string())
                    .bind(j.sandbox_id.to_string())
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(db)?;
            let outcome: Execution = decode(&raw)?;
            attempt.started_at = outcome.started_at;
            if !outcome.state.is_terminal() {
                if attempt.state == outcome.state {
                    return Ok(());
                }
                attempt.state = outcome.state;
            } else {
                attempt.finished_at = outcome.finished_at;
                attempt.exit_code = outcome.exit_code;
                attempt.state = outcome.state;
                if let (Some(start), Some(end)) = (outcome.started_at, outcome.finished_at) {
                    j.elapsed_ms = j
                        .elapsed_ms
                        .saturating_add((end - start).num_milliseconds().max(0) as u64);
                }
                if j.phase == JobPhase::Cancelling || outcome.state == ExecutionState::Cancelled {
                    j.phase = JobPhase::Cancelled;
                } else if outcome.state != ExecutionState::Succeeded || outcome.exit_code != Some(0)
                {
                    j.phase = JobPhase::Failed;
                    j.reason = Some("execution_failed".into());
                } else {
                    j.completed += 1;
                    if j.completed >= j.runs {
                        j.phase = JobPhase::Succeeded;
                    } else {
                        j.phase = JobPhase::Scheduled;
                        j.next_at = Some(
                            now + chrono::Duration::seconds(i64::from(
                                j.interval_seconds.ok_or_else(internal)?,
                            )),
                        );
                    }
                }
            }
        } else {
            let raw: String = sqlx::query_scalar("SELECT payload FROM sandboxes WHERE id=$1")
                .bind(j.sandbox_id.to_string())
                .fetch_one(&mut *tx)
                .await
                .map_err(db)?;
            let sandbox: Sandbox = decode(&raw)?;
            if sandbox.expires_at <= now
                || sandbox.cleanup == CleanupState::Complete
                || matches!(
                    sandbox.state,
                    SandboxState::Failed | SandboxState::Terminated | SandboxState::Stopping
                )
            {
                j.phase = JobPhase::Expired;
                j.reason = Some("sandbox_closed".into());
            } else if !permitted(&mut tx, record.actor, j.sandbox_id).await? {
                j.phase = JobPhase::Revoked;
                j.reason = Some("grant_revoked".into());
            } else if human_control(&mut tx, j.sandbox_id).await?.active
                || j.phase == JobPhase::AwaitingApproval
                || pressure
                || j.next_at.is_some_and(|t| t > now)
                || sandbox.state != SandboxState::Running
                || occupied(&mut tx, j, record.actor, now).await?
            {
                put(
                    &mut tx,
                    format!("job-live.{id}"),
                    &format!(
                        "{:020}",
                        (now + chrono::Duration::seconds(5))
                            .min(
                                j.next_at
                                    .filter(|t| *t > now)
                                    .unwrap_or(now + chrono::Duration::seconds(5))
                            )
                            .timestamp_millis()
                    ),
                )
                .await?;
                return tx.commit().await.map_err(db);
            } else {
                let result =
                    match isolated::require_work(&mut tx, j.sandbox_id, Capability::Commands).await
                    {
                        Ok(()) => {
                            insert_pending(&mut tx, j.sandbox_id, Uuid::new_v4(), &record.command)
                                .await
                        }
                        Err(e) => Err(e),
                    };
                match result {
                    Ok(execution) => {
                        j.phase = JobPhase::Running;
                        j.next_at = None;
                        j.attempts.push(JobAttempt {
                            execution_id: execution.id,
                            submitted_at: now,
                            started_at: None,
                            finished_at: None,
                            state: execution.state,
                            exit_code: None,
                        });
                    }
                    Err(e)
                        if matches!(
                            e.code,
                            ErrorCode::InvalidState
                                | ErrorCode::QuotaExceeded
                                | ErrorCode::Forbidden
                        ) =>
                    {
                        j.phase = JobPhase::Failed;
                        j.reason = Some("dispatch_rejected".into());
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        save(&mut tx, &mut record, now).await?;
        tx.commit().await.map_err(db)
    }
}

// Observe the old terminal result before reusing a slot. Existing interactive
// sessions and ordinary commands are never candidates for priority cancellation.
async fn occupied(
    tx: &mut Tx<'_>,
    waiting: &Job,
    actor: Option<Uuid>,
    now: DateTime<Utc>,
) -> Result<bool, ApiError> {
    let owner: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
        .bind(format!("job-owner.{}", waiting.sandbox_id))
        .fetch_optional(&mut **tx)
        .await
        .map_err(db)?;
    let Some(id) = owner else { return Ok(false) };
    let mut previous = read(tx, Uuid::parse_str(&id).map_err(|_| internal())?).await?;
    let j = &mut previous.job;
    if j.sandbox_id != waiting.sandbox_id {
        return Err(internal());
    }
    if j.phase == JobPhase::Running
        && j.preemptible
        && previous.actor == actor
        && waiting.priority > j.priority
    {
        let execution = j.attempts.last().ok_or_else(internal)?.execution_id;
        snapshots::require_dispatch(tx, j.sandbox_id).await?;
        let updated=sqlx::query("UPDATE executions SET cancel_requested=1 WHERE id=$1 AND sandbox_id=$2 AND state IN ('pending','running')")
            .bind(execution.to_string()).bind(j.sandbox_id.to_string()).execute(&mut **tx).await.map_err(db)?;
        if updated.rows_affected() == 1 {
            j.phase = JobPhase::Cancelling;
            j.reason = Some("preempted".into());
            save(tx, &mut previous, now).await?;
        }
    }
    Ok(true)
}

pub(super) async fn human_control(tx: &mut Tx<'_>, id: Uuid) -> Result<Handoff, ApiError> {
    let raw: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
        .bind(format!("handoff-v1.{id}"))
        .fetch_optional(&mut **tx)
        .await
        .map_err(db)?;
    let mut state = if let Some(payload) = raw {
        decode::<Handoff>(&payload)?
    } else {
        Handoff {
            sandbox_id: id,
            revision: 0,
            until: None,
            active: false,
        }
    };
    if state.sandbox_id != id {
        return Err(internal());
    }
    state.active = state.until.is_some_and(|deadline| deadline > Utc::now());
    Ok(state)
}

impl Store {
    /// Observe the current human-control window. Time alone cannot transfer an old lease to a new sandbox.
    pub async fn handoff(&self, id: Uuid) -> Result<Handoff, ApiError> {
        self.sandbox(id).await?;
        let mut tx = self.pool.begin().await.map_err(db)?;
        human_control(&mut tx, id).await
    }
    /// Pause admission of fresh commands and interactive input without killing an existing process.
    pub async fn change_handoff(
        &self,
        id: Uuid,
        change: &ChangeHandoff,
        key: &str,
    ) -> Result<Handoff, ApiError> {
        if change.seconds > 1800 {
            return Err(invalid("human control is limited to 30 minutes"));
        }
        let mut tx = self.begin_write().await?;
        let mut value = human_control(&mut tx, id).await?;
        if reserve(
            &mut tx,
            &format!("handoff:{id}"),
            key,
            &fingerprint(change)?,
            id,
        )
        .await?
        .is_some()
        {
            return Ok(value);
        }
        if value.revision != change.expected_revision {
            return Err(conflict());
        }
        let raw:Option<String>=sqlx::query_scalar("SELECT payload FROM sandboxes WHERE id=$1 AND state='running' AND desired='running' AND cleanup<>'complete'").bind(id.to_string()).fetch_optional(&mut *tx).await.map_err(db)?;
        let sandbox: Sandbox = decode(&raw.ok_or_else(|| not_found("running sandbox"))?)?;
        value.revision += 1;
        value.until = (change.seconds > 0).then(|| {
            sandbox
                .expires_at
                .min(Utc::now() + chrono::Duration::seconds(change.seconds.into()))
        });
        value.active = value.until.is_some_and(|deadline| deadline > Utc::now());
        put(&mut tx, format!("handoff-v1.{id}"), &encode(&value)?).await?;
        tx.commit().await.map_err(db)?;
        Ok(value)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct ActivityWindow {
    items: Vec<ActivityRecord>,
    omitted: u64,
}

impl Store {
    /// Persist a bounded operator timeline independently of the full audit trail.
    pub async fn record_activity(
        &self,
        id: Uuid,
        kind: ActivityKind,
        path: Option<String>,
    ) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        let key = format!("activity-v1.{id}");
        let raw: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
            .bind(&key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db)?;
        let mut window: ActivityWindow =
            raw.as_deref().map(decode).transpose()?.unwrap_or_default();
        if window.items.len() >= 128 {
            window.items.remove(0);
            window.omitted = window.omitted.saturating_add(1);
        }
        window.items.push(ActivityRecord {
            timestamp: Utc::now(),
            kind,
            path: path.map(|v| v.chars().take(256).filter(|c| !c.is_control()).collect()),
        });
        put(&mut tx, key, &encode(&window)?).await?;
        tx.commit().await.map_err(db)
    }

    /// Return execution identities and results, excluding private template startup commands.
    pub async fn sandbox_timeline(&self, id: Uuid) -> Result<SandboxTimeline, ApiError> {
        self.require_public_sandbox(id).await?;
        self.sandbox(id).await?;
        let rows:Vec<String>=sqlx::query_scalar("SELECT e.payload FROM executions e WHERE e.sandbox_id=$1 AND NOT EXISTS (SELECT 1 FROM sandbox_startups t WHERE t.execution_id=e.id) ORDER BY json_extract(e.payload,'$.created_at') DESC,e.id DESC LIMIT 256")
           .bind(id.to_string()).fetch_all(&self.pool).await.map_err(db)?;
        let mut executions = Vec::new();
        for raw in rows {
            let mut e: Execution = decode(&raw)?;
            if e.sandbox_id != id {
                return Err(internal());
            }
            e.reason = None;
            executions.push(e);
        }
        executions.sort_by_key(|e| e.created_at);
        let raw: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
            .bind(format!("activity-v1.{id}"))
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        let window: ActivityWindow = raw.as_deref().map(decode).transpose()?.unwrap_or_default();
        Ok(SandboxTimeline {
            sandbox_id: id,
            executions,
            activity: window.items,
            omitted: window.omitted,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn ready(db: &Store) -> Uuid {
        let profile:RuntimeProfile=serde_json::from_value(serde_json::json!({"id":"fixture","placement":"local","isolation":"gvisor","availability":"available","capabilities":["commands","files","network_isolation"],"max_resources":{"cpu_millis":16000,"memory_bytes":17179869184_u64,"pids":4096},"max_ttl_seconds":86400})).unwrap();
        let sid = db
            .create_sandbox(
                &profile,
                &CreateSandbox::new("fixture", "sha256:fixture"),
                "submit",
            )
            .await
            .unwrap()
            .sandbox
            .id;
        let mut stored = db.sandbox(sid).await.unwrap();
        for state in [SandboxState::Starting, SandboxState::Running] {
            stored.sandbox.state = state;
            db.observe(stored.clone()).await.unwrap();
        }
        sid
    }
    fn spec() -> JobSpec {
        JobSpec {
            batch_id: None,
            title: "daily".into(),
            project: "test".into(),
            agent: "review".into(),
            command: CommandSpec::new(["echo", "safe"]),
            start_at: None,
            interval_seconds: None,
            runs: 1,
            approval: false,
            priority: 3,
            preemptible: false,
        }
    }
    async fn record(db: &Store, id: Uuid) -> Job {
        let mut tx = db.pool.begin().await.unwrap();
        read(&mut tx, id).await.unwrap().job
    }
    #[tokio::test]
    async fn jobs_freeze_reviewed_variables_and_reject_secret_values() {
        let db = Store::memory().await.unwrap();
        let id = ready(&db).await;
        let mut request = spec();
        request.command.env.insert("NODE_ENV".into(), "test".into());
        request.approval = true;
        let job = db.submit_job(id, &request, "vars", None).await.unwrap();
        assert_eq!(
            db.job_command(id, job.id, None).await.unwrap().env,
            request.command.env
        );
        assert!(!serde_json::to_string(&job).unwrap().contains("NODE_ENV"));
        request
            .command
            .env
            .insert("NODE_ENV".into(), "production".into());
        assert!(db.submit_job(id, &request, "vars", None).await.is_err());
        request
            .command
            .env
            .insert("MY_API_KEY".into(), "private".into());
        assert_eq!(
            db.submit_job(id, &request, "bad", None)
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidRequest
        );
        db.close().await;
    }

    #[tokio::test]
    async fn batch_labels_correlate_only_and_replays_do_not_resubmit() {
        let db = Store::memory().await.unwrap();
        let sid = ready(&db).await;
        let mut input = spec();
        input.batch_id = Some(Uuid::nil());
        assert!(db.submit_job(sid, &input, "one", None).await.is_err());
        input.batch_id = Some(Uuid::new_v4());
        let first = db.submit_job(sid, &input, "one", None).await.unwrap();
        assert_eq!(first.batch_id, input.batch_id);
        let replay = db.submit_job(sid, &input, "one", None).await.unwrap();
        assert_eq!(first.id, replay.id);
        input.batch_id = Some(Uuid::new_v4());
        assert_eq!(
            db.submit_job(sid, &input, "one", None)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        db.close().await;
    }

    #[tokio::test]
    async fn timeline_is_bounded_and_omits_command_arguments() {
        let db = Store::memory().await.unwrap();
        let sid = ready(&db).await;
        db.create_execution(sid, &CommandSpec::new(["echo", "private-argument"]), "cmd")
            .await
            .unwrap();
        for i in 0..130 {
            db.record_activity(
                sid,
                ActivityKind::FileWritten,
                Some(format!("result-{i}.txt")),
            )
            .await
            .unwrap();
        }
        let timeline = db.sandbox_timeline(sid).await.unwrap();
        assert_eq!(timeline.omitted, 2);
        assert_eq!(timeline.activity.len(), 128);
        assert_eq!(timeline.executions.len(), 1);
        assert!(
            !serde_json::to_string(&timeline)
                .unwrap()
                .contains("private-argument")
        );
    }
    #[tokio::test]
    async fn opted_in_jobs_yield_only_after_terminal_acknowledgement() {
        let db = Store::memory().await.unwrap();
        let sid = ready(&db).await;
        let mut low = spec();
        low.preemptible = true;
        let a = db.submit_job(sid, &low, "a", None).await.unwrap();
        db.advance_job(a.id, false).await.unwrap();
        let mut high = spec();
        high.priority = 8;
        let b = db.submit_job(sid, &high, "b", None).await.unwrap();
        db.advance_job(b.id, false).await.unwrap();
        assert_eq!(record(&db, b.id).await.phase, JobPhase::Scheduled);
        let history = record(&db, a.id).await;
        assert_eq!(history.phase, JobPhase::Cancelling);
        let id = history.attempts[0].execution_id;
        assert!(db.execution(id).await.unwrap().cancel_requested);
        db.finish_execution(id, ExecutionState::Cancelled, "preempted")
            .await
            .unwrap();
        db.advance_job(a.id, false).await.unwrap();
        db.advance_job(b.id, false).await.unwrap();
        assert_eq!(record(&db, b.id).await.phase, JobPhase::Running);
    }

    #[tokio::test]
    async fn handoff_holds_jobs_without_terminating_them_and_releases_at_a_checked_revision() {
        let db = Store::memory().await.unwrap();
        let sid = ready(&db).await;
        let job = db.submit_job(sid, &spec(), "job", None).await.unwrap();
        let change = ChangeHandoff {
            seconds: 300,
            expected_revision: 0,
        };
        let hold = db.change_handoff(sid, &change, "take").await.unwrap();
        assert!(hold.active);
        assert!(
            db.create_execution(sid, &spec().command, "exec")
                .await
                .is_err()
        );
        db.advance_job(job.id, false).await.unwrap();
        assert_eq!(record(&db, job.id).await.phase, JobPhase::Scheduled);
        assert!(db.change_handoff(sid, &change, "bad").await.is_err());
        db.change_handoff(
            sid,
            &ChangeHandoff {
                seconds: 0,
                expected_revision: hold.revision,
            },
            "release",
        )
        .await
        .unwrap();
        db.advance_job(job.id, false).await.unwrap();
        assert_eq!(record(&db, job.id).await.phase, JobPhase::Running);
    }

    #[tokio::test]
    async fn restart_and_duplicate_dispatch_cannot_repeat_a_command() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("jobs.db");
        let db = Store::open(&path).await.unwrap();
        let sid = ready(&db).await;
        let first = db.submit_job(sid, &spec(), "stable", None).await.unwrap();
        assert_eq!(
            db.submit_job(sid, &spec(), "stable", None)
                .await
                .unwrap()
                .id,
            first.id
        );
        let mut other = spec();
        other.title = "new".into();
        assert!(db.submit_job(sid, &other, "stable", None).await.is_err());
        drop(db);
        let db = Store::open(&path).await.unwrap();
        db.advance_jobs(false).await.unwrap();
        db.advance_job(first.id, false).await.unwrap();
        let job = record(&db, first.id).await;
        assert_eq!(job.phase, JobPhase::Running);
        assert_eq!(db.job_metrics(Utc::now()).await.unwrap()[2], 1);
        assert_eq!(job.attempts.len(), 1);
        let eid = job.attempts[0].execution_id;
        let mut result = db.execution(eid).await.unwrap().execution;
        result.state = ExecutionState::Succeeded;
        result.exit_code = Some(0);
        result.cleanup = CleanupState::Complete;
        result.finished_at = Some(Utc::now());
        let event = ExecutionEvent {
            execution_id: eid,
            sequence: 1,
            timestamp: Utc::now(),
            kind: EventKind::Completed,
            data: serde_json::to_value(&result).unwrap(),
        };
        db.persist_execution(&result, &[event]).await.unwrap();
        db.advance_job(first.id, false).await.unwrap();
        let history = db.jobs(Some(sid), None, 10).await.unwrap();
        assert_eq!(history.items.len(), 1);
        assert_eq!(history.items[0].phase, JobPhase::Succeeded);
        assert!(
            db.jobs(Some(Uuid::new_v4()), None, 10)
                .await
                .unwrap()
                .items
                .is_empty()
        );
    }
    #[tokio::test]
    async fn actor_controls_are_revision_bound_and_revocation_stops_the_schedule() {
        let db = Store::memory().await.unwrap();
        let sid = ready(&db).await;
        let grant = db
            .issue_api_key(
                &CreateApiKey {
                    permissions: [KeyPermission::Read, KeyPermission::Execute].into(),
                    resources: KeyResources::Sandboxes([sid].into()),
                    expires_at: Utc::now() + chrono::Duration::hours(1),
                },
                Uuid::new_v4(),
            )
            .await
            .unwrap();
        let actor = Some(grant.key.id);
        let mut s = spec();
        s.approval = true;
        let job = db.submit_job(sid, &s, "job", actor).await.unwrap();
        let approve = JobControl {
            action: JobAction::Approve,
            expected_revision: job.revision,
        };
        assert!(
            db.control_job(sid, job.id, &approve, "grant", actor)
                .await
                .is_err()
        );
        db.advance_job(job.id, false).await.unwrap();
        assert!(record(&db, job.id).await.attempts.is_empty());
        db.control_job(sid, job.id, &approve, "allow", None)
            .await
            .unwrap();
        assert!(
            db.control_job(sid, job.id, &approve, "stale", None)
                .await
                .is_err()
        );
        db.revoke_api_key(grant.key.id, Uuid::new_v4())
            .await
            .unwrap();
        db.advance_job(job.id, false).await.unwrap();
        assert_eq!(record(&db, job.id).await.phase, JobPhase::Revoked);
    }
    #[tokio::test]
    async fn failed_execution_can_retry_once_and_can_be_cancelled() {
        let db = Store::memory().await.unwrap();
        let sid = ready(&db).await;
        let mut s = spec();
        s.runs = 2;
        s.interval_seconds = Some(9000);
        assert!(db.submit_job(sid, &s, "too-late", None).await.is_err());
        s.interval_seconds = Some(60);
        let j = db.submit_job(sid, &s, "scheduled", None).await.unwrap();
        db.advance_job(j.id, false).await.unwrap();
        let eid = record(&db, j.id).await.attempts[0].execution_id;
        db.finish_execution(eid, ExecutionState::Failed, "fixture")
            .await
            .unwrap();
        db.advance_job(j.id, false).await.unwrap();
        let failed = record(&db, j.id).await;
        assert_eq!(failed.phase, JobPhase::Failed);
        let retry = JobControl {
            action: JobAction::Retry,
            expected_revision: failed.revision,
        };
        let next = db
            .control_job(sid, j.id, &retry, "retry", None)
            .await
            .unwrap();
        assert_eq!(next.phase, JobPhase::Scheduled);
        let cancel = JobControl {
            action: JobAction::Cancel,
            expected_revision: next.revision,
        };
        assert_eq!(
            db.control_job(sid, j.id, &cancel, "cancel", None)
                .await
                .unwrap()
                .phase,
            JobPhase::Cancelled
        );
        db.advance_job(j.id, false).await.unwrap();
        assert_eq!(record(&db, j.id).await.attempts.len(), 1);
    }
}
