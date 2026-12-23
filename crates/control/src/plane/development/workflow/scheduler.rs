//! The elected shared API reconciles short, leased steps. No scheduler holds
//! a database connection while Windows boots, data transfers or a user works.
use super::*;
use runs::{Control, Definition, Stage, Step};
use std::sync::Weak;
use tokio::task::JoinSet;
const LEASE_MS: i64 = 60_000;

pub(super) fn start(app: Weak<Config>, root: Unified, limit: Arc<Semaphore>) {
    tokio::spawn(async move {
        let mut work = JoinSet::new();
        let mut next_gc = now() + 30_000;
        loop {
            let Some(config) = app.upgrade() else { break };
            let Some(hub) = config.dev.as_ref() else {
                break;
            };
            let Ok(engine) = hub.engine() else { break };
            while work.try_join_next().is_some() {}
            let slots = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 32));
            if work.len() < slots
                && let Ok(ids) = due(&hub.db, slots - work.len()).await
            {
                for id in ids {
                    let config = config.clone();
                    let controller = root.clone();
                    let limit = limit.clone();
                    work.spawn(async move {
                        let _ = tick(&config, &controller, limit, &id).await;
                    });
                }
            }
            if now() >= next_gc {
                next_gc = now() + 60_000;
                let config = config.clone();
                work.spawn(async move {
                    if let Some(hub) = config.dev.as_ref() {
                        if team::purge_due(hub).await.is_err() {
                            eprintln!("Project reclamation deferred");
                        }
                        let _ = library::sweep(hub).await;
                    }
                });
            }
            tokio::select! {
                _=tokio::time::sleep(Duration::from_secs(2))=>{},
                _=engine.notify.notified()=>{},
                Some(_)=work.join_next(),if !work.is_empty()=>{}
            }
            drop(config);
        }
    });
}
async fn due(db: &AnyPool, n: usize) -> R<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM flow_steps WHERE state NOT IN ('passed','failed','cancelled','delivered')
        AND EXISTS(SELECT 1 FROM flow_runs r WHERE r.id=flow_steps.run AND NOT r.awaiting)
        AND due<=$1 AND (claim IS NULL OR lease<=$1) ORDER BY due,ordinal LIMIT $2",
    )
    .bind(now())
    .bind(n as i64)
    .fetch_all(db)
    .await?)
}
struct Work {
    step: Step,
    definition: Definition,
    identity: Identity,
    space: Uuid,
    control: Option<Control>,
    ticket: Uuid,
    revision: i64,
}

async fn claim(db: &AnyPool, id: &str) -> R<Option<Work>> {
    let mut tx = writer(db).await?;
    // Lock the run while granting a slot, so two consumers cannot both take
    // the last slot of a plan with an explicit concurrency limit.
    let Some(row)=sqlx::query("SELECT r.auth,r.spec,r.space,s.record,s.revision FROM flow_steps s JOIN flow_runs r ON s.run=r.id
        WHERE s.id=$1 AND NOT r.awaiting AND s.state NOT IN ('passed','failed','cancelled','delivered')
        AND s.due<=$2 AND (s.claim IS NULL OR s.lease<=$2) FOR UPDATE OF r,s SKIP LOCKED")
       .bind(id).bind(now()).fetch_optional(&mut *tx).await? else{return Ok(None)};
    let step: Step = decode(row.try_get("record")?)?;
    if step.id.to_string() != id {
        return Err(internal());
    }
    let definition: Definition = decode(row.try_get("spec")?)?;
    let control: Option<String> =
        sqlx::query_scalar("SELECT command FROM flow_controls WHERE step=$1 AND done IS NULL")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    if step.state == Stage::Queued
        && control.is_none()
        && let Some(n) = definition.plan.parallelism
    {
        let active:i64=sqlx::query_scalar("SELECT count(*) FROM flow_steps WHERE run=$1 AND id<>$2 AND
          ((state='queued' AND claim IS NOT NULL AND lease>$3) OR state IN ('starting','transferring','snapshotting','restoring','executing','collecting','manual','releasing'))")
          .bind(step.run.to_string()).bind(id).bind(now()).fetch_one(&mut *tx).await?;
        if active >= i64::from(n) {
            sqlx::query("UPDATE flow_steps SET due=$1 WHERE id=$2")
                .bind(now() + 1500)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Ok(None);
        }
    }
    let ticket = Uuid::new_v4();
    sqlx::query("UPDATE flow_steps SET claim=$1,lease=$2 WHERE id=$3")
        .bind(ticket.to_string())
        .bind(now() + LEASE_MS)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(Work {
        step,
        definition,
        identity: decode(row.try_get("auth")?)?,
        space: uuid(row.try_get("space")?)?,
        control: control.as_deref().map(decode).transpose()?,
        ticket,
        revision: row.try_get("revision")?,
    }))
}

async fn tick(config: &Config, root: &Unified, limit: Arc<Semaphore>, id: &str) -> R<()> {
    let hub = config.dev.as_ref().ok_or_else(offline)?;
    let db = &hub.db;
    let Some(mut item) = claim(db, id).await? else {
        return Ok(());
    };
    let prev = item.step.state;
    let previous_reason = item.step.reason.clone();
    let previous_wait = item.step.waiting.clone();
    item.step.waiting.clear();
    let ticket = item.ticket.to_string();
    let outcome = {
        let future = item.advance(config, root, limit, hub);
        tokio::pin!(future);
        loop {
            tokio::select! {
                outcome=&mut future=>break outcome,
                _=tokio::time::sleep(Duration::from_millis(LEASE_MS as u64/3))=>{
                    let n=sqlx::query("UPDATE flow_steps SET lease=$1 WHERE id=$2 AND claim=$3").bind(now()+LEASE_MS).bind(id).bind(&ticket).execute(db).await?;
                    if n.rows_affected()!=1{return Err(busy())}
                }
            }
        }
    };
    let delay = match outcome {
        Ok(delay) => delay,
        Err(e) => item.failed(e),
    };
    let mut tx = writer(db).await?;
    let s = &item.step;
    let locked = sqlx::query("SELECT id FROM flow_runs WHERE id=$1 FOR UPDATE")
        .bind(s.run.to_string())
        .fetch_optional(&mut *tx)
        .await?;
    if locked.is_none() {
        return Err(gone());
    }
    let n=sqlx::query("UPDATE flow_steps SET record=$1,state=$2,revision=revision+1,due=$3,sandbox=$4,claim=NULL,lease=NULL
                       WHERE id=$5 AND claim=$6 AND revision=$7")
        .bind(encode(s)?).bind(s.state.key()?).bind(now()+delay).bind(s.sandbox_id.map(|s|s.to_string()))
        .bind(id).bind(ticket).bind(item.revision).execute(&mut *tx).await?;
    if n.rows_affected() != 1 {
        return Err(busy());
    }
    if let Some(c) = item.control {
        sqlx::query("UPDATE flow_controls SET done=$1 WHERE id=$2 AND step=$3")
            .bind(now())
            .bind(c.id.to_string())
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    if s.state.terminal() {
        sqlx::query("DELETE FROM flow_pins WHERE run=$1 AND NOT EXISTS(
            SELECT 1 FROM flow_steps WHERE run=$1 AND state NOT IN ('passed','failed','cancelled','delivered'))")
            .bind(s.run.to_string()).execute(&mut *tx).await?;
    }
    if s.state != prev || previous_reason != s.reason || previous_wait != s.waiting {
        sqlx::query("INSERT INTO flow_events(id,space,actor,at_ms,action,target,detail) VALUES($1,$2,$3,$4,$5,$6,$7)")
          .bind(Uuid::new_v4().to_string()).bind(item.space.to_string()).bind(item.identity.actor.to_string())
          .bind(now()).bind(s.state.key()?).bind(id).bind(if s.waiting.is_empty(){&s.reason}else{&s.waiting}).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}
// A cold Windows boot on shared storage can take several minutes. Bound
// guest readiness by both the test budget and the original sandbox lease.
// Do not renew an existing sandbox or use up its entire lease waiting.
fn guest_budget(start: i64, expires: Option<i64>, ttl: u64) -> i64 {
    let budget = i64::try_from(ttl).unwrap_or(i64::MAX).saturating_mul(1000);
    let left = expires
        .map_or(budget, |v| v.saturating_sub(start).min(budget))
        .max(0);
    (left - (left / 10).clamp(10_000, 60_000)).max(0)
}
#[cfg(test)]
#[test]
fn cold_guest_waits_within_both_leases() {
    assert_eq!(guest_budget(1_000, Some(1_201_000), 3600), 1_140_000);
    assert_eq!(guest_budget(0, Some(60_000), 3600), 50_000);
    assert_eq!(guest_budget(0, None, 120), 108_000);
    assert_eq!(guest_budget(3000, Some(2000), 120), 0);
}

impl Work {
    fn failed(&mut self, error: Fault) -> i64 {
        let s = &mut self.step;
        let plan = &self.definition.plan;
        let elapsed = now().saturating_sub(s.changed_at);
        if s.state == Stage::Releasing {
            s.waiting = "Awaiting verified resource cleanup".into();
            return 5000;
        }
        let revoked = error.0 == FORBIDDEN
            || error.0 == StatusCode::UNAUTHORIZED
            || error.0 == StatusCode::NOT_FOUND;
        let transient = matches!(
            error.0,
            UNAVAILABLE | CONFLICT | StatusCode::TOO_MANY_REQUESTS
        );
        if transient
            && !revoked
            && elapsed
                < match s.state {
                    Stage::Queued => plan.ttl_seconds as i64 * 1000,
                    Stage::Starting => 300_000,
                    Stage::Transferring if error.1.contains("Windows file service") => {
                        guest_budget(s.changed_at, s.sandbox_expires_at, plan.ttl_seconds)
                    }
                    Stage::Snapshotting | Stage::Restoring => 120_000,
                    _ => 12_000,
                }
        {
            s.waiting = error.1.to_owned();
            return 3000;
        }
        s.reason = error.1.to_owned();
        if s.state == Stage::Collecting {
            s.collection_error = true
        } else {
            s.verdict = Some(false)
        }
        if revoked
            || matches!(
                s.state,
                Stage::Starting | Stage::Queued | Stage::Held | Stage::Manual
            )
        {
            s.finish_or_release(true)
        } else {
            s.after_results(plan)
        }
        0
    }
    async fn advance(
        &mut self,
        config: &Config,
        root: &Unified,
        limit: Arc<Semaphore>,
        hub: &Hub,
    ) -> R<i64> {
        if self.step.state == Stage::Releasing {
            runtime::release(root, hub, self.identity.actor, &mut self.step).await?;
            return Ok(0);
        }
        integration::verify_lease(hub, self.step.run).await?;
        let user = self.identity.resolve(root).await?;
        let ctx = Context::new(&user, root, hub, self.space);
        ctx.write(ctx.role().await?)?;
        ctx.rights(true, true)?;
        let p = &self.definition.plan;
        let s = &mut self.step;
        if let Some(c) = &self.control
            && s.control_ok(c.decision)
        {
            s.note = c.note.clone();
            match c.decision {
                Decision::Cancel => {
                    if let Some(execution) = s.execution {
                        let store = root.store()?;
                        let e = store.public_execution(execution).await.map_err(vm::fault)?;
                        if Some(e.sandbox_id) != s.sandbox_id {
                            return Err(denied());
                        }
                        if !e.state.is_terminal() {
                            store.cancel_execution(execution).await.map_err(vm::fault)?;
                        }
                    }
                    s.cancelled = true;
                    s.verdict = None;
                    s.finish_or_release(true)
                }
                Decision::Pass | Decision::Fail => {
                    s.verdict = Some(c.decision == Decision::Pass);
                    s.to(Stage::Collecting)
                }
                Decision::Retry => {
                    s.collection_error = false;
                    s.reason.clear();
                    s.to(Stage::Collecting)
                }
                Decision::Release => s.finish_or_release(true),
                Decision::Restore => {
                    s.snapshot_op = Some(c.id);
                    s.to(Stage::Restoring)
                }
            }
            return Ok(0);
        }
        let before = s.state;
        match before {
            Stage::Queued => {
                if now().saturating_sub(s.created_at) > p.ttl_seconds as i64 * 1000 {
                    return Err(bad("Timed out waiting for capacity"));
                }
                ctx.admit(s, &self.definition).await?
            }
            Stage::Starting => ctx.provision(s, config, limit).await?,
            Stage::Transferring => ctx.transfer(s, &self.definition).await?,
            Stage::Snapshotting | Stage::Restoring => ctx.checkpoint(s, p).await?,
            Stage::Executing => ctx.execute(s, p).await?,
            Stage::Manual | Stage::Held => {
                let sid = s.sid()?;
                let stored = root.store()?.sandbox(sid).await.map_err(vm::fault)?;
                if stored.sandbox.state != SandboxState::Running {
                    s.verdict = Some(false);
                    if s.reason.is_empty() {
                        s.reason = "Sandbox stopped before the test was complete".into()
                    }
                    s.finish_or_release(true)
                } else if before == Stage::Held && s.release_at.is_some_and(|t| t <= now()) {
                    s.finish_or_release(true)
                } else {
                    ctx.runtime(sid).await?;
                    return Ok(5000);
                }
            }
            Stage::Collecting => ctx.collect(s, p).await?,
            _ => return Err(internal()),
        }
        Ok(if s.state != before {
            0
        } else {
            match s.state {
                Stage::Queued => 3000,
                Stage::Transferring | Stage::Collecting => 0,
                _ => 1250,
            }
        })
    }
}
