//! Development catalog in the API store. Federated legacy gateways retain their separate file.
//! Archives are opaque bytes, unpacked exclusively by a new unprivileged workload.
use super::*;
use sqlx::{AnyPool, any::AnyPoolOptions};
use std::sync::Mutex;

pub(super) const MAX_ARCHIVE: usize = 256 * 1024 * 1024;
const MAX_TOTAL: i64 = goldenhoop_store::WORKSPACE_ARCHIVE_BUDGET;
pub(crate) struct Hub {
    pub(super) db: AnyPool,
    pub(in crate::plane) vault: Option<goldenhoop_credentials::VaultKey>,
    pub(in crate::plane) qemu: Option<goldenhoop_control::qemu::Registry>,
    pub(in crate::plane) registry: Option<goldenhoop_store::Store>,
    postgres: bool,
    pub(in crate::plane) displays: std::collections::BTreeSet<String>,
    pub(super) locks: [tokio::sync::Mutex<()>; 64],
    pub(super) copies: Semaphore,
    pub(super) relays: Mutex<std::collections::HashMap<Uuid, tokio::sync::watch::Sender<()>>>,
    pub(super) connections: Arc<Semaphore>,
    pub(super) policies: Mutex<std::collections::HashMap<Uuid, Arc<super::policy::Policy>>>,
    pub(super) floor: Arc<goldenhoop_egress::ProtectedDestinations>,
    pub(super) defaults: tokio::sync::watch::Sender<Arc<super::policy::Sources>>,
    pub(super) defaults_lock: tokio::sync::Mutex<()>,
}

impl Hub {
    pub(crate) async fn start(path: &Path, group: Uuid, bind: Ipv4Addr) -> Result<Self, Error> {
        let file = path.with_extension("development.sqlite");
        if file == path {
            return Err("workspace database conflicts with routing metadata".into());
        }
        let mut create = std::fs::OpenOptions::new();
        create.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            create.mode(0o600);
        }
        match create.open(&file) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        let metadata = std::fs::symlink_metadata(&file)?;
        if !metadata.is_file() {
            return Err("invalid workspace database".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.mode() & 0o077 != 0
                || metadata.nlink() != 1
                || metadata.uid() != std::fs::metadata(path)?.uid()
            {
                return Err("invalid workspace database owner, link count or mode".into());
            }
        }
        sqlx::any::install_default_drivers();
        let url = reqwest::Url::from_file_path(file.canonicalize()?)
            .map_err(|_| "invalid development path")?;
        let db = AnyPoolOptions::new()
            .max_connections(3)
            .after_connect(|conn, _| {
                Box::pin(async move {
                    sqlx::raw_sql(
                        "PRAGMA foreign_keys=ON;PRAGMA busy_timeout=10000;PRAGMA journal_mode=WAL;",
                    )
                    .execute(conn)
                    .await?;
                    Ok(())
                })
            })
            .connect(&format!("sqlite://{}?mode=rw", url.path()))
            .await?;
        let hub = Self::from_db(db, false, bind)?;
        hub.initialize_sqlite(group).await?;
        Ok(hub)
    }
    pub(crate) fn shared(store: &goldenhoop_store::Store, bind: Ipv4Addr) -> Result<Self, Error> {
        Self::from_db(store.development_catalog()?, true, bind)
    }
    fn from_db(db: AnyPool, postgres: bool, bind: Ipv4Addr) -> Result<Self, Error> {
        let floor =
            goldenhoop_egress::ProtectedDestinations::new(goldenhoop_egress::DestinationScope {
                control_addresses: vec![bind.into()],
                ..Default::default()
            })
            .map_err(|_| "invalid development gateway address")?;
        Ok(Self {
            db,
            postgres,
            vault: None,
            qemu: None,
            registry: None,
            displays: Default::default(),
            locks: std::array::from_fn(|_| tokio::sync::Mutex::new(())),
            copies: Semaphore::new(2),
            relays: Default::default(),
            policies: Default::default(),
            defaults: tokio::sync::watch::channel(Arc::new(super::policy::Sources::default())).0,
            defaults_lock: tokio::sync::Mutex::new(()),
            connections: Arc::new(Semaphore::new(64)),
            floor: Arc::new(floor),
        })
    }
    async fn initialize_sqlite(&self, group: Uuid) -> Result<(), Error> {
        let hub = self;
        sqlx::raw_sql("CREATE TABLE IF NOT EXISTS identity(id INTEGER PRIMARY KEY CHECK(id=1),installation TEXT NOT NULL);
 CREATE TABLE IF NOT EXISTS workspaces(id TEXT PRIMARY KEY,owner TEXT NOT NULL,name TEXT NOT NULL,sandbox TEXT UNIQUE,record TEXT NOT NULL,UNIQUE(owner,name));
 CREATE TABLE IF NOT EXISTS revisions(id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,version INTEGER NOT NULL,sha TEXT NOT NULL,created TEXT NOT NULL,archive BLOB NOT NULL,PRIMARY KEY(id,version));").execute(&hub.db).await?;
        sqlx::query("INSERT OR IGNORE INTO identity VALUES(1,?)")
            .bind(group.to_string())
            .execute(&hub.db)
            .await?;
        let saved: String = sqlx::query_scalar("SELECT installation FROM identity WHERE id=1")
            .fetch_one(&hub.db)
            .await?;
        if saved != group.to_string() {
            return Err("workspace installation identity mismatch".into());
        }
        Ok(())
    }
    pub(super) async fn list(&self, owner: Uuid) -> Result<Vec<Workspace>, Fault> {
        let rows: Vec<String> =
            sqlx::query_scalar("SELECT record FROM workspaces WHERE owner=$1 ORDER BY name")
                .bind(owner.to_string())
                .fetch_all(&self.db)
                .await?;
        rows.iter().map(|s| decode(s)).collect()
    }
    pub(super) async fn read(&self, owner: Uuid, id: Uuid) -> Result<Workspace, Fault> {
        let raw: Option<String> =
            sqlx::query_scalar("SELECT record FROM workspaces WHERE id=$1 AND owner=$2")
                .bind(id.to_string())
                .bind(owner.to_string())
                .fetch_optional(&self.db)
                .await?;
        let value = decode(&raw.ok_or_else(missing)?)?;
        if value.owner != owner || value.id != id {
            return Err(missing());
        }
        Ok(value)
    }
    pub(super) async fn attached(&self, sid: Uuid) -> Result<Option<Workspace>, Fault> {
        // The original desktop ID remains the grant anchor after hibernation.
        let query = if self.postgres {
            "SELECT w.record FROM workspaces w WHERE w.sandbox=$1 OR EXISTS (
               SELECT 1 FROM desktop_workspace_generations d WHERE d.sandbox_id=$1 AND d.workspace_id=w.sandbox)"
        } else {
            "SELECT record FROM workspaces WHERE sandbox=$1"
        };
        let raw: Option<String> = sqlx::query_scalar(query)
            .bind(sid.to_string())
            .fetch_optional(&self.db)
            .await?;
        raw.as_deref().map(decode).transpose()
    }
    pub(super) async fn insert(&self, w: &Workspace) -> Result<Workspace, Fault> {
        if self.list(w.owner).await?.len() >= 64 {
            return Err(Fault::conflict("Workspace limit reached"));
        }
        let changed =
            sqlx::query("INSERT INTO workspaces(id,owner,name,record) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
                .bind(w.id.to_string())
                .bind(w.owner.to_string())
                .bind(&w.settings.name)
                .bind(encode(w)?)
                .execute(&self.db)
                .await?
                .rows_affected();
        if changed == 0 {
            let existing = self
                .list(w.owner)
                .await?
                .into_iter()
                .find(|s| s.settings.name == w.settings.name)
                .ok_or_else(missing)?;
            if existing.settings != w.settings {
                return Err(Fault::conflict(
                    "A workspace with this name has different settings",
                ));
            }
            return Ok(existing);
        }
        Ok(w.clone())
    }
    pub(super) async fn update(&self, w: &Workspace) -> Result<(), Fault> {
        let rows =
            sqlx::query("UPDATE workspaces SET sandbox=$1,record=$2 WHERE id=$3 AND owner=$4")
                .bind(w.sandbox.map(|s| s.to_string()))
                .bind(encode(w)?)
                .bind(w.id.to_string())
                .bind(w.owner.to_string())
                .execute(&self.db)
                .await?
                .rows_affected();
        if rows != 1 {
            return Err(missing());
        }
        Ok(())
    }
    pub(super) async fn archive_usage(&self, owner: Uuid) -> Result<i64, Fault> {
        let bytes:i64=sqlx::query_scalar("SELECT COALESCE(sum(length(r.archive)),0) FROM revisions r JOIN workspaces w ON r.id=w.id WHERE w.owner=$1")
            .bind(owner.to_string()).fetch_one(&self.db).await?;
        Ok(bytes)
    }
    pub(super) async fn revisions(&self, id: Uuid) -> Result<Vec<Value>, Fault> {
        let rows:Vec<(i64,String,String,i64)>=sqlx::query_as("SELECT version,sha,created,CAST(length(archive) AS BIGINT) FROM revisions WHERE id=$1 ORDER BY version DESC")
 .bind(id.to_string()).fetch_all(&self.db).await?;
        Ok(rows.into_iter().map(|(version,sha,created,size)|json!({"version":version,"sha256":sha,"created_at":created,"bytes":size})).collect())
    }
    pub(super) async fn archive(&self, w: &Workspace) -> Result<Vec<u8>, Fault> {
        let (sum, body): (String, Vec<u8>) = sqlx::query_as(
            "SELECT sha,archive FROM revisions WHERE id=$1 AND version=$2 AND length(archive)<=$3",
        )
        .bind(w.id.to_string())
        .bind(w.version)
        .bind(MAX_ARCHIVE as i64)
        .fetch_optional(&self.db)
        .await?
        .ok_or_else(missing)?;
        if digest(&body) != sum {
            return Err(Fault::conflict("Workspace checksum mismatch"));
        }
        Ok(body)
    }
    pub(super) async fn commit(&self, w: &mut Workspace, archive: Vec<u8>) -> Result<(), Fault> {
        if archive.is_empty() || archive.len() > MAX_ARCHIVE {
            return Err(too_large());
        }
        let mut tx = self
            .db
            .begin_with(if self.postgres {
                "BEGIN ISOLATION LEVEL READ COMMITTED"
            } else {
                "BEGIN IMMEDIATE"
            })
            .await?;
        if self.postgres {
            // Serialize the global archive budget and the next version together.
            sqlx::query("LOCK TABLE revisions IN SHARE ROW EXCLUSIVE MODE")
                .execute(&mut *tx)
                .await?;
        }
        let used: i64 =
            sqlx::query_scalar("SELECT COALESCE(sum(length(archive)),0) FROM revisions")
                .fetch_one(&mut *tx)
                .await?;
        if used + archive.len() as i64 > MAX_TOTAL {
            return Err(too_large());
        }
        let version: i64 =
            sqlx::query_scalar("SELECT COALESCE(MAX(version),0)+1 FROM revisions WHERE id=$1")
                .bind(w.id.to_string())
                .fetch_one(&mut *tx)
                .await?;
        if version != w.version.checked_add(1).ok_or_else(internal)? {
            return Err(Fault::conflict("Workspace version changed before save"));
        }
        let now = chrono::Utc::now().to_rfc3339();
        let hash = digest(&archive);
        sqlx::query("INSERT INTO revisions VALUES($1,$2,$3,$4,$5)")
            .bind(w.id.to_string())
            .bind(version)
            .bind(hash)
            .bind(&now)
            .bind(archive)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM revisions WHERE id=$1 AND version<=$2")
            .bind(w.id.to_string())
            .bind(version - 3)
            .execute(&mut *tx)
            .await?;
        w.version = version;
        w.saved_at = Some(now);
        sqlx::query("UPDATE workspaces SET record=$1 WHERE id=$2")
            .bind(encode(w)?)
            .bind(w.id.to_string())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
    pub(super) async fn remove(&self, w: &Workspace) -> Result<(), Fault> {
        if w.settings.machine {
            if w.sandbox.is_some() {
                return Err(Fault::conflict("Stop the QEMU guest first"));
            }
            self.qemu
                .as_ref()
                .ok_or_else(missing)?
                .delete_system(w.id)
                .await
                .map_err(vm::fault)?;
        }
        let n = sqlx::query("DELETE FROM workspaces WHERE id=$1 AND owner=$2 AND sandbox IS NULL")
            .bind(w.id.to_string())
            .bind(w.owner.to_string())
            .execute(&self.db)
            .await?
            .rows_affected();
        if n != 1 {
            return Err(Fault::conflict("Close the workspace first"));
        }
        Ok(())
    }
}
pub(super) fn encode(w: &Workspace) -> Result<String, Fault> {
    serde_json::to_string(w).map_err(|_| internal())
}
fn decode(raw: &str) -> Result<Workspace, Fault> {
    serde_json::from_str(raw).map_err(|_| internal())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn committed_revisions_follow_the_authorized_owner_across_restarts() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("router.db");
        std::fs::write(&path, []).unwrap();
        let owner = Uuid::new_v4();
        let hub = Hub::start(&path, owner, Ipv4Addr::LOCALHOST).await.unwrap();
        let spec: Settings = serde_json::from_value(
            json!({"name":"app","environment":"python","network":"allowlist"}),
        )
        .unwrap();
        let mut w = hub
            .insert(&Workspace::new(owner, spec.clone()))
            .await
            .unwrap();
        let replay = hub.insert(&Workspace::new(owner, spec)).await.unwrap();
        assert_eq!(w.id, replay.id);
        assert!(hub.read(Uuid::new_v4(), w.id).await.is_err());
        let update = json!({"expected_revision":0,"add":["Example.org"]});
        let _ = hub
            .hosts(&mut w, Method::PUT, update.clone())
            .await
            .unwrap();
        assert!(hub.hosts(&mut w, Method::PUT, update).await.is_err());
        for n in 1..=4 {
            hub.commit(&mut w, vec![n; 128]).await.unwrap()
        }
        assert_eq!(hub.revisions(w.id).await.unwrap().len(), 3);
        hub.db.close().await;
        let hub = Hub::start(&path, owner, Ipv4Addr::LOCALHOST).await.unwrap();
        let saved = hub.read(owner, w.id).await.unwrap();
        assert_eq!(saved.version, 4);
        assert!(saved.extra_hosts.contains("example.org"));
        assert_eq!(hub.archive(&saved).await.unwrap(), vec![4; 128]);
        sqlx::query("UPDATE revisions SET sha='invalid'")
            .execute(&hub.db)
            .await
            .unwrap();
        assert!(hub.archive(&saved).await.is_err());
        hub.remove(&w).await.unwrap();
        assert!(hub.revisions(w.id).await.unwrap().is_empty());
        hub.db.close().await;
    }
}
