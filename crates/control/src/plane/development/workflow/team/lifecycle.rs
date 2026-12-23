//! Mark, quarantine and reclaim in separate transactions. A preview is not a
//! write capability: the owner, revision and dependency set are checked again.
use super::*;

impl Context<'_> {
    pub(super) async fn impact(&self, tx: &mut Tx<'_>) -> R<Value> {
        let sid = self.space.to_string();
        let raw:String=sqlx::query_scalar("SELECT json_build_object(
         'members',(SELECT count(*) FROM flow_members WHERE space=$1),
         'images',(SELECT count(*) FROM flow_images WHERE space=$1),
         'templates',(SELECT count(DISTINCT id) FROM flow_project_presets WHERE space=$1 AND state<>'retired'),
         'files',(SELECT count(*) FROM flow_files WHERE space=$1),
         'bytes',(SELECT coalesce(sum(size_bytes),0) FROM flow_files WHERE space=$1),
         'plans',(SELECT count(*) FROM flow_plans WHERE space=$1),
         'runs',(SELECT count(*) FROM flow_runs WHERE space=$1),
         'uploads',(SELECT count(*) FROM flow_uploads WHERE space=$1 AND expires>$2),
         'jobs',(SELECT count(*) FROM flow_steps st JOIN flow_runs r ON r.id=st.run WHERE r.space=$1 AND st.state NOT IN ('passed','failed','cancelled','delivered')),
         'links',(SELECT count(*) FROM flow_mounts WHERE space=$1),
         'shares',(SELECT count(*) FROM flow_file_shares s JOIN flow_files f ON f.id=s.file_id WHERE f.space=$1 AND s.revoked IS NULL AND (s.expires IS NULL OR s.expires>$2))+
                  (SELECT count(*) FROM flow_object_shares WHERE space=$1 AND revoked IS NULL AND expires>$2),
         'integrations',(SELECT count(*) FROM flow_integrations WHERE space=$1 AND revoked IS NULL AND expires>$2),
         'active',(SELECT count(*) FROM sandboxes b JOIN meta p ON p.key='project-run.v1.'||b.id AND p.value=$1 WHERE b.cleanup<>'complete'),
         'version',(SELECT revision FROM flow_spaces WHERE id=$1),
         'last',(SELECT max(at_ms) FROM flow_events WHERE space=$1),
         'contents',(SELECT md5(coalesce(string_agg(id||path||version,',' ORDER BY id),'')) FROM flow_files WHERE space=$1)
        )::text").bind(&sid).bind(now()).fetch_one(&mut **tx).await?;
        let mut summary: Value = decode(&raw)?;
        let rows=sqlx::query("SELECT w.id,w.name,w.owner,w.record::jsonb#>>'{settings,environment}' AS env,
            w.record::jsonb#>>'{settings,project_mib}' AS size,w.record::jsonb#>>'{settings,machine}' AS machine,
            w.record::jsonb#>>'{settings,memory}' AS memory,w.record::jsonb#>>'{settings,temporary}' AS temp,
            b.cleanup FROM workspaces w LEFT JOIN sandboxes b ON b.id=w.sandbox
            WHERE w.record::jsonb->>'space'=$1 ORDER BY w.id").bind(&sid).fetch_all(&mut **tx).await?;
        let mut resources = Vec::new();
        for row in rows {
            let project = uuid(row.try_get("id")?)?;
            let owner = uuid(row.try_get("owner")?)?;
            let live = row
                .try_get::<Option<String>, _>("cleanup")?
                .is_some_and(|v| v != "complete");
            let temporary = row.try_get::<Option<String>, _>("temp")?.as_deref() == Some("true");
            if !live && temporary {
                continue;
            }
            resources.push(json!({"id":project,"mine":owner==self.actor,"name":row.try_get::<String,_>("name")?,
                "environment":row.try_get::<String,_>("env")?,"active":live,
                "project_mib":row.try_get::<Option<String>,_>("size")?,
                "machine":row.try_get::<Option<String>,_>("machine")?.as_deref()==Some("true"),
                "memory":row.try_get::<Option<String>,_>("memory")?.as_deref()==Some("true")}));
        }
        let days = retention(
            sqlx::query_scalar("SELECT value FROM meta WHERE key='team-retention-days.v1'")
                .fetch_optional(&mut **tx)
                .await?,
        );
        summary["days"] = json!(days);
        summary["workspaces"] = json!(resources);
        summary["blocked"] = json!(
            !resources.is_empty()
                || ["active", "uploads", "jobs"]
                    .iter()
                    .any(|k| summary[*k].as_i64() != Some(0))
        );
        let fp = goldenhoop_store::fingerprint(&(self.space, &summary)).map_err(|_| internal())?;
        summary
            .as_object_mut()
            .ok_or_else(internal)?
            .remove("contents");
        summary["impact"] = json!(fp);
        Ok(summary)
    }

    pub(super) async fn transition(&self, tx: &mut Tx<'_>, to: &str, expected: &str) -> R<Value> {
        if self.space == self.actor {
            return Err(denied());
        }
        let check = self.impact(tx).await?;
        if check["impact"] != expected {
            return Err(busy());
        }
        if check["blocked"] != false {
            return Err(Fault::conflict("Project has active or retained resources"));
        }
        let sid = self.space.to_string();
        let time = now();
        let removed = (to == "trashed").then_some(time);
        // Mounts represent file delivery only, not ownership. Never delete a
        // sandbox, immutably published image or someone's personal disk here.
        sqlx::query("UPDATE flow_spaces SET lifecycle=$2,removed_at=$3 WHERE id=$1")
            .bind(&sid)
            .bind(to)
            .bind(removed)
            .execute(&mut **tx)
            .await?;
        for sql in [
            "UPDATE flow_integrations SET revoked=$2 WHERE space=$1 AND revoked IS NULL",
            "UPDATE flow_file_shares SET revoked=$2 WHERE file_id IN (SELECT id FROM flow_files WHERE space=$1) AND revoked IS NULL",
            "UPDATE flow_object_shares SET revoked=$2 WHERE space=$1 AND revoked IS NULL",
            "UPDATE flow_team_requests SET phase='cancelled',decided_at=$2 WHERE space=$1 AND phase='pending'",
        ] {
            sqlx::query(sql)
                .bind(&sid)
                .bind(time)
                .execute(&mut **tx)
                .await?;
        }
        if removed.is_some() {
            for sql in [
                "DELETE FROM flow_mounts WHERE space=$1",
                "DELETE FROM flow_members WHERE space=$1",
                "DELETE FROM flow_image_permissions WHERE space=$1",
                "DELETE FROM flow_groups WHERE space=$1",
                "DELETE FROM flow_team_policy WHERE space=$1",
            ] {
                sqlx::query(sql).bind(&sid).execute(&mut **tx).await?;
            }
            sqlx::query("UPDATE flow_spaces SET external_sharing=false WHERE id=$1")
                .bind(&sid)
                .execute(&mut **tx)
                .await?;
        }
        Ok(json!({"state":to,"removed_at":removed,"days":check["days"]}))
    }
    pub(super) async fn restore_space(&self, tx: &mut Tx<'_>, a: &Access) -> R<Value> {
        if !matches!(a.state.as_str(), "archived" | "trashed") {
            return Err(busy());
        }
        if a.state == "trashed" {
            let days = retention(
                sqlx::query_scalar("SELECT value FROM meta WHERE key='team-retention-days.v1'")
                    .fetch_optional(&mut **tx)
                    .await?,
            );
            let at: Option<i64> =
                sqlx::query_scalar("SELECT removed_at FROM flow_spaces WHERE id=$1")
                    .bind(self.space.to_string())
                    .fetch_one(&mut **tx)
                    .await?;
            if at.is_none_or(|n| n.saturating_add(days * 86_400_000) <= now()) {
                return Err(gone());
            }
        }
        sqlx::query("UPDATE flow_spaces SET lifecycle='active',removed_at=NULL WHERE id=$1")
            .bind(self.space.to_string())
            .execute(&mut **tx)
            .await?;
        Ok(json!({"state":"active","recheck_grants":a.state=="trashed"}))
    }
    pub(super) async fn detach_workspace(&self, tx: &mut Tx<'_>, id: Uuid) -> R<Value> {
        let _guard = self
            .hub
            .workspace_lock(id)?
            .try_lock_owned()
            .map_err(|_| busy())?;
        let mut w = self.hub.read(self.actor, id).await?;
        if w.space != Some(self.space) || w.retiring.is_some() || w.pending_disk.is_some() {
            return Err(busy());
        }
        if self
            .user
            .resolve_binding(self.hub, &w)
            .await?
            .sandbox_id
            .is_some()
        {
            return Err(busy());
        }
        if w.settings.vm() {
            let registry = self.hub.qemu.as_ref().ok_or_else(offline)?;
            if registry
                .pending_disk_projects()
                .map_err(vm::fault)?
                .contains(&(w.owner, id))
            {
                return Err(busy());
            }
            self.user
                .workspace_image(self.hub, &w.settings, None)
                .await?;
        }
        w.space = None;
        let result=sqlx::query("UPDATE workspaces SET record=$1 WHERE owner=$2 AND id=$3 AND record::jsonb->>'space'=$4")
            .bind(catalog::encode(&w)?).bind(self.actor.to_string()).bind(id.to_string()).bind(self.space.to_string()).execute(&mut **tx).await?;
        if result.rows_affected() != 1 {
            return Err(busy());
        }
        sqlx::query("DELETE FROM flow_mounts WHERE workspace=$1 AND actor=$2 AND space=$3")
            .bind(id.to_string())
            .bind(self.actor.to_string())
            .bind(self.space.to_string())
            .execute(&mut **tx)
            .await?;
        Ok(json!({"workspace":id,"detached":true}))
    }
}

/// Retain an audit tombstone. Let the existing chunk sweeper verify that
/// references are gone before deleting physical objects.
pub(in crate::plane::development::workflow) async fn purge_due(hub: &Hub) -> R<()> {
    let mut tx = writer(&hub.db).await?;
    let days = retention(
        sqlx::query_scalar("SELECT value FROM meta WHERE key='team-retention-days.v1'")
            .fetch_optional(&mut *tx)
            .await?,
    );
    let due:Option<String>=sqlx::query_scalar("SELECT id FROM flow_spaces WHERE lifecycle='trashed' AND id<>owner AND removed_at<=$1 ORDER BY removed_at LIMIT 1 FOR UPDATE SKIP LOCKED")
        .bind(now()-days*86_400_000).fetch_optional(&mut *tx).await?;
    let Some(sid) = due else { return Ok(()) };
    let busy:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM flow_steps s JOIN flow_runs r ON r.id=s.run WHERE r.space=$1 AND s.state NOT IN ('passed','failed','cancelled','delivered')) OR EXISTS(SELECT 1 FROM flow_uploads WHERE space=$1 AND expires>$2) OR EXISTS(SELECT 1 FROM workspaces w LEFT JOIN sandboxes b ON w.sandbox=b.id WHERE w.record::jsonb->>'space'=$1 AND (coalesce(b.cleanup,'')<>'complete' OR coalesce(w.record::jsonb#>>'{settings,temporary}','false')<>'true'))")
        .bind(&sid).bind(now()).fetch_one(&mut *tx).await?;
    if busy {
        return Ok(());
    }
    for sql in [
        "DELETE FROM flow_integration_receipts WHERE integration IN (SELECT id FROM flow_integrations WHERE space=$1)",
        "DELETE FROM flow_integrations WHERE space=$1",
        "DELETE FROM flow_controls WHERE step IN (SELECT s.id FROM flow_steps s JOIN flow_runs r ON r.id=s.run WHERE r.space=$1)",
        "DELETE FROM flow_pins WHERE run IN (SELECT id FROM flow_runs WHERE space=$1)",
        "DELETE FROM flow_steps WHERE run IN (SELECT id FROM flow_runs WHERE space=$1)",
        "DELETE FROM flow_runs WHERE space=$1",
        "DELETE FROM flow_plans WHERE space=$1",
        "DELETE FROM flow_uploads WHERE space=$1",
        "DELETE FROM flow_files WHERE space=$1",
        "DELETE FROM flow_project_presets WHERE space=$1",
        "DELETE FROM flow_object_shares WHERE space=$1",
        "DELETE FROM flow_team_requests WHERE space=$1",
        "DELETE FROM flow_images WHERE space=$1",
        "DELETE FROM flow_actions WHERE space=$1",
        "UPDATE flow_chunks SET used_at=0 WHERE space=$1",
        "UPDATE flow_spaces SET lifecycle='purged',title='deleted/'||id WHERE id=$1",
    ] {
        sqlx::query(sql).bind(&sid).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}
