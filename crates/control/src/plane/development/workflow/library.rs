//! Content-addressed chunks are shared only inside one project. Visible file
//! metadata and references commit together after read-back. Upload sessions
//! reserve capacity, expire, and can resume in another browser.
use super::*;
use axum::body::Bytes;
use futures_util::StreamExt;
const STAGE_MS: i64 = 24 * 60 * 60 * 1000;
fn checksum(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn checked(spec: &UploadSpec, max: u64) -> R<()> {
    if spec.size > max {
        return Err(too_large());
    }
    if !valid_path(&spec.path)
        || !tag(&spec.version)
        || !tag(&spec.commit)
        || spec.chunks.len() as u64 != spec.size.div_ceil(CHUNK_BYTES as u64)
        || !spec.chunks.iter().all(|s| checksum(s))
        || spec.sha256.as_ref().is_some_and(|s| !checksum(s))
    {
        return Err(invalid());
    }
    Ok(())
}
fn tag(s: &str) -> bool {
    s.is_empty() || required_name(s)
}
fn length(spec: &UploadSpec, i: usize) -> R<u64> {
    if i >= spec.chunks.len() {
        return Err(invalid());
    }
    Ok((spec.size - (i as u64 * CHUNK_BYTES as u64)).min(CHUNK_BYTES as u64))
}

#[derive(Clone)]
pub(super) struct Origin {
    pub id: Uuid,
    pub path: String,
    pub version: String,
    pub commit: String,
    pub source: Option<Uuid>,
    pub run: Option<Uuid>,
    pub kind: FileKind,
}
impl Origin {
    pub(super) fn file(
        id: Uuid,
        path: String,
        version: String,
        commit: String,
        source: Option<Uuid>,
    ) -> Self {
        let kind = if version.is_empty() {
            FileKind::File
        } else {
            FileKind::Build
        };
        Self {
            id,
            path,
            version,
            commit,
            source,
            run: None,
            kind,
        }
    }
}

impl Context<'_> {
    /// Copy one immutable version into another independently authorized space.
    /// Keep distinct chunk identities across membership and retention domains.
    pub(super) async fn copy_version(&self, req: Request<Body>) -> R<Value> {
        #[derive(Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Copy {
            file: Uuid,
            target_space: Uuid,
            path: String,
        }
        let key = goldenhoop_control::http::idempotency_key(req.headers())
            .map_err(|_| invalid())?
            .to_owned();
        let copy: Copy = presets::json_body(req, 4096).await?;
        if self.bound() || copy.target_space == self.space || !valid_path(&copy.path) {
            return Err(invalid());
        }
        let target = Context::new(self.user, self.root, self.hub, copy.target_space);
        target.write(target.role().await?)?;
        let f = self.entry(copy.file).await?;
        if f.kind == FileKind::Folder {
            return Err(invalid());
        }
        let id = self.claim(&key, &copy).await?;
        let _lock = self
            .hub
            .workspace_lock(id)?
            .try_lock_owned()
            .map_err(|_| busy())?;
        let mut source = Origin::file(id, copy.path, f.version, f.commit, Some(f.id));
        source.kind = if f.kind == FileKind::Build {
            FileKind::Build
        } else {
            FileKind::File
        };
        let data = self.file_body(&self.entry(copy.file).await?).await?;
        self.event("copy_out", Some(copy.file), &copy.target_space.to_string())
            .await?;
        let entry = target.write_body(source, data, Some(f.sha256)).await?;
        target
            .event("copy_in", Some(entry.id), &self.space.to_string())
            .await?;
        Ok(json!(entry))
    }
    pub(super) async fn lock_space(&self, tx: &mut Tx<'_>) -> R<Uuid> {
        let owner: String = sqlx::query_scalar(
            "SELECT owner FROM flow_spaces WHERE id=$1 AND lifecycle='active' FOR UPDATE",
        )
        .bind(self.space.to_string())
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(gone)?;
        if owner != self.actor.to_string() {
            let role: Option<String> =
                sqlx::query_scalar("SELECT role FROM flow_members WHERE space=$1 AND subject=$2")
                    .bind(self.space.to_string())
                    .bind(self.actor.to_string())
                    .fetch_optional(&mut **tx)
                    .await?;
            if role.as_deref() != Some("editor") {
                return Err(denied());
            }
        }
        uuid(&owner)
    }
    pub(super) async fn max_file(&self) -> R<u64> {
        let budget = self.root.store()?.budget().await.map_err(vm::fault)?;
        let effective = budget.effective(self.actor, "");
        let available = cap(
            &effective,
            Metric::ArchiveMib,
            goldenhoop_store::WORKSPACE_ARCHIVE_BUDGET as u64 / MIB,
        );
        Ok(cap(&effective, Metric::RevisionMib, available)
            .min(available)
            .saturating_mul(MIB))
    }

    // Serialize only the short catalog admission, never I/O with a guest or S3.
    async fn reserve(
        &self,
        tx: &mut Tx<'_>,
        id: Uuid,
        n: u64,
        policy: &goldenhoop_store::capacity::Budget,
    ) -> R<Option<i64>> {
        policy.require_fresh().map_err(vm::fault)?;
        sqlx::query("SELECT key FROM meta WHERE key='workflow-object-binding-v1' FOR UPDATE")
            .fetch_one(&mut **tx)
            .await?;
        let owner = self.lock_space(tx).await?;
        let sid = self.space.to_string();
        let (custom, retain): (Option<i64>, Option<i64>) =
            sqlx::query_as("SELECT quota,retention FROM flow_spaces WHERE id=$1")
                .bind(&sid)
                .fetch_one(&mut **tx)
                .await?;
        let mut totals = [(0u64, 0u64); 3];
        let rows=sqlx::query("SELECT s.id,s.owner,COALESCE(sum(t.n),0)::bigint AS bytes,count(*) AS amount FROM flow_spaces s JOIN
          (SELECT space,size_bytes AS n FROM flow_files UNION ALL
           SELECT space,size_bytes AS n FROM flow_uploads WHERE expires>$1 AND id<>$2) t ON s.id=t.space GROUP BY s.id,s.owner")
          .bind(now()).bind(id.to_string()).fetch_all(&mut **tx).await?;
        for row in rows {
            let own = row.try_get::<String, _>("owner")? == owner.to_string();
            let here = row.try_get::<String, _>("id")? == sid;
            let bytes = row.try_get::<i64, _>("bytes")? as u64;
            let count = row.try_get::<i64, _>("amount")? as u64;
            for (i, apply) in [true, own, here].into_iter().enumerate() {
                if apply {
                    totals[i].0 = totals[i].0.saturating_add(bytes);
                    totals[i].1 = totals[i].1.saturating_add(count)
                }
            }
        }
        let (all,mine):(i64,i64)=sqlx::query_as("SELECT COALESCE(sum(length(r.archive)),0)::bigint,COALESCE(sum(CASE WHEN w.owner=$1 THEN length(r.archive) ELSE 0 END),0)::bigint FROM revisions r JOIN workspaces w ON r.id=w.id")
            .bind(owner.to_string()).fetch_one(&mut **tx).await?;
        let global = policy.effective(Uuid::nil(), "");
        let user = policy.effective(owner, "");
        for (i, caps, other) in [(0, &global, all), (1, &user, mine)] {
            if totals[i].0.saturating_add(n).saturating_add(other as u64)
                > cap(
                    caps,
                    Metric::ArchiveMib,
                    goldenhoop_store::WORKSPACE_ARCHIVE_BUDGET as u64 / MIB,
                )
                .saturating_mul(MIB)
                || totals[i].1 >= cap(caps, Metric::Artifacts, u64::MAX)
            {
                return Err(quota());
            }
        }
        if custom
            .is_some_and(|mib| totals[2].0.saturating_add(n) > (mib as u64).saturating_mul(MIB))
        {
            return Err(quota());
        }
        Ok(retain.map(|days| now().saturating_add(days.saturating_mul(STAGE_MS))))
    }

    async fn existing(&self, id: Uuid) -> R<Option<Entry>> {
        let item: Option<String> =
            sqlx::query_scalar("SELECT record FROM flow_files WHERE id=$1 AND space=$2")
                .bind(id.to_string())
                .bind(self.space.to_string())
                .fetch_optional(self.db())
                .await?;
        item.map(|s| decode(&s)).transpose()
    }
    pub(super) async fn entry(&self, id: Uuid) -> R<Entry> {
        let f = self.existing(id).await?.ok_or_else(gone)?;
        if f.id != id || f.space != self.space {
            return Err(internal());
        }
        Ok(f)
    }
    pub(super) async fn parts(&self, file: &Entry) -> R<Vec<BlobRef>> {
        let rows = sqlx::query(
            "SELECT c.blob,c.sha,c.size_bytes FROM flow_refs r JOIN flow_chunks c ON c.blob=r.blob
            WHERE c.space=$1 AND r.file_id=$2 AND c.state='ready' ORDER BY r.slot",
        )
        .bind(self.space.to_string())
        .bind(file.id.to_string())
        .fetch_all(self.db())
        .await?;
        let parts = rows
            .into_iter()
            .map(|r| {
                Ok(BlobRef {
                    id: uuid(r.try_get("blob")?)?,
                    sha256: r.try_get("sha")?,
                    size_bytes: r.try_get::<i64, _>("size_bytes")? as u64,
                })
            })
            .collect::<R<Vec<_>>>()?;
        if file.kind == FileKind::Folder
            || parts.iter().map(|p| p.size_bytes).sum::<u64>() != file.size
        {
            return Err(mismatch());
        }
        Ok(parts)
    }
    async fn new_part(&self, data: &[u8]) -> R<BlobRef> {
        let sha = digest(data);
        let id = Uuid::new_v4();
        let mut tx = writer(self.db()).await?;
        let row=sqlx::query("INSERT INTO flow_chunks(space,sha,blob,size_bytes,used_at,state) VALUES($1,$2,$3,$4,$5,'pending')
            ON CONFLICT(space,sha) DO UPDATE SET used_at=excluded.used_at WHERE flow_chunks.state<>'deleting'
            RETURNING blob,size_bytes,state")
            .bind(self.space.to_string()).bind(&sha).bind(id.to_string()).bind(data.len() as i64).bind(now())
            .fetch_optional(&mut *tx).await?.ok_or_else(busy)?;
        tx.commit().await?;
        let id = uuid(row.try_get("blob")?)?;
        if row.try_get::<i64, _>("size_bytes")? != data.len() as i64 {
            return Err(mismatch());
        }
        let reference = BlobRef {
            id,
            sha256: sha,
            size_bytes: data.len() as u64,
        };
        if row.try_get::<String, _>("state")? == "ready" {
            return Ok(reference);
        }
        let saved = self
            .hub
            .engine()?
            .blobs
            .put(id, data)
            .await
            .map_err(|_| offline())?;
        if saved != reference {
            return Err(mismatch());
        }
        let mut tx = writer(self.db()).await?;
        let changed = sqlx::query(
            "UPDATE flow_chunks SET state='ready',used_at=$1 WHERE blob=$2 AND state<>'deleting'",
        )
        .bind(now())
        .bind(id.to_string())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        if changed.rows_affected() != 1 {
            return Err(busy());
        }
        Ok(saved)
    }
    async fn staged(&self, id: Uuid) -> R<UploadSpec> {
        let raw: Option<String> = sqlx::query_scalar(
            "SELECT spec FROM flow_uploads WHERE id=$1 AND space=$2 AND actor=$3 AND expires>$4",
        )
        .bind(id.to_string())
        .bind(self.space.to_string())
        .bind(self.actor.to_string())
        .bind(now())
        .fetch_optional(self.db())
        .await?;
        decode(&raw.ok_or_else(gone)?)
    }
    pub(super) async fn begin_upload(&self, id: Uuid, spec: UploadSpec) -> R<Value> {
        checked(&spec, self.max_file().await?)?;
        if let Some(saved) = self.existing(id).await? {
            return Ok(json!({"upload":id,"missing":[],"file":saved}));
        }
        let policy = self.root.store()?.budget().await.map_err(vm::fault)?;
        let mut tx = writer(self.db()).await?;
        self.reserve(&mut tx, id, spec.size, &policy).await?;
        let count=sqlx::query("INSERT INTO flow_uploads(id,space,actor,expires,size_bytes,spec) VALUES($1,$2,$3,$4,$5,$6)
            ON CONFLICT(id) DO UPDATE SET expires=excluded.expires WHERE flow_uploads.actor=excluded.actor AND flow_uploads.spec=excluded.spec")
           .bind(id.to_string()).bind(self.space.to_string()).bind(self.actor.to_string()).bind(now()+STAGE_MS)
           .bind(spec.size as i64).bind(encode(&spec)?).execute(&mut *tx).await?;
        if count.rows_affected() != 1 {
            return Err(busy());
        }
        tx.commit().await?;
        // A CI trigger is not a project reader. Do not reveal which chunks
        // other members possess or allow a digest to stand in for their data.
        let received = self.ci_parts(id).await?;
        // The live upload manifest protects these chunks from collection.
        // A single read also avoids racing a different upload of the same
        // content with a redundant last-used write per part.
        let ready: BTreeMap<String, i64> = sqlx::query_as::<_, (String, i64)>(
            "SELECT sha,size_bytes FROM flow_chunks WHERE space=$1 AND state='ready'
              AND sha IN (SELECT jsonb_array_elements_text(CAST($2 AS jsonb)))",
        )
        .bind(self.space.to_string())
        .bind(encode(&spec.chunks)?)
        .fetch_all(self.db())
        .await?
        .into_iter()
        .collect();
        let mut missing = Vec::new();
        for (index, sha) in spec.chunks.iter().enumerate() {
            if received
                .as_ref()
                .is_some_and(|v| !v.contains(&(index as i64)))
            {
                missing.push(index);
                continue;
            }
            if ready.get(sha).copied() != Some(length(&spec, index)? as i64) {
                missing.push(index)
            }
        }
        Ok(json!({"upload":id,"missing":missing,"chunk_bytes":CHUNK_BYTES}))
    }
    async fn ci_parts(&self, id: Uuid) -> R<Option<BTreeSet<i64>>> {
        let ci: Option<String> = sqlx::query_scalar(
            "SELECT integration FROM flow_integration_receipts WHERE request=$1 AND kind='upload'",
        )
        .bind(id.to_string())
        .fetch_optional(self.db())
        .await?;
        if ci.is_none() {
            return Ok(None);
        }
        let slots: Vec<i64> = sqlx::query_scalar("SELECT slot FROM flow_ci_parts WHERE upload=$1")
            .bind(id.to_string())
            .fetch_all(self.db())
            .await?;
        Ok(Some(slots.into_iter().collect()))
    }
    pub(super) async fn chunk(&self, id: Uuid, n: usize, body: Body) -> R<()> {
        let spec = self.staged(id).await?;
        let size = length(&spec, n)?;
        let bytes = axum::body::to_bytes(body, size as usize)
            .await
            .map_err(|_| too_large())?;
        if bytes.len() as u64 != size || digest(&bytes) != spec.chunks[n] {
            return Err(mismatch());
        }
        self.write(self.role().await?)?;
        self.new_part(&bytes).await?;
        sqlx::query("INSERT INTO flow_ci_parts(upload,slot) SELECT request,$2 FROM flow_integration_receipts
            WHERE request=$1 AND kind='upload' ON CONFLICT DO NOTHING")
          .bind(id.to_string()).bind(n as i64).execute(self.db()).await?;
        Ok(())
    }
    pub(super) async fn finish_upload(&self, id: Uuid) -> R<Value> {
        if let Some(f) = self.existing(id).await? {
            return Ok(json!(f));
        }
        let _slot = self
            .hub
            .engine()?
            .inbound
            .try_acquire()
            .map_err(|_| busy())?;
        let s = self.staged(id).await?;
        if self
            .ci_parts(id)
            .await?
            .is_some_and(|slots| slots.len() != s.chunks.len())
        {
            return Err(Fault::conflict("Missing upload chunk"));
        }
        let mut parts = vec![];
        let mut hash = Sha256::new();
        for (n, sha) in s.chunks.iter().enumerate() {
            let raw: Option<String> = sqlx::query_scalar(
                "SELECT blob FROM flow_chunks WHERE space=$1 AND sha=$2 AND state='ready'",
            )
            .bind(self.space.to_string())
            .bind(sha)
            .fetch_optional(self.db())
            .await?;
            let p = BlobRef {
                id: uuid(&raw.ok_or_else(|| Fault::conflict("Missing upload chunk"))?)?,
                size_bytes: length(&s, n)?,
                sha256: sha.clone(),
            };
            hash.update(
                self.hub
                    .engine()?
                    .blobs
                    .read(&p)
                    .await
                    .map_err(|_| offline())?,
            );
            parts.push(p);
        }
        let checksum = format!("{:x}", hash.finalize());
        if s.sha256.is_some_and(|v| v != checksum) {
            return Err(mismatch());
        }
        let origin = Origin::file(id, s.path, s.version, s.commit, None);
        self.commit_file(origin, &parts, checksum)
            .await
            .map(|v| json!(v))
    }
    async fn commit_file(&self, origin: Origin, parts: &[BlobRef], sha256: String) -> R<Entry> {
        let Origin {
            id,
            path,
            version,
            commit,
            source,
            run,
            kind,
        } = origin;
        if !valid_path(&path) || !tag(&version) || !tag(&commit) {
            return Err(invalid());
        }
        let size = parts.iter().map(|p| p.size_bytes).sum::<u64>();
        if let Some(f) = self.existing(id).await? {
            if f.sha256 != sha256 || f.size != size {
                return Err(mismatch());
            }
            return Ok(f);
        }
        let budget = self.root.store()?.budget().await.map_err(vm::fault)?;
        let mut tx = writer(self.db()).await?;
        let expiry = self.reserve(&mut tx, id, size, &budget).await?;
        let expires_at = if kind == FileKind::Folder {
            None
        } else {
            expiry
        };
        let version = if version.is_empty() && kind != FileKind::Folder {
            format!("{}-{}", now(), &id.simple().to_string()[..8])
        } else {
            version
        };
        let f = Entry {
            id,
            space: self.space,
            path,
            version,
            commit,
            actor: self.actor,
            source,
            run,
            size,
            sha256,
            kind,
            created_at: now(),
            expires_at,
        };
        self.check_location(&mut tx, &f.path, kind, id).await?;
        let wrote = sqlx::query(
            "INSERT INTO flow_files(id,space,path,version,size_bytes,created,expires,record)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT DO NOTHING",
        )
        .bind(id.to_string())
        .bind(self.space.to_string())
        .bind(&f.path)
        .bind(&f.version)
        .bind(size as i64)
        .bind(f.created_at)
        .bind(expires_at)
        .bind(encode(&f)?)
        .execute(&mut *tx)
        .await?;
        if wrote.rows_affected() == 0 {
            return Err(Fault::conflict("File version already exists"));
        }
        for (slot, p) in parts.iter().enumerate() {
            let n = sqlx::query(
                "INSERT INTO flow_refs(file_id,slot,blob) SELECT $1,$2,blob FROM flow_chunks
                   WHERE space=$3 AND blob=$4 AND sha=$5 AND state='ready' FOR SHARE",
            )
            .bind(id.to_string())
            .bind(slot as i64)
            .bind(self.space.to_string())
            .bind(p.id.to_string())
            .bind(&p.sha256)
            .execute(&mut *tx)
            .await?;
            if n.rows_affected() != 1 {
                return Err(mismatch());
            }
        }
        sqlx::query("DELETE FROM flow_uploads WHERE id=$1 AND actor=$2")
            .bind(id.to_string())
            .bind(self.actor.to_string())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(f)
    }

    async fn check_location(&self, tx: &mut Tx<'_>, path: &str, kind: FileKind, id: Uuid) -> R<()> {
        // Paths are project-local logical names. Never pass them to the host FS.
        let collision: Option<String> = sqlx::query_scalar(
            "SELECT id FROM flow_files WHERE space=$1 AND id<>$2 AND
          ((path=$3 AND (version='' OR $4=1)) OR
            (version<>'' AND left($3,length(path)+1)=path||'/') OR
            ($4=0 AND left(path,length($3)+1)=$3||'/')) LIMIT 1",
        )
        .bind(self.space.to_string())
        .bind(id.to_string())
        .bind(path)
        .bind(i32::from(kind == FileKind::Folder))
        .fetch_optional(&mut **tx)
        .await?;
        if collision.is_some() {
            return Err(Fault::conflict("File and folder names conflict"));
        }
        Ok(())
    }

    pub(super) async fn write_body(
        &self,
        origin: Origin,
        body: Body,
        expected: Option<String>,
    ) -> R<Entry> {
        if let Some(entry) = self.existing(origin.id).await? {
            return Ok(entry);
        }
        if !valid_path(&origin.path) {
            return Err(invalid());
        }
        let max = self.max_file().await?;
        let mut stream = body.into_data_stream();
        let mut hash = Sha256::new();
        let mut total = 0u64;
        let mut parts = vec![];
        let mut block = Vec::with_capacity(CHUNK_BYTES);
        while let Some(data) = stream.next().await {
            let data = data.map_err(|_| mismatch())?;
            total = total.checked_add(data.len() as u64).ok_or_else(too_large)?;
            if total > max {
                return Err(too_large());
            }
            hash.update(&data);
            let mut bytes = &data[..];
            while !bytes.is_empty() {
                let len = bytes.len().min(CHUNK_BYTES - block.len());
                block.extend_from_slice(&bytes[..len]);
                bytes = &bytes[len..];
                if block.len() == CHUNK_BYTES {
                    parts.push(self.new_part(&block).await?);
                    block.clear();
                }
            }
        }
        if !block.is_empty() {
            parts.push(self.new_part(&block).await?)
        }
        let sha = format!("{:x}", hash.finalize());
        if expected.is_some_and(|v| v != sha) {
            return Err(mismatch());
        }
        self.commit_file(origin, &parts, sha).await
    }
    pub(super) async fn folder(&self, id: Uuid, path: String) -> R<Value> {
        let mut o = Origin::file(id, path, String::new(), String::new(), None);
        o.kind = FileKind::Folder;
        Ok(json!(self.commit_file(o, &[], digest(&[])).await?))
    }
    pub(super) async fn publish(
        &self,
        id: Uuid,
        source: Uuid,
        path: String,
        version: String,
        commit: String,
    ) -> R<Value> {
        if !required_name(&version) {
            return Err(bad("A build version is required"));
        }
        let file = self.entry(source).await?;
        let o = Origin::file(id, path, version, commit, Some(source));
        let parts = self.parts(&file).await?;
        Ok(json!(self.commit_file(o, &parts, file.sha256).await?))
    }
    pub(super) async fn delete_file(&self, file: Uuid) -> R<Value> {
        let mut tx = writer(self.db()).await?;
        self.lock_space(&mut tx).await?;
        let item: Option<String> =
            sqlx::query_scalar("SELECT record FROM flow_files WHERE space=$1 AND id=$2 FOR UPDATE")
                .bind(self.space.to_string())
                .bind(file.to_string())
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(data) = item {
            let item: Entry = decode(&data)?;
            if item.kind == FileKind::Folder {
                let children:i64=sqlx::query_scalar("SELECT count(*) FROM flow_files WHERE space=$1 AND left(path,length($2)+1)=$2||'/'")
                .bind(self.space.to_string()).bind(item.path).fetch_one(&mut *tx).await?;
                if children > 0 {
                    return Err(Fault::conflict("Folder is not empty"));
                }
            }
            let n=sqlx::query("DELETE FROM flow_files WHERE id=$1 AND NOT EXISTS(SELECT 1 FROM flow_pins WHERE file_id=$1)")
                .bind(file.to_string()).execute(&mut *tx).await?;
            if n.rows_affected() == 0 {
                return Err(Fault::conflict("The file is pinned by a running workflow"));
            }
        }
        tx.commit().await?;
        Ok(json!({"removed":file}))
    }
    pub(super) async fn move_file(&self, file: Uuid, path: String) -> R<Value> {
        if !valid_path(&path) {
            return Err(invalid());
        }
        let mut tx = writer(self.db()).await?;
        self.lock_space(&mut tx).await?;
        let src: Option<String> =
            sqlx::query_scalar("SELECT record FROM flow_files WHERE id=$1 AND space=$2")
                .bind(file.to_string())
                .bind(self.space.to_string())
                .fetch_optional(&mut *tx)
                .await?;
        let src: Entry = decode(&src.ok_or_else(gone)?)?;
        if path.starts_with(&format!("{}/", src.path)) {
            return Err(invalid());
        }
        let targets:Vec<String>=sqlx::query_scalar("SELECT record FROM flow_files WHERE space=$1 AND (id=$2 OR ($3=1 AND left(path,length($4)+1)=$4||'/')) ORDER BY path")
           .bind(self.space.to_string()).bind(file.to_string()).bind(i32::from(src.kind==FileKind::Folder)).bind(&src.path).fetch_all(&mut *tx).await?;
        for raw in &targets {
            let mut f: Entry = decode(raw)?;
            f.path = format!(
                "{path}{}",
                f.path.strip_prefix(&src.path).ok_or_else(internal)?
            );
            if !valid_path(&f.path) {
                return Err(invalid());
            }
            self.check_location(&mut tx, &f.path, f.kind, f.id).await?;
            let n=sqlx::query("UPDATE flow_files SET path=$1,record=$2 WHERE id=$3 AND NOT EXISTS(SELECT 1 FROM flow_pins WHERE file_id=$3)")
               .bind(&f.path).bind(encode(&f)?).bind(f.id.to_string()).execute(&mut *tx).await.map_err(|_|busy())?;
            if n.rows_affected() != 1 {
                return Err(busy());
            }
        }
        tx.commit().await?;
        Ok(json!({"moved":targets.len(),"path":path}))
    }
    pub(super) async fn file_body(&self, file: &Entry) -> R<Body> {
        let parts = self.parts(file).await?;
        let store = self.hub.engine()?.blobs.clone();
        let sha = file.sha256.clone();
        let body = async_stream::stream! {
            let mut full=Sha256::new();
            for p in parts{
                let Ok(data)=store.read(&p).await else{
                    yield Err(std::io::Error::other("Unreadable project chunk"));return
                };
                full.update(&data);
                yield Ok(Bytes::from(data))
            }
            if format!("{:x}",full.finalize())!=sha{
                yield Err(std::io::Error::other("Project file digest mismatch"))
            }
        };
        Ok(Body::from_stream(body))
    }
    pub(super) async fn download(&self, id: Uuid) -> R<Response> {
        let file = self.entry(id).await?;
        self.download_version(&file).await
    }
    pub(super) async fn download_version(&self, file: &Entry) -> R<Response> {
        let body = self.file_body(file).await?;
        self.event("download", Some(file.id), "opened").await?;
        Response::builder()
            .header(header::CACHE_CONTROL, "private, no-store")
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(header::CONTENT_DISPOSITION, "attachment")
            .header("x-content-type-options", "nosniff")
            .header(header::CONTENT_LENGTH, file.size)
            .header("x-content-sha256", &file.sha256)
            .body(body)
            .map_err(|_| internal())
    }
}

pub(super) async fn sweep(hub: &Hub) -> R<()> {
    let db = &hub.db;
    sqlx::query("DELETE FROM flow_uploads WHERE expires<=$1")
        .bind(now())
        .execute(db)
        .await?;
    sqlx::query("DELETE FROM flow_files f WHERE f.expires<=$1 AND EXISTS(SELECT 1 FROM flow_spaces p WHERE p.id=f.space AND p.lifecycle='active') AND NOT EXISTS (SELECT 1 FROM flow_pins p WHERE p.file_id=f.id)")
        .bind(now()).execute(db).await?;
    sqlx::query("DELETE FROM flow_mounts m WHERE NOT EXISTS(SELECT 1 FROM workspaces w WHERE w.id=m.workspace AND w.owner=m.actor)")
        .execute(db).await?;
    let rows:Vec<String>=sqlx::query_scalar("UPDATE flow_chunks SET state='deleting' WHERE blob IN
       (SELECT blob FROM flow_chunks c WHERE (state='deleting' OR used_at<$1)
       AND NOT EXISTS(SELECT 1 FROM flow_refs r WHERE r.blob=c.blob)
       AND NOT EXISTS(SELECT 1 FROM flow_uploads u WHERE u.space=c.space AND u.expires>$2 AND u.spec::jsonb -> 'chunks' ? c.sha)
       LIMIT 64 FOR UPDATE SKIP LOCKED) RETURNING blob")
        .bind(now()-STAGE_MS).bind(now()).fetch_all(db).await?;
    for raw in rows {
        if hub.engine()?.blobs.delete(uuid(&raw)?).await.is_ok() {
            sqlx::query("DELETE FROM flow_chunks WHERE blob=$1 AND state='deleting'")
                .bind(raw)
                .execute(db)
                .await?;
        }
    }
    Ok(())
}
