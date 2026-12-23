//! A CI trigger can supply input files and run one immutable, reviewed
//! offline plan. It cannot enumerate project data, edit commands, sign in
//! to the console, control a desktop or obtain another integration's output.
use super::*;
use subtle::ConstantTimeEq;

fn credential(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ghwf_")
}
pub(in crate::plane) fn is_integration(req: &Request<Body>) -> bool {
    credential(req.headers()).is_some()
}

pub(super) struct Ticket {
    pub id: Uuid,
    pub space: Uuid,
    plan: Uuid,
}
fn unauthorized() -> Fault {
    Fault(
        StatusCode::UNAUTHORIZED,
        "Invalid or expired workflow trigger",
    )
}
pub(super) async fn authenticate(hub: &Hub, headers: &HeaderMap) -> R<Option<Ticket>> {
    let Some(value) = credential(headers) else {
        return Ok(None);
    };
    let (id, nonce) = value.split_once('.').ok_or_else(unauthorized)?;
    let id = uuid(id).map_err(|_| unauthorized())?;
    if nonce.len() != 64 || !nonce.bytes().all(|v| v.is_ascii_hexdigit()) {
        return Err(unauthorized());
    }
    let row=sqlx::query("SELECT i.space,i.plan,i.verifier FROM flow_integrations i JOIN flow_spaces s ON s.id=i.space AND s.lifecycle='active' WHERE i.id=$1 AND i.revoked IS NULL AND i.expires>$2")
       .bind(id.to_string()).bind(now()).fetch_optional(&hub.db).await?.ok_or_else(unauthorized)?;
    let check: String = row.try_get("verifier")?;
    if !bool::from(check.as_bytes().ct_eq(digest(value.as_bytes()).as_bytes())) {
        return Err(unauthorized());
    }
    Ok(Some(Ticket {
        id,
        space: uuid(row.try_get("space")?)?,
        plan: uuid(row.try_get("plan")?)?,
    }))
}
pub(super) async fn verify_lease(hub: &Hub, run: Uuid) -> R<()> {
    let inactive:Option<String>=sqlx::query_scalar("SELECT r.request FROM flow_integration_receipts r JOIN flow_integrations i ON r.integration=i.id
       WHERE r.request=$1 AND (i.revoked IS NOT NULL OR i.expires<=$2)")
        .bind(run.to_string()).bind(now()).fetch_optional(&hub.db).await?;
    if inactive.is_some() {
        return Err(unauthorized());
    }
    Ok(())
}
impl Ticket {
    pub(super) async fn home(&self, c: &Context<'_>) -> R<Value> {
        Ok(
            json!({"personal":self.space,"spaces":[{"id":self.space,"role":"trigger","name":"CI"}],
          "integration":self.id,"plan_id":self.plan,"chunk_bytes":CHUNK_BYTES,"max_file_bytes":c.max_file().await?}),
        )
    }
    pub(super) async fn require(&self, c: &Context<'_>, id: Uuid, kind: &str) -> R<()> {
        let row:Option<String>=sqlx::query_scalar("SELECT request FROM flow_integration_receipts WHERE integration=$1 AND request=$2 AND kind=$3")
            .bind(self.id.to_string()).bind(id.to_string()).bind(kind).fetch_optional(c.db()).await?;
        if row.is_none() {
            return Err(denied());
        }
        Ok(())
    }
    pub(super) async fn file(&self, c: &Context<'_>, id: Uuid) -> R<()> {
        if self.require(c, id, "upload").await.is_ok() {
            return Ok(());
        }
        let f = c.entry(id).await?;
        self.require(c, f.run.ok_or_else(denied)?, "run").await
    }
    pub(super) async fn validate(&self, c: &Context<'_>, cmd: &mut Cmd) -> R<()> {
        match cmd {
            Cmd::UploadStart { spec } if valid_path(&spec.path) && !spec.path.contains('/') => {
                spec.path = format!("ci/{}/{}", self.id, spec.path);
                Ok(())
            }
            Cmd::UploadFinish { upload } => self.require(c, *upload, "upload").await,
            Cmd::TestRun { plan_id, inputs } if *plan_id == self.plan => {
                if let Some(ids) = inputs {
                    for file in ids {
                        self.require(c, *file, "upload").await?;
                    }
                }
                Ok(())
            }
            Cmd::TestRetryFailed { run } => self.require(c, *run, "run").await,
            Cmd::TestResults { run, compare } => {
                self.require(c, *run, "run").await?;
                if let Some(id) = compare {
                    self.require(c, *id, "run").await?
                }
                Ok(())
            }
            _ => Err(denied()),
        }
    }
    pub(super) async fn reserve(&self, c: &Context<'_>, id: Uuid, cmd: &Cmd) -> R<()> {
        let kind = match cmd {
            Cmd::UploadStart { .. } => "upload",
            Cmd::TestRun { .. } | Cmd::TestRetryFailed { .. } => "run",
            Cmd::UploadFinish { .. } => return Ok(()),
            _ => return Err(denied()),
        };
        sqlx::query("INSERT INTO flow_integration_receipts(request,integration,kind) VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
           .bind(id.to_string()).bind(self.id.to_string()).bind(kind).execute(c.db()).await?;
        self.require(c, id, kind).await?;
        c.event("ci_request", Some(id), &self.id.to_string()).await
    }
}
impl Context<'_> {
    pub(super) async fn issue_integration(
        &self,
        id: Uuid,
        plan_id: Uuid,
        name: String,
        hours: u32,
    ) -> R<Value> {
        if self.user.caller.is_some()
            || self.space == self.actor
            || self.role().await? != Role::Owner
        {
            return Err(denied());
        }
        if !required_name(&name) || !(1..=8760).contains(&hours) {
            return Err(invalid());
        }
        let raw: Option<String> =
            sqlx::query_scalar("SELECT spec FROM flow_plans WHERE id=$1 AND space=$2 AND owner=$3")
                .bind(plan_id.to_string())
                .bind(self.space.to_string())
                .bind(self.actor.to_string())
                .fetch_optional(self.db())
                .await?;
        let plan: Plan = decode(&raw.ok_or_else(gone)?)?;
        if !matches!(plan.mode, Mode::Verify | Mode::Command)
            || !plan.release_success
            || plan.targets.iter().any(|t| {
                !matches!(
                    t,
                    Target::Template {
                        network: Network::Offline,
                        ..
                    }
                )
            })
        {
            return Err(bad(
                "CI requires an offline, auto-releasing test plan with new environments",
            ));
        }
        for target in &plan.targets {
            if let Target::Template { environment, .. } = target
                && goldenhoop_protocol::qemu::version(environment).is_some()
            {
                let image = self
                    .hub
                    .qemu
                    .as_ref()
                    .ok_or_else(gone)?
                    .selected(environment, true)
                    .map_err(vm::fault)?;
                if image.admin_only && (plan.mode != Mode::Verify || !plan.outputs.is_empty()) {
                    return Err(denied());
                }
            }
        }
        let value = Zeroizing::new(format!(
            "{}.{}{}",
            id,
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        ));
        let expires = now() + i64::from(hours) * 3_600_000;
        let n=sqlx::query("INSERT INTO flow_integrations(id,space,plan,name,verifier,expires) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING")
         .bind(id.to_string()).bind(self.space.to_string()).bind(plan_id.to_string()).bind(&name).bind(digest(value.as_bytes())).bind(expires)
         .execute(self.db()).await?;
        if n.rows_affected() != 1 {
            return Err(Fault::conflict("This trigger secret was already issued"));
        }
        Ok(
            json!({"integration":id,"expires_at":expires,"token":format!("ghwf_{}",value.as_str()),"plan_id":plan_id}),
        )
    }
    pub(super) async fn revoke_integration(&self, id: Uuid) -> R<Value> {
        if self.user.caller.is_some() || self.role().await? != Role::Owner {
            return Err(denied());
        }
        let n = sqlx::query(
            "UPDATE flow_integrations SET revoked=COALESCE(revoked,$1) WHERE id=$2 AND space=$3",
        )
        .bind(now())
        .bind(id.to_string())
        .bind(self.space.to_string())
        .execute(self.db())
        .await?;
        if n.rows_affected() != 1 {
            return Err(gone());
        }
        Ok(json!({"revoked":id}))
    }
    pub(super) async fn integrations(&self) -> R<Vec<Value>> {
        if self.user.caller.is_some() || self.space == self.actor {
            return Ok(vec![]);
        }
        let rows=sqlx::query("SELECT id,plan,name,expires FROM flow_integrations WHERE space=$1 AND expires>$2 AND revoked IS NULL ORDER BY expires")
           .bind(self.space.to_string()).bind(now()).fetch_all(self.db()).await?;
        rows.into_iter().map(|r|Ok(json!({"id":r.try_get::<String,_>(0)?,"plan_id":r.try_get::<String,_>(1)?,"name":r.try_get::<String,_>(2)?,"expires_at":r.try_get::<i64,_>(3)?}))).collect()
    }
}
