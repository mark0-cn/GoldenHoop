//! A verdict is delegated, never the launcher credential. A re-run must
//! pass ordinary target admission as the member starting the new run.
use super::*;
impl Context<'_> {
    pub(in crate::plane::development::workflow) async fn require_tester(
        &self,
        tx: &mut Tx<'_>,
        who: Uuid,
    ) -> R<()> {
        let capable:bool=sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM flow_spaces s LEFT JOIN flow_members m ON s.id=m.space AND m.subject=$2
             LEFT JOIN flow_team_policy p ON p.space=m.space AND p.role=coalesce(m.team_role,m.role)
             WHERE s.id=$1 AND s.id<>s.owner AND s.lifecycle='active' AND (s.owner=$2 OR (m.role='editor' AND coalesce(p.process_tests,true))))")
            .bind(self.space.to_string()).bind(who.to_string()).fetch_one(&mut **tx).await?;
        if !capable || !self.people().await?.get(&who).is_some_and(|p| p.1) {
            return Err(denied());
        }
        Ok(())
    }
    pub(super) async fn assign(
        &self,
        tx: &mut Tx<'_>,
        a: &Access,
        id: Uuid,
        who: Uuid,
        revision: i64,
        claim: bool,
    ) -> R<Value> {
        self.rights(true, true)?;
        let sid = self.space.to_string();
        let row=sqlx::query("SELECT actor,assignee,accepted,assignment_revision,awaiting,spec FROM flow_runs WHERE id=$1 AND space=$2 FOR UPDATE")
            .bind(id.to_string()).bind(&sid).fetch_optional(&mut **tx).await?.ok_or_else(gone)?;
        let author = uuid(row.try_get("actor")?)?;
        let previous = row.try_get::<Option<String>, _>("assignee")?;
        let current = previous.as_deref() == Some(&self.actor.to_string());
        if row.try_get::<i64, _>("assignment_revision")? != revision {
            return Err(busy());
        }
        if claim {
            if who != self.actor
                || previous.is_some() && !current
                || row.try_get::<Option<i64>, _>("accepted")?.is_some()
            {
                return Err(denied());
            }
        } else if !a.manage() && author != self.actor && !current {
            return Err(denied());
        }
        self.require_tester(tx, who).await?;
        let pending:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM flow_steps WHERE run=$1 AND state NOT IN ('passed','failed','cancelled','delivered'))
          AND NOT EXISTS(SELECT 1 FROM flow_controls c JOIN flow_steps s ON s.id=c.step WHERE s.run=$1 AND c.done IS NULL)")
            .bind(id.to_string()).fetch_one(&mut **tx).await?;
        if !pending {
            return Err(busy());
        }
        if claim && row.try_get::<bool, _>("awaiting")? {
            // A request to test is not a capability. The recipient sees the
            // pinned plan and must pass admission again as themselves.
            let def: runs::Definition = decode(row.try_get("spec")?)?;
            if !matches!(def.plan.mode, Mode::Manual | Mode::Verify)
                || !def.plan.argv.is_empty()
                || def
                    .plan
                    .targets
                    .iter()
                    .any(|t| !matches!(t, Target::Template { .. }))
            {
                return Err(denied());
            }
            let checked = self.validate_plan(&def.plan).await?;
            if checked
                .files
                .iter()
                .map(|f| (&f.id, &f.sha256))
                .ne(def.files.iter().map(|f| (&f.id, &f.sha256)))
            {
                return Err(busy());
            }
            let active:i64=sqlx::query_scalar("SELECT count(*) FROM flow_steps c JOIN flow_runs r ON r.id=c.run WHERE r.actor=$1 AND r.id<>$2 AND c.state NOT IN ('passed','failed','cancelled','delivered')")
                .bind(self.actor.to_string()).bind(id.to_string()).fetch_one(&mut **tx).await?;
            let caps = self.root.store()?.budget().await.map_err(vm::fault)?;
            if (active as u64).saturating_add(def.plan.targets.len() as u64)
                > cap(&caps.effective(self.actor, ""), Metric::Jobs, u64::MAX)
            {
                return Err(quota());
            }
            // Time spent waiting for a person to pick up an offer does not
            // consume the subsequent allocation and execution budget.
            let stamp = now();
            let n=sqlx::query("UPDATE flow_steps SET record=jsonb_set(record::jsonb,'{created_at}',to_jsonb($2::bigint))::text WHERE run=$1 AND state='queued' AND claim IS NULL")
              .bind(id.to_string()).bind(stamp).execute(&mut **tx).await?.rows_affected();
            if n != def.plan.targets.len() as u64 {
                return Err(busy());
            }
            sqlx::query("UPDATE flow_runs SET actor=$2,auth=$3,awaiting=false WHERE id=$1")
                .bind(id.to_string())
                .bind(self.actor.to_string())
                .bind(encode(&Identity::of(self.user))?)
                .execute(&mut **tx)
                .await?;
        }
        let accepted = claim.then_some(now());
        sqlx::query("UPDATE flow_runs SET assignee=$2,accepted=$3,assignment_revision=assignment_revision+1 WHERE id=$1")
            .bind(id.to_string()).bind(who.to_string()).bind(accepted).execute(&mut **tx).await?;
        Ok(json!({"run":id,"assignee":who,"accepted":accepted,"assignment_revision":revision+1}))
    }
    pub(in crate::plane::development::workflow) async fn assigned(&self, run: Uuid) -> R<bool> {
        if self.actor == self.space || self.bound() {
            return Ok(false);
        }
        let mine:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM flow_runs WHERE id=$1 AND space=$2 AND assignee=$3 AND accepted IS NOT NULL)")
            .bind(run.to_string()).bind(self.space.to_string()).bind(self.actor.to_string()).fetch_one(self.db()).await?;
        Ok(mine && self.abilities().await?.process_tests)
    }
}
