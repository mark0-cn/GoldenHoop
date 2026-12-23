//! Share a version, not a project. The recipient sees only an authenticated
//! reference until explicitly saving a new copy under their own quota.
use super::*;
use std::collections::BTreeMap;

impl Context<'_> {
    pub(super) fn share_identity(&self) -> bool {
        self.user.caller.is_none()
            || self.user.principal.is_some() && self.user.browser_web.is_some() && !self.bound()
    }

    fn check_shared_access(&self) -> R<()> {
        if !self.share_identity() {
            return Err(denied());
        }
        Ok(())
    }

    async fn contacts(&self) -> R<BTreeMap<Uuid, String>> {
        let mut out = BTreeMap::new();
        for account in accounts::recipients(self.root.store()?)
            .await
            .map_err(vm::fault)?
        {
            if account["enabled"] == true && account["activated"] == true {
                out.insert(
                    uuid(account["id"].as_str().ok_or_else(internal)?)?,
                    account["email"].as_str().ok_or_else(internal)?.to_owned(),
                );
            }
        }
        out.insert(self.root.id, "管理员".to_owned());
        Ok(out)
    }

    pub(super) async fn share_recipients(&self) -> R<Value> {
        self.check_shared_access()?;
        if !self.approved_share(None).await? {
            return Err(denied());
        }
        let mut list = self.contacts().await?;
        list.remove(&self.actor);
        if self.actor != self.space {
            let allowed:Vec<String>=sqlx::query_scalar("SELECT subject FROM flow_members WHERE space=$1 UNION SELECT owner FROM flow_spaces WHERE id=$1")
                .bind(self.space.to_string()).fetch_all(self.db()).await?;
            let outside: bool =
                sqlx::query_scalar("SELECT external_sharing FROM flow_spaces WHERE id=$1")
                    .bind(self.space.to_string())
                    .fetch_one(self.db())
                    .await?;
            if !outside {
                list.retain(|k, _| allowed.contains(&k.to_string()))
            }
        }
        Ok(
            json!({"items":list.into_iter().map(|(id,label)|json!({"id":id,"label":label})).collect::<Vec<_>>()}),
        )
    }

    pub(super) async fn share_versions(
        &self,
        id: Uuid,
        files: BTreeSet<Uuid>,
        recipient: Uuid,
        hours: Option<u32>,
    ) -> R<Value> {
        self.check_shared_access()?;
        self.write(self.role().await?)?;
        if hours.is_some_and(|h| !(1..=8760).contains(&h)) {
            return Err(invalid());
        }
        let expires = hours.map(|h| now() + i64::from(h) * 3600000);
        if files.is_empty()
            || recipient == self.actor
            || !self.contacts().await?.contains_key(&recipient)
        {
            return Err(invalid());
        }
        let mut tx = writer(self.db()).await?;
        self.lock_space(&mut tx).await?;
        if !self.allowed_recipient(&mut tx, recipient).await? {
            return Err(denied());
        }
        let mut grants = vec![];
        for file in files {
            if !self.approved_share(Some(file)).await? {
                return Err(denied());
            }
            let raw:String=sqlx::query_scalar("SELECT record FROM flow_files WHERE id=$1 AND space=$2 AND (expires IS NULL OR expires>$3) FOR SHARE")
                .bind(file.to_string()).bind(self.space.to_string()).bind(now()).fetch_optional(&mut *tx).await?.ok_or_else(gone)?;
            let f: Entry = decode(&raw)?;
            if f.kind == FileKind::Folder || f.id != file || f.space != self.space {
                return Err(invalid());
            }
            let grant = fingerprint_id("version-share", id, &file.to_string());
            sqlx::query("UPDATE flow_file_shares SET revoked=$3 WHERE file_id=$1 AND recipient=$2 AND revoked IS NULL AND expires<=$3")
                .bind(file.to_string()).bind(recipient.to_string()).bind(now()).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO flow_file_shares(id,file_id,sender,recipient,created,expires) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING")
                .bind(grant.to_string()).bind(file.to_string()).bind(self.actor.to_string()).bind(recipient.to_string()).bind(now()).bind(expires).execute(&mut *tx).await?;
            if expires.is_some() {
                sqlx::query("UPDATE flow_file_shares SET expires=$4 WHERE file_id=$1 AND sender=$2 AND recipient=$3 AND revoked IS NULL")
                 .bind(file.to_string()).bind(self.actor.to_string()).bind(recipient.to_string()).bind(expires).execute(&mut *tx).await?;
            }
            let live:String=sqlx::query_scalar("SELECT id FROM flow_file_shares WHERE file_id=$1 AND sender=$2 AND recipient=$3 AND revoked IS NULL")
                .bind(file.to_string()).bind(self.actor.to_string()).bind(recipient.to_string()).fetch_optional(&mut *tx).await?.ok_or_else(busy)?;
            grants.push(live);
        }
        tx.commit().await?;
        Ok(json!({"shares":grants,"recipient":recipient}))
    }

    pub(super) async fn revoke_version(&self, id: Uuid) -> R<Value> {
        self.check_shared_access()?;
        self.write(self.role().await?)?;
        let row = sqlx::query(
            "UPDATE flow_file_shares s SET revoked=coalesce(s.revoked,$1) FROM flow_files f
            WHERE s.id=$2 AND s.sender=$3 AND f.id=s.file_id AND f.space=$4",
        )
        .bind(now())
        .bind(id.to_string())
        .bind(self.actor.to_string())
        .bind(self.space.to_string())
        .execute(self.db())
        .await?;
        if row.rows_affected() != 1 {
            return Err(gone());
        }
        Ok(json!({"revoked":id}))
    }

    pub(super) async fn shares(&self, _role: Role) -> R<Value> {
        self.check_shared_access()?;
        let rows=sqlx::query("SELECT s.id,s.sender,s.recipient,s.created,s.expires,f.record FROM flow_file_shares s
            JOIN flow_files f ON f.id=s.file_id JOIN flow_spaces p ON p.id=f.space AND p.lifecycle='active'
            AND (p.owner=s.sender OR EXISTS(SELECT 1 FROM flow_members sm WHERE sm.space=p.id AND sm.subject=s.sender AND sm.role='editor'))
            WHERE s.revoked IS NULL AND (s.expires IS NULL OR s.expires>$1) AND (f.expires IS NULL OR f.expires>$1)
            AND ((s.sender=$2 AND f.space=$3) OR (s.recipient=$2 AND $2=$3))
            ORDER BY s.created DESC,s.id")
            .bind(now()).bind(self.actor.to_string()).bind(self.space.to_string()).fetch_all(self.db()).await?;
        let mut inbox = vec![];
        let mut sent = vec![];
        if !rows.is_empty() {
            let contacts = self.contacts().await?;
            for row in rows {
                let sender = uuid(row.try_get("sender")?)?;
                let recipient = uuid(row.try_get("recipient")?)?;
                let f: Entry = decode(row.try_get("record")?)?;
                let peer = if sender == self.actor {
                    recipient
                } else {
                    sender
                };
                if recipient == self.actor && !contacts.contains_key(&sender) {
                    continue;
                }
                let item = json!({"id":row.try_get::<String,_>("id")?,"created":row.try_get::<i64,_>("created")?,
                    "expires":row.try_get::<Option<i64>,_>("expires")?,"peer":contacts.get(&peer).map_or("已停用账号",String::as_str),
                    "path":leaf(&f.path),"version":f.version,"size":f.size,"sha256":f.sha256,"kind":f.kind});
                if sender == self.actor {
                    sent.push(item)
                } else {
                    inbox.push(item)
                }
            }
        }
        Ok(json!({"received":inbox,"sent":sent,"objects":self.assets().await?}))
    }

    // Never accept a source file, space, digest or user identity from the
    // recipient. Recheck the grant at every read, including save-as.
    async fn shared_entry(&self, id: Uuid) -> R<Entry> {
        self.check_shared_access()?;
        if self.actor != self.space {
            return Err(denied());
        }
        let row=sqlx::query("SELECT f.record,s.sender,f.id,f.space FROM flow_file_shares s JOIN flow_files f ON f.id=s.file_id
          JOIN flow_spaces p ON p.id=f.space AND p.lifecycle='active'
            AND (p.owner=s.sender OR EXISTS(SELECT 1 FROM flow_members sm WHERE sm.space=p.id AND sm.subject=s.sender AND sm.role='editor'))
          WHERE s.id=$1 AND s.recipient=$2 AND s.revoked IS NULL AND (s.expires IS NULL OR s.expires>$3) AND (f.expires IS NULL OR f.expires>$3)")
          .bind(id.to_string()).bind(self.actor.to_string()).bind(now()).fetch_optional(self.db()).await?.ok_or_else(gone)?;
        let f: Entry = decode(row.try_get("record")?)?;
        if f.kind == FileKind::Folder
            || f.id != uuid(row.try_get("id")?)?
            || f.space != uuid(row.try_get("space")?)?
            || !self
                .contacts()
                .await?
                .contains_key(&uuid(row.try_get("sender")?)?)
        {
            return Err(gone());
        }
        Ok(f)
    }

    pub(super) async fn shared_download(&self, id: Uuid) -> R<Response> {
        let file = self.shared_entry(id).await?;
        let source = Context::new(self.user, self.root, self.hub, file.space);
        source.download_version(&file).await
    }
    pub(super) async fn save_version(&self, id: Uuid, share: Uuid, path: String) -> R<Value> {
        if !valid_path(&path) {
            return Err(invalid());
        }
        let f = self.shared_entry(share).await?;
        let source = Context::new(self.user, self.root, self.hub, f.space);
        let data = source.file_body(&f).await?;
        let mut origin = library::Origin::file(id, path, String::new(), String::new(), None);
        origin.kind = FileKind::File;
        let copy = self.write_body(origin, data, Some(f.sha256)).await?;
        Ok(json!(copy))
    }
}
