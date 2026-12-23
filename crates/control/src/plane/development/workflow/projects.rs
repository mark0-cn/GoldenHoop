//! Membership is explicit and scoped to stored data. It never transfers VM
//! ownership, contact credentials, private image grants or shell access.
use super::*;

impl Context<'_> {
    pub(super) async fn ensure_private(&self) -> R<()> {
        let mut tx = writer(self.db()).await?;
        sqlx::query("INSERT INTO flow_spaces(id,owner,title,created) VALUES($1,$1,'',$2) ON CONFLICT DO NOTHING")
          .bind(self.actor.to_string()).bind(now()).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub(super) async fn role(&self) -> R<Role> {
        let row=sqlx::query("SELECT s.owner,m.role,s.lifecycle FROM flow_spaces s LEFT JOIN flow_members m ON s.id=m.space AND m.subject=$1 WHERE s.id=$2 AND s.lifecycle IN ('active','archived')")
          .bind(self.actor.to_string()).bind(self.space.to_string()).fetch_optional(self.db()).await?.ok_or_else(gone)?;
        if row.try_get::<&str, _>("lifecycle")? == "archived" {
            if row.try_get::<String, _>("owner")? != self.actor.to_string()
                && row.try_get::<Option<String>, _>("role")?.is_none()
            {
                return Err(gone());
            }
            return Ok(Role::Reader);
        }
        if row.try_get::<String, _>("owner")? == self.actor.to_string() {
            return Ok(Role::Owner);
        }
        match row.try_get::<Option<String>, _>("role")?.as_deref() {
            Some("editor") => Ok(Role::Editor),
            Some("reader") => Ok(Role::Reader),
            _ => Err(gone()),
        }
    }
    pub(super) fn write(&self, role: Role) -> R<()> {
        self.rights(true, false)?;
        if role == Role::Reader {
            return Err(denied());
        }
        Ok(())
    }
    async fn manager(&self) -> R<()> {
        if self.role().await? != Role::Owner || self.space == self.actor || self.bound() {
            return Err(denied());
        }
        Ok(())
    }
    // Membership controls content access. The platform directory extends
    // discovery only, and never includes another user's personal space.
    // Navigation omits trash. The switcher includes recoverable tombstones.
    pub(super) async fn visible_spaces(&self, navigation: bool) -> R<Vec<Value>> {
        let platform = self.platform() && !self.bound();
        let rows=sqlx::query(
          "SELECT s.id,s.title,s.owner,s.lifecycle,s.created,s.revision,s.removed_at,
            s.quota,s.retention,s.run_quota,m.role,m.team_role,
            a.value::jsonb->>'email' AS owner_label
           FROM flow_spaces s
           LEFT JOIN flow_members m ON m.space=s.id AND m.subject=$1
           LEFT JOIN meta a ON $2=1 AND s.id<>s.owner AND a.key='browser-user-v1.'||s.owner
           WHERE (s.id=s.owner AND s.owner=$1 AND $3=1 AND s.lifecycle='active')
              OR (s.id<>s.owner AND (
                 (s.lifecycle IN ('active','archived') AND (s.owner=$1 OR m.subject IS NOT NULL OR $2=1))
                  OR (s.lifecycle='trashed' AND $3=0 AND (s.owner=$1 OR $2=1))))
           ORDER BY CASE WHEN $3=1 THEN s.created END,s.title,s.id")
          .bind(self.actor.to_string()).bind(i32::from(platform)).bind(i32::from(navigation))
          .fetch_all(self.db()).await?;
        let mut spaces = Vec::with_capacity(rows.len());
        for row in rows {
            let id = uuid(row.try_get("id")?)?;
            let owner = uuid(row.try_get("owner")?)?;
            let basic = row.try_get::<Option<String>, _>("role")?;
            let state: String = row.try_get("lifecycle")?;
            let (role, team_role) = if owner == self.actor {
                ("owner", "owner".to_owned())
            } else if let Some(role) = basic.as_deref().filter(|_| state != "trashed") {
                (
                    role,
                    row.try_get::<Option<String>, _>("team_role")?
                        .unwrap_or_else(|| role.to_owned()),
                )
            } else if platform {
                ("platform", "platform".to_owned())
            } else {
                return Err(gone());
            };
            let mut item = json!({"id":id,"name":row.try_get::<String,_>("title")?,
                "role":if navigation{role}else{team_role.as_str()},"revision":row.try_get::<i64,_>("revision")?});
            if navigation {
                item["personal"] = json!(id == owner);
                item["lifecycle"] = json!(state);
                item["team_role"] = json!(team_role);
                item["run_quota"] = json!(row.try_get::<Option<i64>, _>("run_quota")?);
                item["quota_mib"] = json!(row.try_get::<Option<i64>, _>("quota")?);
                item["retention_days"] = json!(row.try_get::<Option<i64>, _>("retention")?);
            } else {
                item["state"] = json!(state);
                item["removed_at"] = json!(row.try_get::<Option<i64>, _>("removed_at")?);
            }
            if platform && id != owner {
                item["owner"] = json!(owner);
                item["owner_label"] = json!(row.try_get::<Option<String>, _>("owner_label")?);
            }
            spaces.push(item);
        }
        Ok(spaces)
    }

    pub(super) async fn home(&self) -> R<Value> {
        let spaces = self.visible_spaces(true).await?;
        let linked:Vec<(String,String,String)>=sqlx::query_as("SELECT l.workspace,l.space,l.collect FROM flow_mounts l JOIN workspaces w ON w.id=l.workspace AND w.owner=l.actor WHERE l.actor=$1")
            .bind(self.actor.to_string()).fetch_all(self.db()).await?;
        let mut links = vec![];
        for (project, space, collect) in linked {
            if spaces.iter().any(|s| s["id"] == space) {
                links.push(json!({"workspace":project,"space":space,"collect":decode::<Vec<String>>(&collect)?}))
            }
        }
        Ok(
            json!({"actor":self.actor,"personal":self.actor,"spaces":spaces,"links":links,
           "chunk_bytes":CHUNK_BYTES,"bound":self.bound(),"write":self.rights(true,false).is_ok(),
           "execute":self.rights(true,true).is_ok(),"max_file_bytes":self.max_file().await?,
           "file_sharing":self.share_identity(),"teams":1,
           "desktop_files":self.hub.qemu.as_ref().is_some_and(|q|q.upload_limit()>0)}),
        )
    }

    pub(super) async fn create_space(&self, id: Uuid, name: &str) -> R<Value> {
        if self.bound() || self.space != self.actor {
            return Err(denied());
        }
        if !required_name(name) {
            return Err(bad("Invalid project name"));
        }
        let mut tx = writer(self.db()).await?;
        let _ = self.lock_space(&mut tx).await?;
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM flow_spaces WHERE owner=$1 AND id<>$2 AND id<>owner AND lifecycle<>'purged'",
        )
        .bind(self.actor.to_string())
        .bind(id.to_string())
        .fetch_one(&mut *tx)
        .await?;
        let policy = self.root.store()?.budget().await.map_err(vm::fault)?;
        if count as u64
            >= cap(
                &policy.effective(self.actor, ""),
                Metric::Workspaces,
                u64::MAX,
            )
        {
            return Err(quota());
        }
        sqlx::query("INSERT INTO flow_spaces(id,owner,title,created) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
          .bind(id.to_string()).bind(self.actor.to_string()).bind(name).bind(now()).execute(&mut *tx).await?;
        let exists: Option<String> =
            sqlx::query_scalar("SELECT id FROM flow_spaces WHERE id=$1 AND owner=$2")
                .bind(id.to_string())
                .bind(self.actor.to_string())
                .fetch_optional(&mut *tx)
                .await?;
        if exists.is_none() {
            return Err(Fault::conflict("Project name already used"));
        }
        tx.commit().await?;
        Ok(json!({"space":id,"name":name}))
    }
    pub(super) async fn update_space(
        &self,
        quota_mib: Option<u64>,
        retention_days: Option<u32>,
    ) -> R<Value> {
        if self.role().await? != Role::Owner || self.bound() {
            return Err(denied());
        }
        if quota_mib.is_some_and(|v| v > (i64::MAX as u64) / MIB) || retention_days == Some(0) {
            return Err(invalid());
        }
        sqlx::query("UPDATE flow_spaces SET quota=$1,retention=$2,revision=revision+1 WHERE id=$3 AND owner=$4 AND lifecycle='active'")
            .bind(quota_mib.map(|n| n as i64))
            .bind(retention_days.map(i64::from))
            .bind(self.space.to_string())
            .bind(self.actor.to_string())
            .execute(self.db())
            .await?;
        Ok(json!({"space":self.space,"quota_mib":quota_mib,"retention_days":retention_days}))
    }
    pub(super) async fn share(
        &self,
        email: Option<String>,
        key_id: Option<Uuid>,
        member: Option<Uuid>,
        role: Option<Role>,
    ) -> R<Value> {
        self.manager().await?;
        let store = self.root.store()?;
        let (who, label) = match (email, key_id, member) {
            (Some(addr), None, None) if role.is_some() => {
                let addr = addr.trim().to_lowercase();
                if !addr.contains('@') {
                    return Err(invalid());
                }
                let a = accounts::recipients(store)
                    .await
                    .map_err(vm::fault)?
                    .into_iter()
                    .find(|a| {
                        a["email"] == addr
                            && a["enabled"] == true
                            && a["activated"] == true
                            && (role != Some(Role::Editor) || a["role"] == "developer")
                    })
                    .ok_or_else(gone)?;
                (uuid(a["id"].as_str().ok_or_else(internal)?)?, addr)
            }
            (None, Some(id), None) if role.is_some() => {
                if self.user.caller.is_some() {
                    return Err(denied());
                }
                let k = store.api_key(id).await.map_err(|_| gone())?;
                if k.expires_at <= Utc::now()
                    || k.revoked_at.is_some()
                    || !k.permissions.contains(&KeyPermission::Read)
                    || role == Some(Role::Editor) && !k.permissions.contains(&KeyPermission::Write)
                {
                    return Err(denied());
                }
                let subject = if k.resources == KeyResources::All {
                    store.workspace_principal(id).await.map_err(vm::fault)?
                } else {
                    id
                };
                (subject, format!("API · {}", &id.to_string()[..8]))
            }
            (None, None, Some(subject)) if role.is_none() => (subject, String::new()),
            _ => return Err(invalid()),
        };
        if who == self.actor || who.is_nil() || role == Some(Role::Owner) {
            return Err(invalid());
        }
        let b = store.budget().await.map_err(vm::fault)?;
        let mut tx = writer(self.db()).await?;
        self.lock_space(&mut tx).await?;
        if role.is_none() || role == Some(Role::Reader) {
            self.ungrant(&mut tx, who).await?;
        }
        if let Some(r) = role {
            let others: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM flow_members WHERE space=$1 AND subject<>$2",
            )
            .bind(self.space.to_string())
            .bind(who.to_string())
            .fetch_one(&mut *tx)
            .await?;
            if others as u64 >= cap(&b.effective(self.actor, ""), Metric::Recipients, u64::MAX) {
                return Err(quota());
            }
            sqlx::query(
                "INSERT INTO flow_members(space,subject,role,label) VALUES($1,$2,$3,$4)
               ON CONFLICT(space,subject) DO UPDATE SET role=excluded.role,label=excluded.label,team_role=NULL",
            )
            .bind(self.space.to_string())
            .bind(who.to_string())
            .bind(if r == Role::Editor {
                "editor"
            } else {
                "reader"
            })
            .bind(label)
            .execute(&mut *tx)
            .await?;
        } else {
            let removed = sqlx::query("DELETE FROM flow_members WHERE space=$1 AND subject=$2")
                .bind(self.space.to_string())
                .bind(who.to_string())
                .execute(&mut *tx)
                .await?;
            if removed.rows_affected() != 1 {
                return Err(gone());
            }
        }
        sqlx::query("UPDATE flow_spaces SET revision=revision+1 WHERE id=$1")
            .bind(self.space.to_string())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        self.event(
            "membership",
            Some(who),
            match role {
                Some(Role::Editor) => "editor",
                Some(_) => "reader",
                None => "removed",
            },
        )
        .await?;
        Ok(json!({"member":who,"role":role}))
    }
    pub(super) async fn link(
        &self,
        workspace: Uuid,
        sandbox_id: Option<Uuid>,
        collect: Vec<String>,
        detach: bool,
    ) -> R<Value> {
        if self.bound() {
            return Err(denied());
        }
        self.rights(true, true)?;
        let _lock = self
            .hub
            .workspace_lock(workspace)?
            .try_lock_owned()
            .map_err(|_| busy())?;
        let w = self.hub.read(self.actor, workspace).await?;
        if w.sandbox != sandbox_id {
            return Err(busy());
        }
        if detach {
            sqlx::query("DELETE FROM flow_mounts WHERE space=$1 AND actor=$2 AND workspace=$3")
                .bind(self.space.to_string())
                .bind(self.actor.to_string())
                .bind(workspace.to_string())
                .execute(self.db())
                .await?;
        } else {
            self.associate(workspace, &collect).await?;
        }
        Ok(json!({"workspace":workspace,"space":self.space,"detached":detach}))
    }
    pub(super) async fn associate(&self, workspace: Uuid, collect: &[String]) -> R<()> {
        if collect.iter().any(|s| !valid_path(s))
            || collect.iter().collect::<BTreeSet<_>>().len() != collect.len()
        {
            return Err(invalid());
        }
        sqlx::query(
            "INSERT INTO flow_mounts(actor,workspace,space,collect) VALUES($1,$2,$3,$4)
          ON CONFLICT(actor,workspace) DO UPDATE SET space=excluded.space,collect=excluded.collect",
        )
        .bind(self.actor.to_string())
        .bind(workspace.to_string())
        .bind(self.space.to_string())
        .bind(encode(collect)?)
        .execute(self.db())
        .await?;
        Ok(())
    }
    pub(super) async fn inventory(&self, after: Option<Uuid>) -> R<Value> {
        let sid = self.space.to_string();
        let mut members = vec![];
        if self.role().await? == Role::Owner {
            let items: Vec<(String, String, String)> = sqlx::query_as(
                "SELECT subject,label,role FROM flow_members WHERE space=$1 ORDER BY label",
            )
            .bind(&sid)
            .fetch_all(self.db())
            .await?;
            for (subject, label, role) in items {
                members.push(json!({"id":subject,"label":label,"role":role}))
            }
        }
        let mut files: Vec<Entry> = sqlx::query_scalar::<_, String>(
            "SELECT record FROM flow_files WHERE space=$1 AND id>$2 ORDER BY id LIMIT 201",
        )
        .bind(&sid)
        .bind(after.map(|id| id.to_string()).unwrap_or_default())
        .fetch_all(self.db())
        .await?
        .iter()
        .map(|s| decode(s))
        .collect::<R<_>>()?;
        let next = if files.len() > 200 {
            files.truncate(200);
            files.last().map(|f| f.id)
        } else {
            None
        };
        let stored: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(size_bytes),0)::bigint FROM flow_files WHERE space=$1",
        )
        .bind(&sid)
        .fetch_one(self.db())
        .await?;
        let physical:i64=sqlx::query_scalar("SELECT COALESCE(SUM(size_bytes),0)::bigint FROM flow_chunks c WHERE c.space=$1 AND EXISTS(SELECT 1 FROM flow_refs r WHERE r.blob=c.blob)")
           .bind(&sid).fetch_one(self.db()).await?;
        let (plans, runs) = if after.is_none() {
            self.run_index().await?
        } else {
            (vec![], vec![])
        };
        Ok(
            json!({"space":self.space,"items":files,"next":next,"members":members,"integrations":self.integrations().await?,"plans":plans,"runs":runs,"logical_bytes":stored,"stored_bytes":physical}),
        )
    }
    pub(super) async fn history(&self, before: Option<i64>) -> R<Value> {
        let rows=sqlx::query("SELECT actor,at_ms,action,target,detail FROM flow_events WHERE space=$1 AND at_ms<$2 ORDER BY at_ms DESC,id DESC LIMIT 100")
          .bind(self.space.to_string()).bind(before.unwrap_or(i64::MAX)).fetch_all(self.db()).await?;
        let mut events = vec![];
        for r in rows {
            events.push(json!({"actor":r.try_get::<String,_>(0)?,"at":r.try_get::<i64,_>(1)?,"action":r.try_get::<String,_>(2)?,"target":r.try_get::<Option<String>,_>(3)?,"detail":r.try_get::<String,_>(4)?}))
        }
        Ok(json!({"items":events}))
    }
}
