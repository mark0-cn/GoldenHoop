//! Persist exact inputs and per-target outcomes. Labels, project names and
//! dashboard filters have no effect on authority. Pending transfers do
//! not run until a named member accepts and independently passes admission.
use super::*;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Definition {
    pub plan: Plan,
    pub files: Vec<Entry>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug, Copy)]
#[serde(rename_all = "snake_case")]
pub(super) enum Stage {
    Queued,
    Starting,
    Transferring,
    Snapshotting,
    Executing,
    Manual,
    Collecting,
    Held,
    Restoring,
    Releasing,
    Passed,
    Failed,
    Cancelled,
    Delivered,
}
impl Stage {
    pub(super) fn terminal(self) -> bool {
        matches!(
            self,
            Self::Passed | Self::Failed | Self::Cancelled | Self::Delivered
        )
    }
    pub(super) fn key(self) -> R<String> {
        serde_json::to_value(self)
            .map_err(|_| internal())?
            .as_str()
            .map(str::to_owned)
            .ok_or_else(internal)
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Delivery {
    pub file: Uuid,
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Step {
    pub id: Uuid,
    pub run: Uuid,
    pub target: Target,
    pub state: Stage,
    pub ordinal: usize,
    pub sandbox_id: Option<Uuid>,
    pub workspace: Option<Uuid>,
    pub generation: u64,
    pub environment: String,
    pub image: String,
    pub name: String,
    pub created_at: i64,
    pub started_at: Option<i64>,
    #[serde(default)]
    pub sandbox_expires_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub changed_at: i64,
    pub delivered: Vec<Delivery>,
    pub outputs: Vec<Uuid>,
    pub execution: Option<Uuid>,
    pub exit_code: Option<i32>,
    pub snapshot: Option<Uuid>,
    pub snapshot_op: Option<Uuid>,
    pub verdict: Option<bool>,
    pub reason: String,
    #[serde(default)]
    pub waiting: String,
    pub note: String,
    pub release_at: Option<i64>,
    pub reclaimed: bool,
    pub attempt: u32,
    pub cancelled: bool,
    pub collection_error: bool,
}
impl Step {
    pub(super) fn new(id: Uuid, run: Uuid, ordinal: usize, target: Target, title: &str) -> Self {
        let environment = if let Target::Template { environment, .. } = &target {
            environment.clone()
        } else {
            String::new()
        };
        let slug = title.chars().take(38).collect::<String>();
        Self {
            id,
            run,
            target,
            state: Stage::Queued,
            ordinal,
            sandbox_id: None,
            workspace: None,
            generation: 0,
            environment,
            image: String::new(),
            name: format!("{slug} · {}-{}", ordinal + 1, &id.simple().to_string()[..8]),
            created_at: now(),
            started_at: None,
            sandbox_expires_at: None,
            finished_at: None,
            changed_at: now(),
            delivered: vec![],
            outputs: vec![],
            execution: None,
            exit_code: None,
            snapshot: None,
            snapshot_op: None,
            verdict: None,
            reason: String::new(),
            waiting: String::new(),
            note: String::new(),
            release_at: None,
            reclaimed: false,
            attempt: 1,
            cancelled: false,
            collection_error: false,
        }
    }
    pub(super) fn owned(&self) -> bool {
        matches!(self.target, Target::Template { .. })
    }
    pub(super) fn sid(&self) -> R<Uuid> {
        self.sandbox_id.ok_or_else(gone)
    }
    pub(super) fn to(&mut self, next: Stage) {
        self.waiting.clear();
        if self.state != next {
            self.changed_at = now()
        }
        self.state = next;
        if next.terminal() {
            self.finished_at = Some(now())
        }
    }
    pub(super) fn control_ok(&self, d: Decision) -> bool {
        match d {
            Decision::Cancel => !self.state.terminal() && self.state != Stage::Releasing,
            Decision::Pass | Decision::Fail => self.state == Stage::Manual,
            Decision::Release => self.state == Stage::Held,
            Decision::Restore => {
                matches!(self.state, Stage::Held | Stage::Manual) && self.snapshot.is_some()
            }
            Decision::Retry => self.state == Stage::Held && self.collection_error,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Control {
    pub id: Uuid,
    pub decision: Decision,
    pub note: String,
}

fn basic(plan: &Plan) -> R<()> {
    if !required_name(&plan.name)
        || plan.targets.is_empty()
        || plan.parallelism == Some(0)
        || !(120..=86400).contains(&plan.ttl_seconds)
        || plan.hold_failure_seconds > 86400
        || (!plan.destination.is_empty() && !valid_path(&plan.destination))
        || plan.outputs.iter().any(|p| !valid_path(p))
        || plan.outputs.iter().collect::<BTreeSet<_>>().len() != plan.outputs.len()
        || plan.inputs.iter().collect::<BTreeSet<_>>().len() != plan.inputs.len()
        || plan.inputs.iter().any(Uuid::is_nil)
    {
        return Err(invalid());
    }
    if matches!(plan.mode, Mode::Command | Mode::Handoff) {
        if plan.argv.is_empty()
            || plan.timeout_seconds == 0
            || plan.timeout_seconds > plan.ttl_seconds
        {
            return Err(bad("Check command arguments and timeout"));
        }
        let mut spec = CommandSpec::new(plan.argv.clone());
        spec.timeout_seconds = plan.timeout_seconds;
        goldenhoop_core::validate_command(&spec).map_err(|_| invalid())?;
    } else if !plan.argv.is_empty() {
        return Err(invalid());
    }
    if (plan.mode == Mode::Verify || plan.mode == Mode::Deliver && !plan.snapshot)
        && plan.inputs.is_empty()
    {
        return Err(bad("Select input files"));
    }
    let mut unique = BTreeSet::new();
    for t in &plan.targets {
        let name = match t {
            Target::Sandbox { sandbox_id } if !sandbox_id.is_nil() => format!("run/{sandbox_id}"),
            Target::Template { environment, .. } if required_name(environment) => {
                format!("template/{environment}")
            }
            _ => return Err(invalid()),
        };
        if !unique.insert(name) {
            return Err(bad("Select each target only once"));
        }
    }
    Ok(())
}

impl Context<'_> {
    pub(super) async fn validate_plan(&self, p: &Plan) -> R<Definition> {
        self.rights(true, true)?;
        if self.bound() && !matches!(p.mode, Mode::Deliver | Mode::Verify) {
            return Err(denied());
        }
        basic(p)?;
        let b = self.root.store()?.budget().await.map_err(vm::fault)?;
        let limits = b.effective(self.actor, "");
        if p.targets.len() as u64 > cap(&limits, Metric::Batch, u64::MAX) {
            return Err(quota());
        }
        let mut files = vec![];
        let mut names = BTreeSet::new();
        for &id in &p.inputs {
            let f = self.entry(id).await?;
            if f.kind == FileKind::Folder || !names.insert(leaf(&f.path).to_lowercase()) {
                return Err(bad("Select distinct file names, not folders"));
            }
            files.push(f)
        }
        for target in &p.targets {
            self.validate_target(target, p, &files).await?
        }
        Ok(Definition {
            plan: p.clone(),
            files,
        })
    }
    async fn definition(&self, run: Uuid) -> R<(Uuid, Option<Uuid>, Definition)> {
        let row = sqlx::query("SELECT actor,plan,spec FROM flow_runs WHERE id=$1 AND space=$2")
            .bind(run.to_string())
            .bind(self.space.to_string())
            .fetch_optional(self.db())
            .await?
            .ok_or_else(gone)?;
        Ok((
            uuid(row.try_get("actor")?)?,
            row.try_get::<Option<String>, _>("plan")?
                .as_deref()
                .map(uuid)
                .transpose()?,
            decode(row.try_get("spec")?)?,
        ))
    }
    pub(super) async fn create_plan(&self, id: Uuid, plan: Plan) -> R<Value> {
        if plan.mode == Mode::Deliver {
            return Err(invalid());
        }
        self.validate_plan(&plan).await?;
        let mut tx = writer(self.db()).await?;
        self.lock_space(&mut tx).await?;
        sqlx::query("INSERT INTO flow_plans(id,space,owner,title,created,spec) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING")
          .bind(id.to_string()).bind(self.space.to_string()).bind(self.actor.to_string()).bind(&plan.name).bind(now()).bind(encode(&plan)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(json!({"plan_id":id,"name":plan.name,"targets":plan.targets.len()}))
    }
    pub(super) async fn run_plan(
        &self,
        id: Uuid,
        plan: Uuid,
        inputs: Option<Vec<Uuid>>,
        assignee: Option<Uuid>,
    ) -> R<Value> {
        let raw: Option<String> =
            sqlx::query_scalar("SELECT spec FROM flow_plans WHERE id=$1 AND space=$2 AND owner=$3")
                .bind(plan.to_string())
                .bind(self.space.to_string())
                .bind(self.actor.to_string())
                .fetch_optional(self.db())
                .await?;
        let mut p: Plan = decode(&raw.ok_or_else(gone)?)?;
        if let Some(files) = inputs {
            p.inputs = files
        }
        if let Some(who) = assignee
            && (self.bound()
                || who == self.actor
                || self.actor == self.space
                || !matches!(p.mode, Mode::Manual | Mode::Verify)
                || p.targets
                    .iter()
                    .any(|t| !matches!(t, Target::Template { .. }))
                || !p.argv.is_empty())
        {
            return Err(bad(
                "Submit only manual or verification tasks in new project environments",
            ));
        }
        self.enqueue(id, p, Some(plan), None, assignee).await
    }

    pub(super) async fn queue(
        &self,
        id: Uuid,
        plan: Plan,
        plan_id: Option<Uuid>,
        previous: Option<Uuid>,
    ) -> R<Value> {
        self.enqueue(id, plan, plan_id, previous, None).await
    }
    async fn enqueue(
        &self,
        id: Uuid,
        plan: Plan,
        plan_id: Option<Uuid>,
        previous: Option<Uuid>,
        assignee: Option<Uuid>,
    ) -> R<Value> {
        if let Ok((owner, _, _)) = self.definition(id).await {
            if owner != self.actor {
                return Err(denied());
            }
            return Ok(json!({"run":id}));
        }
        let def = self.validate_plan(&plan).await?;
        let caps = self.root.store()?.budget().await.map_err(vm::fault)?;
        let mut tx = writer(self.db()).await?;
        self.lock_space(&mut tx).await?;
        if let Some(who) = assignee {
            self.require_tester(&mut tx, who).await?;
        }
        let active: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM flow_steps c JOIN flow_runs r ON r.id=c.run
           WHERE r.actor=$1 AND c.state NOT IN ('passed','failed','cancelled','delivered')",
        )
        .bind(self.actor.to_string())
        .fetch_one(&mut *tx)
        .await?;
        if (active as u64).saturating_add(plan.targets.len() as u64)
            > cap(&caps.effective(self.actor, ""), Metric::Jobs, u64::MAX)
        {
            return Err(quota());
        }
        sqlx::query("INSERT INTO flow_runs(id,space,actor,plan,previous,created,spec,auth,assignee,awaiting,submitted_by) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$3)")
          .bind(id.to_string()).bind(self.space.to_string()).bind(self.actor.to_string()).bind(plan_id.map(|v|v.to_string()))
          .bind(previous.map(|v|v.to_string())).bind(now()).bind(encode(&def)?).bind(encode(&Identity::of(self.user))?).bind(assignee.map(|u|u.to_string())).bind(assignee.is_some())
          .execute(&mut *tx).await?;
        for f in &def.files {
            let n=sqlx::query("INSERT INTO flow_pins(run,file_id) SELECT $1,id FROM flow_files WHERE space=$2 AND id=$3 AND path=$4")
              .bind(id.to_string()).bind(self.space.to_string()).bind(f.id.to_string()).bind(&f.path).execute(&mut *tx).await?;
            if n.rows_affected() != 1 {
                return Err(busy());
            }
        }
        for (index, t) in plan.targets.iter().enumerate() {
            let child = Step::new(Uuid::new_v4(), id, index, t.clone(), &plan.name);
            sqlx::query("INSERT INTO flow_steps(id,run,ordinal,state,revision,due,record) VALUES($1,$2,$3,'queued',0,$4,$5)")
              .bind(child.id.to_string()).bind(id.to_string()).bind(index as i64).bind(now()).bind(encode(&child)?)
              .execute(&mut *tx).await?;
        }
        tx.commit().await?;
        self.hub.engine()?.notify.notify_one();
        Ok(
            json!({"run":id,"queued":if assignee.is_none(){plan.targets.len()}else{0},"awaiting":assignee.is_some(),"assignee":assignee,"plan_id":plan_id}),
        )
    }
    async fn steps(&self, id: Uuid) -> R<Vec<Step>> {
        sqlx::query_scalar::<_, String>(
            "SELECT record FROM flow_steps WHERE run=$1 ORDER BY ordinal",
        )
        .bind(id.to_string())
        .fetch_all(self.db())
        .await?
        .iter()
        .map(|s| decode(s))
        .collect()
    }
    pub(super) async fn retry(&self, id: Uuid, run: Uuid) -> R<Value> {
        let (owner, plan_id, def) = self.definition(run).await?;
        if self.actor != owner && !self.assigned(run).await? {
            return Err(denied());
        }
        let mut plan = def.plan;
        plan.targets = self
            .steps(run)
            .await?
            .into_iter()
            .filter(|s| s.state == Stage::Failed)
            .map(|s| s.target)
            .collect();
        if plan.targets.is_empty() {
            return Err(bad("No completed failures to retry"));
        }
        self.queue(id, plan, plan_id, Some(run)).await
    }

    pub(super) async fn decide(
        &self,
        id: Uuid,
        run: Uuid,
        step: Option<Uuid>,
        decision: Decision,
        note: String,
    ) -> R<Value> {
        self.rights(true, true)?;
        let author = self.definition(run).await?.0;
        let delegate = author != self.actor;
        if delegate
            && (!matches!(decision, Decision::Pass | Decision::Fail) || !self.assigned(run).await?)
        {
            return Err(denied());
        }
        if (step.is_none() && decision != Decision::Cancel)
            || note.len() > 2048
            || note.contains('\0')
        {
            return Err(invalid());
        }
        let mut tx = writer(self.db()).await?;
        self.lock_space(&mut tx).await?;
        let latest: Option<(Option<String>, Option<i64>)> = sqlx::query_as(
            "SELECT assignee,accepted FROM flow_runs WHERE space=$1 AND id=$2 FOR UPDATE",
        )
        .bind(self.space.to_string())
        .bind(run.to_string())
        .fetch_optional(&mut *tx)
        .await?;
        let (assignee, accepted) = latest.ok_or_else(gone)?;
        if delegate && (assignee != Some(self.actor.to_string()) || accepted.is_none()) {
            return Err(denied());
        }
        if !delegate
            && matches!(decision, Decision::Pass | Decision::Fail)
            && assignee.is_some_and(|a| a != self.actor.to_string())
        {
            return Err(Fault::conflict(
                "Another member is responsible for this test",
            ));
        }
        let current: Vec<String> = sqlx::query_scalar(
            "SELECT record FROM flow_steps WHERE run=$1 ORDER BY ordinal FOR UPDATE",
        )
        .bind(run.to_string())
        .fetch_all(&mut *tx)
        .await?;
        if decision == Decision::Cancel {
            sqlx::query("UPDATE flow_runs SET awaiting=false WHERE id=$1 AND awaiting")
                .bind(run.to_string())
                .execute(&mut *tx)
                .await?;
        }
        let mut selected = 0;
        for item in current {
            let s: Step = decode(&item)?;
            if step.is_some_and(|requested| requested != s.id) {
                continue;
            }
            let prior: Option<String> =
                sqlx::query_scalar("SELECT id FROM flow_controls WHERE step=$1 AND id=$2")
                    .bind(s.id.to_string())
                    .bind(id.to_string())
                    .fetch_optional(&mut *tx)
                    .await?;
            if prior.is_some() {
                selected += 1;
                continue;
            }
            if !s.control_ok(decision) {
                continue;
            }
            let c = Control {
                id,
                decision,
                note: note.clone(),
            };
            let inserted=sqlx::query("INSERT INTO flow_controls(id,step,created,command) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
             .bind(id.to_string()).bind(s.id.to_string()).bind(now()).bind(encode(&c)?).execute(&mut *tx).await?;
            if inserted.rows_affected() != 1 {
                return Err(busy());
            }
            sqlx::query("UPDATE flow_steps SET due=$1 WHERE id=$2")
                .bind(now())
                .bind(s.id.to_string())
                .execute(&mut *tx)
                .await?;
            selected += 1;
        }
        if selected == 0 {
            return Err(busy());
        }
        tx.commit().await?;
        self.hub.engine()?.notify.notify_one();
        Ok(json!({"run":run,"accepted":selected}))
    }
    pub(super) async fn report(&self, id: Uuid, compare: Option<Uuid>) -> R<Value> {
        let (owner, plan, def) = self.definition(id).await?;
        let rows = self.steps(id).await?;
        let (assignee,accepted,assignment_revision,submitter,awaiting):(Option<String>,Option<i64>,i64,String,bool)=sqlx::query_as("SELECT assignee,accepted,assignment_revision,coalesce(submitted_by,actor),awaiting FROM flow_runs WHERE id=$1 AND space=$2")
            .bind(id.to_string()).bind(self.space.to_string()).fetch_one(self.db()).await?;
        let delegate = self.assigned(id).await?;
        let mut diff = vec![];
        if let Some(other) = compare {
            self.definition(other).await?;
            let previous = self.steps(other).await?;
            for s in &rows {
                let before = previous.iter().find(|r| r.target == s.target);
                diff.push(json!({"step":s.id,"target":s.target,"previous":before.map(|r|r.state),
                  "current":s.state,"changed":before.is_none_or(|r|r.state!=s.state),"previous_exit":before.and_then(|r|r.exit_code),"exit_code":s.exit_code}))
            }
        }
        let terminal = rows.iter().all(|s| s.state.terminal());
        let count = |phase: Stage| rows.iter().filter(|s| s.state == phase).count();
        Ok(
            json!({"run":id,"name":def.plan.name,"mode":def.plan.mode,"owner":owner,"mine":owner==self.actor,"assignee":assignee,"submitted_by":submitter,"awaiting":awaiting,"accepted":accepted,"assignment_revision":assignment_revision,"delegate":delegate,
            "plan_id":plan,"inputs":def.files,"output_paths":def.plan.outputs,"steps":rows,"terminal":terminal,"diff":diff,
            "passed":count(Stage::Passed),"failed":count(Stage::Failed),"cancelled":count(Stage::Cancelled),
            "delivered":count(Stage::Delivered),"held":count(Stage::Held),"manual":count(Stage::Manual),
            "queued":count(Stage::Queued),"total":rows.len()}),
        )
    }
    pub(super) async fn run_index(&self) -> R<(Vec<Value>, Vec<Value>)> {
        let mut plans = vec![];
        for r in sqlx::query("SELECT id,title,created,spec FROM flow_plans WHERE space=$1 AND owner=$2 ORDER BY created DESC")
             .bind(self.space.to_string()).bind(self.actor.to_string()).fetch_all(self.db()).await?{
            let spec:Plan=decode(r.try_get("spec")?)?;
            plans.push(json!({"id":r.try_get::<String,_>("id")?,"name":r.try_get::<String,_>("title")?,
                "created_at":r.try_get::<i64,_>("created")?,"plan":spec}))
        }
        let rows=sqlx::query("SELECT r.id,r.actor,r.created,r.plan,r.previous,r.assignee,r.accepted,r.assignment_revision,coalesce(r.submitted_by,r.actor) AS submitter,r.awaiting,r.spec::jsonb->'plan'->>'name' AS name,
              r.spec::jsonb->'plan'->>'mode' AS mode,s.state,count(*) AS amount,
              min(nullif(left(s.record::jsonb->>'reason',512),'')) FILTER (WHERE s.state='failed') AS failure FROM flow_runs r JOIN flow_steps s ON s.run=r.id
              WHERE r.space=$1 GROUP BY r.id,s.state ORDER BY r.created DESC,r.id,s.state")
            .bind(self.space.to_string()).fetch_all(self.db()).await?;
        let mut jobs: Vec<Value> = vec![];
        for r in rows {
            let id: String = r.try_get("id")?;
            if jobs.last().is_none_or(|j| j["id"] != id) {
                jobs.push(json!({"id":id,"created_at":r.try_get::<i64,_>("created")?,"name":r.try_get::<String,_>("name")?,
                    "mine":r.try_get::<String,_>("actor")?==self.actor.to_string(),
                    "actor":r.try_get::<String,_>("actor")?,"submitted_by":r.try_get::<String,_>("submitter")?,"awaiting":r.try_get::<bool,_>("awaiting")?,"assignee":r.try_get::<Option<String>,_>("assignee")?,
                    "accepted":r.try_get::<Option<i64>,_>("accepted")?,"assignment_revision":r.try_get::<i64,_>("assignment_revision")?,
                    "mode":r.try_get::<String,_>("mode")?,
                    "plan_id":r.try_get::<Option<String>,_>("plan")?,"previous":r.try_get::<Option<String>,_>("previous")?,
                    "counts":{},"total":0,"terminal":true}))
            }
            let s: String = r.try_get("state")?;
            let n: i64 = r.try_get("amount")?;
            let item = jobs.last_mut().ok_or_else(internal)?;
            item["counts"][&s] = json!(n);
            if s == "failed" {
                item["failure_reason"] = json!(r.try_get::<Option<String>, _>("failure")?);
            }
            item["total"] = json!(item["total"].as_i64().unwrap_or(0) + n);
            if !matches!(s.as_str(), "passed" | "failed" | "cancelled" | "delivered") {
                item["terminal"] = json!(false)
            }
        }
        Ok((plans, jobs))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_manual_transfer_and_exec_semantics() {
        let mut p = Plan {
            mode: Mode::Manual,
            name: "compat".into(),
            targets: vec![Target::Sandbox {
                sandbox_id: Uuid::new_v4(),
            }],
            ..Default::default()
        };
        assert!(basic(&p).is_ok());
        p.mode = Mode::Verify;
        assert!(basic(&p).is_err());
        p.inputs.push(Uuid::new_v4());
        assert!(basic(&p).is_ok());
        p.argv.push("true".into());
        assert!(basic(&p).is_err());
        p.mode = Mode::Command;
        assert!(basic(&p).is_ok());
        p.targets.push(p.targets[0].clone());
        assert!(basic(&p).is_err());
    }
}
