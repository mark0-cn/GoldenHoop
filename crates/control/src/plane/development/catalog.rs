//! Development catalog in the API store. Federated legacy gateways retain their separate file.
//! Archives are opaque bytes, unpacked exclusively by a new unprivileged workload.
use super::*;
use sqlx::{AnyPool, any::AnyPoolOptions};
use std::sync::Mutex;

pub(super) const MAX_ARCHIVE: usize = goldenhoop_protocol::capacity::PROJECT_ARCHIVE_BYTES;
const MAX_TOTAL: i64 = goldenhoop_store::WORKSPACE_ARCHIVE_BUDGET;
pub(crate) struct Hub {
    pub(super) workflow: std::sync::OnceLock<super::workflow::Engine>,
    pub(super) db: AnyPool,
    pub(in crate::plane) vault: Option<goldenhoop_credentials::VaultKey>,
    pub(in crate::plane) qemu: Option<goldenhoop_control::qemu::Registry>,
    pub(in crate::plane) registry: Option<goldenhoop_store::Store>,
    postgres: bool,
    pub(in crate::plane) displays: std::collections::BTreeSet<String>,
    locks: Mutex<std::collections::HashMap<Uuid, std::sync::Weak<tokio::sync::Mutex<()>>>>,
    pub(super) copies: Semaphore,
    pub(super) relays: Mutex<std::collections::HashMap<Uuid, tokio::sync::watch::Sender<()>>>,
    pub(super) connections: Arc<Semaphore>,
    pub(super) guest_web: std::sync::OnceLock<Ipv4Addr>,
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
            workflow: Default::default(),
            db,
            postgres,
            vault: None,
            qemu: None,
            registry: None,
            displays: Default::default(),
            locks: Default::default(),
            // Bound simultaneous in-memory archives by local parallelism.
            // Opening a new empty workspace does not allocate an archive.
            copies: Semaphore::new(if postgres {
                std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(4).min(8))
            } else {
                2
            }),
            relays: Default::default(),
            policies: Default::default(),
            defaults: tokio::sync::watch::channel(Arc::new(super::policy::Sources::default())).0,
            defaults_lock: tokio::sync::Mutex::new(()),
            connections: Arc::new(Semaphore::new(64)),
            guest_web: Default::default(),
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
    // Key by the complete logical ID. Unrelated tenants must not block one
    // another merely because their UUIDs share a prefix. Only operations and
    // their queued waiters own strong references to the mutex.
    pub(in crate::plane) fn workspace_lock(
        &self,
        id: Uuid,
    ) -> Result<Arc<tokio::sync::Mutex<()>>, Fault> {
        let mut locks = self.locks.lock().map_err(|_| internal())?;
        if let Some(lock) = locks.get(&id).and_then(std::sync::Weak::upgrade) {
            return Ok(lock);
        }
        locks.retain(|_, lock| lock.strong_count() > 0);
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(id, Arc::downgrade(&lock));
        Ok(lock)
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
        let changed = if let Some(store) = &self.registry {
            u64::from(
                store
                    .insert_workspace(w.id, w.owner, &w.settings.name, &encode(w)?)
                    .await
                    .map_err(super::presets::store_fault)?,
            )
        } else {
            if self.list(w.owner).await?.len() >= 64 {
                return Err(Fault::conflict("Workspace limit reached"));
            }
            sqlx::query("INSERT INTO workspaces(id,owner,name,record) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
                .bind(w.id.to_string())
                .bind(w.owner.to_string())
                .bind(&w.settings.name)
                .bind(encode(w)?)
                .execute(&self.db)
                .await?
                .rows_affected()
        };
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
    // A legacy restore can point at an older revision. Promote that content
    // before starting another generation so the next agent save still advances
    // the revision by exactly one, without reusing or overwriting any version.
    pub(super) async fn promote_selected(&self, w: &mut Workspace) -> Result<(), Fault> {
        if w.version <= 0
            || w.sandbox.is_some()
            || w.settings.machine
            || w.settings.memory
            || w.settings.temporary
        {
            return Ok(());
        }
        let latest: i64 =
            sqlx::query_scalar("SELECT COALESCE(MAX(version),0) FROM revisions WHERE id=$1")
                .bind(w.id.to_string())
                .fetch_one(&self.db)
                .await?;
        if latest < w.version {
            return Err(missing());
        }
        if latest > w.version {
            let bytes = self.archive(w).await?;
            w.agent_save = None;
            self.commit(w, bytes).await?;
        }
        Ok(())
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
        let current: Option<String> =
            sqlx::query_scalar("SELECT record FROM workspaces WHERE id=$1 AND owner=$2")
                .bind(w.id.to_string())
                .bind(w.owner.to_string())
                .fetch_optional(&mut *tx)
                .await?;
        let current = current.ok_or_else(missing)?;
        let stored = decode(&current)?;
        if stored.version != w.version
            || stored.generation != w.generation
            || stored.lease != w.lease
            || stored.sandbox != w.sandbox
        {
            return Err(Fault::conflict("Workspace version changed before save"));
        }
        let head: i64 =
            sqlx::query_scalar("SELECT COALESCE(MAX(version),0) FROM revisions WHERE id=$1")
                .bind(w.id.to_string())
                .fetch_one(&mut *tx)
                .await?;
        let version = head.checked_add(1).ok_or_else(internal)?;
        let env = w.charge_scope().template;
        let retain = if self.postgres {
            let plan = goldenhoop_store::capacity::budget(&mut tx)
                .await
                .map_err(|_| internal())?;
            let caps = plan.effective(w.owner, &env);
            goldenhoop_protocol::capacity::limit(
                &caps,
                goldenhoop_protocol::capacity::Metric::Versions,
                3,
            ) as i64
        } else {
            3
        };
        if retain == 0 {
            return Err(Fault(
                StatusCode::TOO_MANY_REQUESTS,
                "Version retention disabled by policy",
            ));
        }
        let through = version.saturating_sub(retain);
        // The checked total includes this write and excludes only rows removed
        // within this exact transaction. No early eviction on an aborted save.
        if self.postgres {
            let evicted:i64=sqlx::query_scalar("SELECT CAST(COALESCE(sum(length(archive)),0) AS BIGINT) FROM revisions WHERE id=$1 AND version<=$2")
                .bind(w.id.to_string()).bind(through).fetch_one(&mut *tx).await?;
            goldenhoop_store::capacity::check_project(
                &mut tx,
                w.owner,
                &env,
                false,
                archive.len() as u64,
                evicted as u64,
            )
            .await
            .map_err(super::presets::store_fault)?;
        } else {
            let used:i64=sqlx::query_scalar("SELECT COALESCE(sum(length(archive)),0) FROM revisions WHERE NOT (id=$1 AND version<=$2)")
                .bind(w.id.to_string()).bind(through).fetch_one(&mut *tx).await?;
            if used.saturating_add(archive.len() as i64) > MAX_TOTAL {
                return Err(too_large());
            }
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
            .bind(through)
            .execute(&mut *tx)
            .await?;
        let mut next = w.clone();
        next.version = version;
        next.saved_at = Some(now);
        let updated =
            sqlx::query("UPDATE workspaces SET record=$1 WHERE id=$2 AND owner=$3 AND record=$4")
                .bind(encode(&next)?)
                .bind(w.id.to_string())
                .bind(w.owner.to_string())
                .bind(&current)
                .execute(&mut *tx)
                .await?;
        if updated.rows_affected() != 1 {
            return Err(Fault::conflict("Workspace was updated during save"));
        }
        tx.commit().await?;
        *w = next;
        Ok(())
    }
    pub(super) async fn remove(&self, w: &Workspace) -> Result<(), Fault> {
        if w.settings.vm() && (w.settings.project_mib.is_some() || w.settings.memory) {
            if w.sandbox.is_some() {
                return Err(Fault::conflict("Stop the QEMU guest first"));
            }
            self.qemu
                .as_ref()
                .ok_or_else(missing)?
                .delete_windows(w.id, w.owner)
                .map_err(vm::fault)?;
        }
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
    async fn concurrent_workspaces_with_the_same_prefix_do_not_share_a_lock() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("gate.db");
        std::fs::write(&path, []).unwrap();
        let hub = Hub::start(&path, Uuid::new_v4(), Ipv4Addr::LOCALHOST)
            .await
            .unwrap();
        let id = Uuid::from_u128(1);
        let other = Uuid::from_u128(2);
        let first = hub.workspace_lock(id).unwrap().lock_owned().await;
        let second = hub.workspace_lock(other).unwrap().try_lock_owned().unwrap();
        assert!(hub.workspace_lock(id).unwrap().try_lock_owned().is_err());
        drop((first, second));
        let _again = hub.workspace_lock(id).unwrap().try_lock_owned().unwrap();
        assert_eq!(hub.locks.lock().unwrap().len(), 1);
        hub.db.close().await;
    }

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
        let mut selected = saved.clone();
        selected.version = 2;
        hub.update(&selected).await.unwrap();
        let mut stale = saved.clone();
        assert!(hub.commit(&mut stale, vec![1; 128]).await.is_err());
        hub.promote_selected(&mut selected).await.unwrap();
        assert_eq!(selected.version, 5);
        assert_eq!(hub.archive(&selected).await.unwrap(), vec![2; 128]);
        hub.commit(&mut selected, vec![6; 128]).await.unwrap();
        assert_eq!(selected.version, 6);
        assert_eq!(hub.revisions(selected.id).await.unwrap().len(), 3);
        let saved = selected;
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
