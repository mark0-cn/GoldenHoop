//! Bounded worker leases allow one global viewer limit across worker roles.
//! Normal disconnect removes the lease; a lost worker stops being charged
//! even if no one can send its final websocket close notification.
use super::*;
const LIFETIME: i64 = 60;
const PREFIX: &str = "capacity-viewer.";
#[derive(Deserialize, Serialize)]
struct Session {
    owner: Uuid,
    template: String,
    expires: i64,
    #[serde(default)]
    sandbox: Uuid,
    #[serde(default = "view")]
    metric: Metric,
}
fn view() -> Metric {
    Metric::Viewers
}

pub(super) async fn count(
    c: &mut sqlx::AnyConnection,
    total: &mut Totals,
) -> Result<Vec<String>, ApiError> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT key,value FROM meta WHERE key LIKE 'capacity-viewer.%'")
            .fetch_all(c)
            .await
            .map_err(db)?;
    let now = Utc::now().timestamp();
    let mut expired = vec![];
    for (key, data) in rows {
        let entry: Session = decode(&data)?;
        if entry.expires <= now {
            expired.push(key);
            continue;
        }
        for usage in [
            &mut total.installation,
            total.owners.entry(entry.owner).or_default(),
            total.templates.entry(entry.template).or_default(),
        ] {
            match entry.metric {
                Metric::Transfers => usage.transfers += 1,
                Metric::Previews => usage.previews += 1,
                Metric::Viewers => usage.viewers += 1,
                _ => return Err(internal()),
            }
        }
    }
    Ok(expired)
}

impl Store {
    pub async fn reserve_viewer(&self, id: Uuid) -> Result<Option<Uuid>, ApiError> {
        self.reserve_lease(id, Metric::Viewers, LIFETIME).await
    }
    /// Return an expiring reference. The browser never receives this key.
    pub async fn reserve_preview(&self, id: Uuid, ttl: i64) -> Result<Option<Uuid>, ApiError> {
        if !(1..=601).contains(&ttl) {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "Invalid preview lifetime",
            ));
        }
        self.reserve_lease(id, Metric::Previews, ttl).await
    }
    pub async fn release_preview(&self, sandbox: Uuid, lease: Uuid) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        let key = format!("{PREFIX}{lease}");
        let Some(session) = read::<Session>(&mut tx, &key).await? else {
            return Ok(());
        };
        if session.sandbox != sandbox || session.metric != Metric::Previews {
            return Err(not_found("preview"));
        }
        sqlx::query("DELETE FROM meta WHERE key=$1")
            .bind(key)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        tx.commit().await.map_err(db)
    }
    async fn reserve_lease(
        &self,
        id: Uuid,
        metric: Metric,
        ttl: i64,
    ) -> Result<Option<Uuid>, ApiError> {
        let mut tx = self.begin_write().await?;
        let b = budget(&mut tx).await?;
        if b.inactive() {
            return Ok(None);
        }
        let scope = charged(&mut tx, id).await?;
        let owner = scope.as_ref().map_or(Uuid::nil(), |s| s.owner);
        let template = scope.map(|s| s.template).unwrap_or_default();
        let mut total = Totals::default();
        for key in count(&mut tx, &mut total).await? {
            sqlx::query("DELETE FROM meta WHERE key=$1")
                .bind(key)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        // Continue access to existing workloads while the inventory is stale,
        // subject to the prior node budget and all explicit ceilings.
        let mut b = b;
        if let Some(s) = &b.observation
            && !b.automatic.contains_key(&metric)
        {
            b.automatic.insert(
                metric,
                match metric {
                    Metric::Transfers => (s.cpu_millis / 1000).max(1),
                    _ => ((s.cpu_millis / 250).min(s.memory_mib / 96)).max(1),
                },
            );
        }
        total.check(&b, owner, &template, metric, 1)?;
        let handle = Uuid::new_v4();
        write(
            &mut tx,
            &format!("{PREFIX}{handle}"),
            &Session {
                owner,
                template,
                metric,
                sandbox: id,
                expires: Utc::now().timestamp() + ttl,
            },
        )
        .await?;
        tx.commit().await.map_err(db)?;
        Ok(Some(handle))
    }
    pub async fn renew_viewer(&self, id: Uuid) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        let key = format!("{PREFIX}{id}");
        let now = Utc::now().timestamp();
        let mut session = read::<Session>(&mut tx, &key)
            .await?
            .filter(|r| r.expires > now)
            .ok_or_else(|| conflict("Desktop lease expired"))?;
        session.expires = now + LIFETIME;
        write(&mut tx, &key, &session).await?;
        tx.commit().await.map_err(db)
    }
    pub async fn release_viewer(&self, id: Uuid) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        sqlx::query("DELETE FROM meta WHERE key=$1")
            .bind(format!("{PREFIX}{id}"))
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        tx.commit().await.map_err(db)
    }
}

pub struct Transient {
    db: Store,
    id: Uuid,
    renew: Option<tokio::task::JoinHandle<()>>,
}
impl Drop for Transient {
    fn drop(&mut self) {
        if let Some(job) = self.renew.take() {
            job.abort();
        }
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let db = self.db.clone();
            let id = self.id;
            rt.spawn(async move {
                let _ = db.release_viewer(id).await;
            });
        }
    }
}
impl Store {
    /// Charge HTTP and resumable transfers to the same owner until the
    /// response body (including abort cleanup) is dropped.
    pub async fn reserve_transfer(&self, id: Uuid) -> Result<Option<Transient>, ApiError> {
        let Some(ticket) = self.reserve_lease(id, Metric::Transfers, LIFETIME).await? else {
            return Ok(None);
        };
        let db = self.clone();
        let renew = tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                if db.renew_viewer(ticket).await.is_err() {
                    break;
                }
            }
        });
        Ok(Some(Transient {
            db: self.clone(),
            id: ticket,
            renew: Some(renew),
        }))
    }
    pub async fn preview_slot(
        &self,
        id: Uuid,
        seconds: i64,
    ) -> Result<Option<std::sync::Arc<Transient>>, ApiError> {
        Ok(self.reserve_preview(id, seconds).await?.map(|id| {
            std::sync::Arc::new(Transient {
                db: self.clone(),
                id,
                renew: None,
            })
        }))
    }
}
