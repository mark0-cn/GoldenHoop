//! A project is indexed by its volume. The attachment ledger owns exclusivity and history.
//! No command, environment secret or mount provider handle is copied to this registry.
use super::*;
impl Store {
    /// Atomically claim a human-readable definition. A replay may not change the pinned image.
    pub async fn register_project(
        &self,
        volume: Uuid,
        spec: &ProjectSpec,
    ) -> Result<Project, ApiError> {
        if [&spec.name, &spec.organization]
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 150 || s.chars().any(char::is_control))
            || spec.image.is_empty()
            || spec.image.len() > 1024
            || !spec.image.bytes().all(|b| b.is_ascii_graphic())
            || spec.ttl_seconds == 0
            || spec.cpu_millis == 0
            || spec.memory_mib == 0
        {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "invalid project settings",
            ));
        }
        let mut tx = self.begin_write().await?;
        let stored = volumes::read_volume(&mut tx, volume, self.installation_id).await?;
        if stored.phase != VolumeState::Ready || stored.delete_requested {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "project volume must be ready",
            ));
        }
        let name = format!("project-v1.{volume}");
        let data = encode(spec)?;
        sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2) ON CONFLICT(key) DO NOTHING")
            .bind(&name)
            .bind(&data)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        let found: String = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
            .bind(name)
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
        if found != data {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "volume already belongs to another project definition",
            ));
        }
        tx.commit().await.map_err(db)?;
        self.project(volume).await
    }

    /// Project costs count observed reserved capacity, including failed launches.
    pub async fn project(&self, id: Uuid) -> Result<Project, ApiError> {
        let raw: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
            .bind(format!("project-v1.{id}"))
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        let spec: ProjectSpec = decode(&raw.ok_or_else(|| not_found("project"))?)?;
        let volume = self.managed_volume(id).await?.public();
        let mut p = Project {
            id,
            spec,
            volume,
            active_sandbox: None,
            sessions: 0,
            cpu_millis_seconds: 0,
            memory_mib_seconds: 0,
        };
        let sessions=sqlx::query("SELECT s.payload,a.closed FROM managed_volume_attachments a JOIN sandboxes s ON s.id=a.target_id WHERE a.volume_id=$1 AND a.mount_name='project'")
            .bind(id.to_string()).fetch_all(&self.pool).await.map_err(db)?;
        let now = Utc::now();
        for row in sessions {
            let sandbox: Sandbox = decode(row.try_get("payload").map_err(db)?)?;
            let closed = row.try_get::<DbFlag, _>("closed").map_err(db)?.0;
            if !closed && p.active_sandbox.replace(sandbox.id).is_some() {
                return Err(internal());
            }
            let end = if closed {
                sandbox.observed_at.unwrap_or(sandbox.created_at)
            } else {
                now
            };
            let seconds = (end.min(sandbox.expires_at) - sandbox.created_at)
                .num_seconds()
                .max(0) as u64;
            p.sessions += 1;
            p.cpu_millis_seconds = p
                .cpu_millis_seconds
                .saturating_add(seconds.saturating_mul(sandbox.resources.cpu_millis.into()));
            p.memory_mib_seconds = p
                .memory_mib_seconds
                .saturating_add(seconds.saturating_mul(sandbox.resources.memory_bytes >> 20));
        }
        Ok(p)
    }

    /// List only persisted project definitions. Deleted volumes remain visible in history.
    pub async fn projects(&self, after: Option<Uuid>, limit: u32) -> Result<ProjectPage, ApiError> {
        if !(1..=100).contains(&limit) {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "page limit must be 1..100",
            ));
        }
        let keys: Vec<String> = sqlx::query_scalar(
            "SELECT key FROM meta WHERE key>$1 AND key<'project-v1/' ORDER BY key LIMIT $2",
        )
        .bind(format!("project-v1.{}", after.unwrap_or_default()))
        .bind(i64::from(limit) + 1)
        .fetch_all(&self.pool)
        .await
        .map_err(db)?;
        let mut items = Vec::new();
        for key in keys.iter().take(limit as usize) {
            let id =
                Uuid::parse_str(key.trim_start_matches("project-v1.")).map_err(|_| internal())?;
            items.push(self.project(id).await?);
        }
        let next_cursor = if keys.len() > items.len() {
            items.last().map(|p| p.id)
        } else {
            None
        };
        Ok(ProjectPage { items, next_cursor })
    }
}
