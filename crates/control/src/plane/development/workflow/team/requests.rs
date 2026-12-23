//! Access requests never grant access at submission time. Approval applies
//! the same subject checks and distribution ceiling as an ordinary grant.
use super::*;
use goldenhoop_protocol::workflow::team::{GrantPatch, ImageVersion};

impl Context<'_> {
    pub(super) async fn request_access(
        &self,
        tx: &mut Tx<'_>,
        id: Uuid,
        purpose: String,
        object: Uuid,
    ) -> R<Value> {
        if !matches!(purpose.as_str(), "use" | "snapshot" | "share") {
            return Err(invalid());
        }
        let sql = if purpose == "share" {
            "SELECT id FROM flow_files WHERE space=$1 AND id=$2"
        } else {
            "SELECT image FROM flow_images WHERE space=$1 AND image=$2"
        };
        let _: String = sqlx::query_scalar(sql)
            .bind(self.space.to_string())
            .bind(object.to_string())
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(gone)?;
        sqlx::query("INSERT INTO flow_team_requests(id,space,actor,purpose,object,created,phase) VALUES($1,$2,$3,$4,$5,$6,'pending')")
            .bind(id.to_string()).bind(self.space.to_string()).bind(self.actor.to_string()).bind(purpose).bind(object.to_string()).bind(now())
            .execute(&mut **tx).await.map_err(|_|busy())?;
        Ok(json!({"request":id,"phase":"pending"}))
    }
    pub(super) async fn decide_access(
        &self,
        tx: &mut Tx<'_>,
        a: &Access,
        id: Uuid,
        approve: bool,
    ) -> R<Value> {
        let (who,purpose,object):(String,String,String)=sqlx::query_as("SELECT actor,purpose,object FROM flow_team_requests WHERE id=$1 AND space=$2 AND phase='pending' FOR UPDATE")
            .bind(id.to_string()).bind(self.space.to_string()).fetch_optional(&mut **tx).await?.ok_or_else(gone)?;
        if who == self.actor.to_string() {
            return Err(denied());
        }
        if approve && purpose != "share" {
            let sha: String =
                sqlx::query_scalar("SELECT sha FROM flow_images WHERE space=$1 AND image=$2")
                    .bind(self.space.to_string())
                    .bind(&object)
                    .fetch_optional(&mut **tx)
                    .await?
                    .ok_or_else(gone)?;
            self.authorize_images(
                tx,
                a,
                &[ImageVersion {
                    id: uuid(&object)?,
                    sha256: sha,
                }],
                &[GrantPatch {
                    subject: format!("user:{who}"),
                    use_image: Some(true),
                    snapshot: (purpose == "snapshot").then_some(true),
                    maintain: None,
                    delegate: None,
                    deny: None,
                    expires: None,
                    clear_expiry: false,
                }],
            )
            .await?;
        }
        let state = if approve { "approved" } else { "rejected" };
        sqlx::query(
            "UPDATE flow_team_requests SET phase=$2,decided_at=$3,decided_by=$4 WHERE id=$1",
        )
        .bind(id.to_string())
        .bind(state)
        .bind(now())
        .bind(self.actor.to_string())
        .execute(&mut **tx)
        .await?;
        Ok(json!({"request":id,"phase":state}))
    }
}
