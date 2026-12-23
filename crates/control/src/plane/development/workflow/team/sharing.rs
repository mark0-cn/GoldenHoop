//! Share one revision or one desktop generation. Membership in a project
//! never delegates an owner's login, keyboard or guest access.
use super::*;
use goldenhoop_protocol::qemu;

pub(super) struct Offer {
    pub id: Uuid,
    pub kind: String,
    pub object: Uuid,
    pub version: i64,
    pub recipient: Uuid,
    pub hours: u32,
}
impl Context<'_> {
    pub(in crate::plane::development::workflow) async fn restrict_external(
        &self,
        tx: &mut Tx<'_>,
    ) -> R<()> {
        for sql in [
            "UPDATE flow_object_shares s SET revoked=$2 WHERE space=$1 AND revoked IS NULL
                AND NOT EXISTS(SELECT 1 FROM flow_members m WHERE m.space=$1 AND m.subject=s.recipient)
                AND recipient<>(SELECT owner FROM flow_spaces WHERE id=$1)",
            "UPDATE flow_file_shares s SET revoked=$2 WHERE file_id IN (SELECT id FROM flow_files WHERE space=$1) AND revoked IS NULL
                AND NOT EXISTS(SELECT 1 FROM flow_members m WHERE m.space=$1 AND m.subject=s.recipient)
                AND recipient<>(SELECT owner FROM flow_spaces WHERE id=$1)"
        ]{sqlx::query(sql).bind(self.space.to_string()).bind(now()).execute(&mut **tx).await?;}
        Ok(())
    }
    pub(in crate::plane::development::workflow) async fn allowed_recipient(
        &self,
        tx: &mut Tx<'_>,
        recipient: Uuid,
    ) -> R<bool> {
        if self.space == self.actor {
            return Ok(true);
        }
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM flow_spaces s WHERE id=$1 AND lifecycle='active'
             AND (external_sharing OR owner=$2 OR EXISTS (SELECT 1 FROM flow_members m WHERE m.space=s.id AND m.subject=$2)))")
            .bind(self.space.to_string()).bind(recipient.to_string()).fetch_one(&mut **tx).await?)
    }
    pub(in crate::plane::development::workflow) async fn approved_share(
        &self,
        file: Option<Uuid>,
    ) -> R<bool> {
        if self.abilities().await?.share_files {
            return Ok(true);
        }
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM flow_team_requests WHERE space=$1 AND actor=$2
            AND purpose='share' AND phase='approved' AND ($3='' OR object=$3))",
        )
        .bind(self.space.to_string())
        .bind(self.actor.to_string())
        .bind(file.map(|id| id.to_string()).unwrap_or_default())
        .fetch_one(self.db())
        .await?)
    }
    pub(super) async fn share_asset(&self, tx: &mut Tx<'_>, a: &Access, item: Offer) -> R<Value> {
        let Offer {
            id,
            kind,
            object,
            version,
            recipient,
            hours,
        } = item;
        if recipient == self.actor
            || !(1..=720).contains(&hours)
            || !self.allowed_recipient(tx, recipient).await?
            || !self.people().await?.contains_key(&recipient)
            || a.role == "reader"
        {
            return Err(denied());
        }
        let sid = self.space.to_string();
        match kind.as_str() {
            "template" => {
                if !self.abilities().await?.share_files {
                    return Err(denied());
                }
                let _:String=sqlx::query_scalar("SELECT id FROM flow_project_presets WHERE space=$1 AND id=$2 AND version=$3 AND state='published'")
                    .bind(&sid).bind(object.to_string()).bind(version).fetch_optional(&mut **tx).await?.ok_or_else(gone)?;
            }
            "report" => {
                if !self.abilities().await?.share_files {
                    return Err(denied());
                }
                let complete:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM flow_runs WHERE space=$1 AND id=$2)
                  AND NOT EXISTS(SELECT 1 FROM flow_steps WHERE run=$2 AND state NOT IN ('passed','failed','cancelled','delivered'))")
                    .bind(&sid).bind(object.to_string()).fetch_one(&mut **tx).await?;
                if !complete || version != 1 {
                    return Err(busy());
                }
            }
            "desktop" => {
                self.rights(true, true)?;
                if hours > 8 || version <= 0 {
                    return Err(invalid());
                }
                let w = self.hub.read(self.actor, object).await?;
                if w.space.unwrap_or(self.actor) != self.space
                    || w.generation != version as u64
                    || w.sandbox.is_none()
                    || !w.ready
                    || !w.settings.vm()
                    || w.settings.display.is_none()
                {
                    return Err(busy());
                }
                let image = self
                    .user
                    .workspace_image(self.hub, &w.settings, w.space)
                    .await?;
                if image.profile() != qemu::CONSOLE {
                    return Err(invalid());
                }
                if image.admin_only
                    && (recipient != self.root.id || w.space.is_some())
                    && self
                        .root
                        .store()?
                        .project_disk_grant(
                            w.space,
                            image.id,
                            image.sha256.as_deref().ok_or_else(missing)?,
                            recipient,
                        )
                        .await
                        .map_err(vm::fault)?
                        .is_none()
                {
                    return Err(denied());
                }
            }
            _ => return Err(invalid()),
        }
        let expires = now() + i64::from(hours) * 3_600_000;
        sqlx::query("INSERT INTO flow_object_shares(id,space,sender,recipient,kind,object,version,created,expires)
            VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)")
            .bind(id.to_string()).bind(&sid).bind(self.actor.to_string()).bind(recipient.to_string()).bind(&kind)
            .bind(object.to_string()).bind(version).bind(now()).bind(expires).execute(&mut **tx).await?;
        Ok(json!({"share":id,"kind":kind,"expires":expires}))
    }
    pub(super) async fn revoke_asset(&self, tx: &mut Tx<'_>, a: &Access, id: Uuid) -> R<Value> {
        let count=sqlx::query("UPDATE flow_object_shares SET revoked=coalesce(revoked,$2) WHERE id=$1 AND space=$3 AND (sender=$4 OR $5=1)")
            .bind(id.to_string()).bind(now()).bind(self.space.to_string()).bind(self.actor.to_string()).bind(i32::from(a.manage()))
            .execute(&mut **tx).await?.rows_affected();
        if count != 1 {
            return Err(gone());
        }
        Ok(json!({"revoked":id}))
    }
    pub(in crate::plane::development::workflow) async fn assets(&self) -> R<Vec<Value>> {
        let rows=sqlx::query("SELECT x.id,x.kind,x.sender,x.recipient,x.version,x.expires,
           CASE WHEN x.kind='template' THEN t.title WHEN x.kind='report' THEN r.spec::jsonb->'plan'->>'name' ELSE w.name END AS label
           FROM flow_object_shares x JOIN flow_spaces s ON s.id=x.space AND s.lifecycle='active'
           LEFT JOIN flow_project_presets t ON t.id=x.object AND t.version=x.version AND t.space=x.space AND t.state='published'
           LEFT JOIN flow_runs r ON r.id=x.object AND r.space=x.space
           LEFT JOIN workspaces w ON w.id=x.object AND w.owner=x.sender AND w.sandbox IS NOT NULL AND w.record::jsonb->>'generation'=x.version::text
           WHERE x.revoked IS NULL AND x.expires>$1 AND ((x.recipient=$2 AND $2=$3) OR (x.sender=$2 AND x.space=$3)) ORDER BY x.created DESC")
           .bind(now()).bind(self.actor.to_string()).bind(self.space.to_string()).fetch_all(self.db()).await?;
        if rows.is_empty() {
            return Ok(vec![]);
        }
        let people = self.people().await?;
        let mut items = vec![];
        for row in rows {
            let Some(title) = row.try_get::<Option<String>, _>("label")? else {
                continue;
            };
            let sender = uuid(row.try_get("sender")?)?;
            let recipient = uuid(row.try_get("recipient")?)?;
            let sent = self.actor == sender;
            let peer = if sent { recipient } else { sender };
            items.push(json!({"id":row.try_get::<String,_>("id")?,"kind":row.try_get::<String,_>("kind")?,
                "version":row.try_get::<i64,_>("version")?,"expires":row.try_get::<i64,_>("expires")?,
                "title":title,"sent":sent,"peer":people.get(&peer).map(|p|&p.0)}));
        }
        Ok(items)
    }
    pub(in crate::plane::development::workflow) async fn received(&self, id: Uuid) -> R<Response> {
        if self.space != self.actor || !self.human() {
            return Err(denied());
        }
        let row=sqlx::query("SELECT x.* FROM flow_object_shares x JOIN flow_spaces s ON s.id=x.space AND s.lifecycle='active'
            WHERE x.id=$1 AND x.recipient=$2 AND x.revoked IS NULL AND x.expires>$3 AND
              (s.owner=x.sender OR EXISTS(SELECT 1 FROM flow_members m WHERE m.space=x.space AND m.subject=x.sender AND m.role='editor'))")
            .bind(id.to_string()).bind(self.actor.to_string()).bind(now()).fetch_optional(self.db()).await?.ok_or_else(gone)?;
        let sid: String = row.try_get("space")?;
        let sender = uuid(row.try_get("sender")?)?;
        let object: String = row.try_get("object")?;
        let version: i64 = row.try_get("version")?;
        if !self.people().await?.get(&sender).is_some_and(|p| p.1) {
            return Err(gone());
        }
        let mut response = match row.try_get::<&str, _>("kind")? {
            "template" => {
                let raw:String=sqlx::query_scalar("SELECT spec FROM flow_project_presets WHERE space=$1 AND id=$2 AND version=$3 AND state='published'")
                    .bind(&sid).bind(&object).bind(version).fetch_optional(self.db()).await?.ok_or_else(gone)?;
                Json(json!({"kind":"template","version":version,"definition":decode::<LaunchSandbox>(&raw)?})).into_response()
            }
            "report" => {
                let steps: Vec<String> = sqlx::query_scalar(
                    "SELECT s.record FROM flow_steps s JOIN flow_runs r ON r.id=s.run
                    WHERE r.space=$1 AND r.id=$2 ORDER BY s.ordinal",
                )
                .bind(&sid)
                .bind(&object)
                .fetch_all(self.db())
                .await?;
                let mut items = vec![];
                for raw in steps {
                    let s: runs::Step = decode(&raw)?;
                    items.push(json!({"name":s.name,"state":s.state,"verdict":s.verdict,"exit_code":s.exit_code}))
                }
                if items.is_empty() {
                    return Err(gone());
                }
                Json(json!({"kind":"report","items":items})).into_response()
            }
            "desktop" => {
                let _permit = self
                    .hub
                    .engine()?
                    .inbound
                    .try_acquire()
                    .map_err(|_| busy())?;
                let wid = uuid(&object)?;
                let w = self.hub.read(sender, wid).await?;
                if w.space.unwrap_or(sender).to_string() != sid
                    || w.generation != version as u64
                    || !w.ready
                {
                    return Err(gone());
                }
                let runtime = self
                    .root
                    .store()?
                    .sandbox(w.sandbox.ok_or_else(gone)?)
                    .await
                    .map_err(vm::fault)?;
                if runtime.sandbox.state != SandboxState::Running
                    || runtime.sandbox.expires_at <= Utc::now()
                {
                    return Err(gone());
                }
                let registry = self.hub.qemu.as_ref().ok_or_else(offline)?;
                let image = self.hub.approved_vm(&w.settings, true)?;
                if image.profile() != qemu::CONSOLE
                    || image.reference().map_err(vm::fault)? != runtime.sandbox.image
                {
                    return Err(denied());
                }
                for actor in [sender, self.actor] {
                    if image.admin_only
                        && (actor != self.root.id || w.space.is_some())
                        && self
                            .root
                            .store()?
                            .project_disk_grant(
                                w.space,
                                image.id,
                                image.sha256.as_deref().ok_or_else(gone)?,
                                actor,
                            )
                            .await
                            .map_err(vm::fault)?
                            .is_none()
                    {
                        return Err(denied());
                    }
                }
                let handle = runtime.handle.as_ref().ok_or_else(gone)?;
                let target = registry.desktop_target(handle).await.map_err(vm::fault)?;
                let data = registry
                    .workflow_frame(target, handle)
                    .await
                    .map_err(vm::fault)?;
                let ok:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM flow_object_shares x JOIN workspaces w ON w.id=x.object AND w.owner=x.sender
                    WHERE x.id=$1 AND x.recipient=$2 AND x.revoked IS NULL AND x.expires>$3 AND w.sandbox=$4 AND w.record::jsonb->>'generation'=x.version::text)")
                    .bind(id.to_string()).bind(self.actor.to_string()).bind(now()).bind(handle.sandbox_id.to_string()).fetch_one(self.db()).await?;
                if !ok {
                    return Err(gone());
                }
                ([(header::CONTENT_TYPE, "image/png")], data).into_response()
            }
            _ => return Err(gone()),
        };
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
        Ok(response)
    }
}
