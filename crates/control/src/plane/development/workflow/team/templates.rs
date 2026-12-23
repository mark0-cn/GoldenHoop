//! Project presets are independent immutable revisions. Only the selected
//! settings are stored, and starting still resolves the image as the caller.
use super::*;
pub(super) struct Draft {
    pub id: Uuid,
    pub version: i64,
    pub title: String,
    pub spec: LaunchSandbox,
    pub publish: bool,
}
impl Context<'_> {
    pub(super) async fn project_templates(&self, tx: &mut Tx<'_>, a: &Access) -> R<Value> {
        let mut items = vec![];
        let rows = sqlx::query(
            "SELECT id,version,title,creator,created,spec,state FROM flow_project_presets
            WHERE space=$1 AND state<>'retired' AND (state='published' OR creator=$2 OR $3=1)
            ORDER BY title,id,version DESC",
        )
        .bind(self.space.to_string())
        .bind(self.actor.to_string())
        .bind(i32::from(a.manage()))
        .fetch_all(&mut **tx)
        .await?;
        for row in rows {
            items.push(json!({"id":row.try_get::<String,_>("id")?,"version":row.try_get::<i64,_>("version")?,
                "name":row.try_get::<String,_>("title")?,"creator":row.try_get::<String,_>("creator")?,
                "created":row.try_get::<i64,_>("created")?,"state":row.try_get::<String,_>("state")?,
                "definition":decode::<LaunchSandbox>(row.try_get("spec")?)?}))
        }
        Ok(json!(items))
    }
    pub(super) async fn save_template(&self, tx: &mut Tx<'_>, a: &Access, d: Draft) -> R<Value> {
        if a.role == "reader"
            || d.id.is_nil()
            || !required_name(&d.title)
            || d.title.chars().count() > 60
            || d.version < 0
            || !d.spec.connections.is_empty()
        {
            return Err(invalid());
        }
        let sid = self.space.to_string();
        let publish = d.publish && self.abilities().await?.publish_templates;
        if d.publish && !publish {
            return Err(denied());
        }
        let mut spec = d.spec;
        self.user.dev_permit(true, spec.network)?;
        spec.name.clear();
        spec.template_variables.append(&mut spec.variables);
        let w = Workspace::from_launch(self.actor, spec.clone())?;
        self.user
            .check_environment(self.hub, &w.settings, Some(self.space))
            .await?;
        if w.settings.display.is_some()
            && !w.settings.vm()
            && !self.hub.displays.contains(&w.settings.environment)
            && !w.settings.memory
        {
            return Err(bad("Desktop not available for this template"));
        }
        let old:Option<(String,i64,String)>=sqlx::query_as("SELECT creator,version,state FROM flow_project_presets WHERE space=$1 AND id=$2 ORDER BY version DESC LIMIT 1")
            .bind(&sid).bind(d.id.to_string()).fetch_optional(&mut **tx).await?;
        match old {
            Some((creator, ver, state))
                if ver == d.version
                    && state != "retired"
                    && (a.manage() || creator == self.actor.to_string()) => {}
            None if d.version == 0 => (),
            _ => return Err(busy()),
        }
        let version = d.version.checked_add(1).ok_or_else(invalid)?;
        let state = if publish { "published" } else { "pending" };
        sqlx::query("INSERT INTO flow_project_presets(space,id,version,creator,title,spec,created,state) VALUES($1,$2,$3,$4,$5,$6,$7,$8)")
            .bind(&sid).bind(d.id.to_string()).bind(version).bind(self.actor.to_string()).bind(d.title).bind(encode(&spec)?).bind(now()).bind(state)
            .execute(&mut **tx).await?;
        Ok(json!({"template":d.id,"version":version,"state":state}))
    }
    pub(super) async fn review_template(
        &self,
        tx: &mut Tx<'_>,
        id: Uuid,
        version: i64,
        approve: bool,
    ) -> R<Value> {
        let phase = if approve { "published" } else { "rejected" };
        let n=sqlx::query("UPDATE flow_project_presets SET state=$4 WHERE space=$1 AND id=$2 AND version=$3 AND state='pending'")
            .bind(self.space.to_string()).bind(id.to_string()).bind(version).bind(phase).execute(&mut **tx).await?;
        if n.rows_affected() != 1 {
            return Err(busy());
        }
        Ok(json!({"template":id,"state":phase}))
    }
    pub(super) async fn retire_template(&self, tx: &mut Tx<'_>, id: Uuid) -> R<Value> {
        if sqlx::query("UPDATE flow_project_presets SET state='retired' WHERE space=$1 AND id=$2 AND state<>'retired'")
            .bind(self.space.to_string()).bind(id.to_string()).execute(&mut **tx).await?.rows_affected()==0{return Err(gone())}
        sqlx::query("UPDATE flow_object_shares SET revoked=$3 WHERE space=$1 AND object=$2 AND kind='template' AND revoked IS NULL")
            .bind(self.space.to_string()).bind(id.to_string()).bind(now()).execute(&mut **tx).await?;
        Ok(json!({"template":id,"state":"retired"}))
    }
}
