//! Project roles grant collaboration actions. Group membership alone never
//! promotes an installation reader or grants a platform administration role.
use super::*;
impl Context<'_> {
    pub(super) async fn transfer_owner(
        &self,
        tx: &mut Tx<'_>,
        a: &Access,
        member: Uuid,
    ) -> R<Value> {
        let sid = self.space.to_string();
        if member == a.owner || !self.people().await?.get(&member).is_some_and(|u| u.1) {
            return Err(denied());
        }
        let label = self
            .people()
            .await?
            .get(&a.owner)
            .ok_or_else(denied)?
            .0
            .clone();
        let matched =
            sqlx::query("DELETE FROM flow_members WHERE space=$1 AND subject=$2 AND role='editor'")
                .bind(&sid)
                .bind(member.to_string())
                .execute(&mut **tx)
                .await?;
        if matched.rows_affected() != 1 {
            return Err(denied());
        }
        sqlx::query("UPDATE flow_spaces SET owner=$2 WHERE id=$1 AND id<>$2")
            .bind(&sid)
            .bind(member.to_string())
            .execute(&mut **tx)
            .await
            .map_err(|_| busy())?;
        sqlx::query("INSERT INTO flow_members(space,subject,role,team_role,label) VALUES($1,$2,'editor','maintainer',$3)")
            .bind(&sid).bind(a.owner.to_string()).bind(label).execute(&mut **tx).await?;
        sqlx::query("DELETE FROM flow_image_permissions WHERE space=$1 AND subject=$2")
            .bind(&sid)
            .bind(format!("user:{member}"))
            .execute(&mut **tx)
            .await?;
        sqlx::query("UPDATE flow_integrations SET revoked=$2 WHERE space=$1 AND revoked IS NULL")
            .bind(&sid)
            .bind(now())
            .execute(&mut **tx)
            .await?;
        Ok(json!({"owner":member}))
    }
    pub(super) async fn edit_member(
        &self,
        tx: &mut Tx<'_>,
        a: &Access,
        member: Uuid,
        role: Option<MemberRole>,
    ) -> R<Value> {
        let sid = self.space.to_string();
        if member == self.actor || member == a.owner || member.is_nil() {
            return Err(invalid());
        }
        let before: Option<String> = sqlx::query_scalar(
            "SELECT coalesce(team_role,role) FROM flow_members WHERE space=$1 AND subject=$2",
        )
        .bind(&sid)
        .bind(member.to_string())
        .fetch_optional(&mut **tx)
        .await?;
        if !a.owner()
            && (before.as_deref() == Some("maintainer") || role == Some(MemberRole::Maintainer))
        {
            return Err(denied());
        }
        let Some(role) = role else {
            return self.remove_member(tx, member).await;
        };
        let (label, developer) = self.people().await?.remove(&member).ok_or_else(denied)?;
        if role != MemberRole::Reader && !developer {
            return Err(denied());
        }
        let b = self.root.store()?.budget().await.map_err(vm::fault)?;
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM flow_members WHERE space=$1 AND subject<>$2")
                .bind(&sid)
                .bind(member.to_string())
                .fetch_one(&mut **tx)
                .await?;
        if count as u64 >= cap(&b.effective(a.owner, ""), Metric::Recipients, u64::MAX) {
            return Err(quota());
        }
        if before.is_some() && role == MemberRole::Reader {
            self.ungrant(tx, member).await?
        }
        sqlx::query("INSERT INTO flow_members(space,subject,role,team_role,label) VALUES($1,$2,$3,$4,$5)
            ON CONFLICT(space,subject) DO UPDATE SET role=excluded.role,team_role=excluded.team_role,label=excluded.label")
            .bind(sid).bind(member.to_string()).bind(if role==MemberRole::Reader{"reader"}else{"editor"}).bind(role.name()).bind(label).execute(&mut **tx).await?;
        Ok(json!({"member":member,"role":role}))
    }

    pub(in crate::plane::development::workflow) async fn ungrant(
        &self,
        tx: &mut Tx<'_>,
        member: Uuid,
    ) -> R<()> {
        for q in [
            "DELETE FROM flow_image_permissions WHERE space=$1 AND subject='user:'||$2",
            "DELETE FROM flow_group_members WHERE space=$1 AND subject=$2",
            "DELETE FROM flow_mounts WHERE space=$1 AND actor=$2",
            "DELETE FROM flow_uploads WHERE space=$1 AND actor=$2",
            "UPDATE flow_runs SET assignee=NULL,accepted=NULL,assignment_revision=assignment_revision+1 WHERE space=$1 AND assignee=$2",
        ] {
            sqlx::query(q)
                .bind(self.space.to_string())
                .bind(member.to_string())
                .execute(&mut **tx)
                .await?;
        }
        for q in [
            "UPDATE flow_file_shares SET revoked=$3 WHERE file_id IN (SELECT id FROM flow_files WHERE space=$1) AND (recipient=$2 OR sender=$2) AND revoked IS NULL",
            "UPDATE flow_object_shares SET revoked=$3 WHERE space=$1 AND (recipient=$2 OR sender=$2) AND revoked IS NULL",
            "UPDATE flow_team_requests SET phase='cancelled',decided_at=$3 WHERE space=$1 AND actor=$2 AND phase='pending'",
        ] {
            sqlx::query(q)
                .bind(self.space.to_string())
                .bind(member.to_string())
                .bind(now())
                .execute(&mut **tx)
                .await?;
        }
        Ok(())
    }
    pub(super) async fn remove_member(&self, tx: &mut Tx<'_>, member: Uuid) -> R<Value> {
        let n = sqlx::query("DELETE FROM flow_members WHERE space=$1 AND subject=$2")
            .bind(self.space.to_string())
            .bind(member.to_string())
            .execute(&mut **tx)
            .await?;
        if n.rows_affected() != 1 {
            return Err(gone());
        }
        self.ungrant(tx, member).await?;
        Ok(json!({"removed":member}))
    }
    pub(super) async fn edit_group(
        &self,
        tx: &mut Tx<'_>,
        id: Uuid,
        edit: bool,
        label: String,
        members: BTreeSet<Uuid>,
    ) -> R<Value> {
        if !required_name(&label) || id.is_nil() {
            return Err(invalid());
        }
        let sid = self.space.to_string();
        let query = if edit {
            "UPDATE flow_groups SET label=$3 WHERE space=$1 AND id=$2"
        } else {
            "INSERT INTO flow_groups(space,id,label) VALUES($1,$2,$3)"
        };
        if sqlx::query(query)
            .bind(&sid)
            .bind(id.to_string())
            .bind(label)
            .execute(&mut **tx)
            .await
            .map_err(|_| busy())?
            .rows_affected()
            != 1
        {
            return Err(gone());
        }
        sqlx::query("DELETE FROM flow_group_members WHERE space=$1 AND group_id=$2")
            .bind(&sid)
            .bind(id.to_string())
            .execute(&mut **tx)
            .await?;
        let count=sqlx::query("INSERT INTO flow_group_members(space,group_id,subject)
          SELECT $1,$2,subject FROM flow_members WHERE space=$1 AND role='editor' AND subject IN (SELECT jsonb_array_elements_text($3::jsonb))")
          .bind(&sid).bind(id.to_string()).bind(encode(&members)?).execute(&mut **tx).await?.rows_affected();
        if count != members.len() as u64 {
            return Err(denied());
        }
        Ok(json!({"group":id,"members":count}))
    }
    pub(super) async fn remove_group(&self, tx: &mut Tx<'_>, group: Uuid) -> R<Value> {
        let result = sqlx::query("DELETE FROM flow_groups WHERE space=$1 AND id=$2")
            .bind(self.space.to_string())
            .bind(group.to_string())
            .execute(&mut **tx)
            .await?;
        if result.rows_affected() != 1 {
            return Err(gone());
        }
        sqlx::query("DELETE FROM flow_image_permissions WHERE space=$1 AND subject=$2")
            .bind(self.space.to_string())
            .bind(format!("group:{group}"))
            .execute(&mut **tx)
            .await?;
        Ok(json!({"removed":group}))
    }
}
