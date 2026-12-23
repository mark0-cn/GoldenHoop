//! Consistent recovery sets for a quiesced GoldenHoop installation.
use super::{CliResult, print_json};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

mod archive;
mod database;
mod files;
mod gateway;
mod systems;

#[derive(clap::Args)]
pub(super) struct Options {
    /// Installation-specific YAML or JSON recovery configuration.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    action: Action,
}

#[derive(clap::Subcommand)]
enum Action {
    /// Incrementally archive or materialize a quiesced disk or image file.
    Archive(archive::Archive),
    /// Capture data after stopping writes on the installation and volumes.
    Create {
        /// Confirm that the API, workers, guests and other writers are stopped.
        #[arg(long, required = true)]
        quiesced: bool,
    },
    /// List manifests in this installation's private repository.
    List,
    /// Recheck every file and the original database identity.
    Verify { id: String },
    /// Verify every member of a stopped unified deployment against the same gateway snapshot.
    VerifySet {
        id: String,
        #[arg(long)]
        peer_config: Vec<PathBuf>,
        #[arg(long)]
        peer_id: Vec<String>,
    },
    /// Stage recovery into a new directory without replacing live data.
    Restore {
        id: String,
        #[arg(long)]
        destination: PathBuf,
    },
    /// Materialize, verify and remove a separate recovery copy.
    Drill {
        /// A manifest ID. Omit to exercise the most recent backup.
        id: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    installation_id: Uuid,
    repository: PathBuf,
    sqlite: Option<PathBuf>,
    gateway_owner: Option<PathBuf>,
    postgres: Option<database::Postgres>,
    directories: BTreeMap<String, PathBuf>,
    #[serde(default)]
    system_disks: BTreeMap<Uuid, systems::Volume>,
    s3: Option<S3>,
    #[serde(default)]
    witnesses: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct S3 {
    endpoint: String,
    region: String,
    bucket: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u8,
    installation_id: Uuid,
    created_at: chrono::DateTime<chrono::Utc>,
    database: database::Observation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gateway: Option<gateway::Receipt>,
    object_binding: Option<String>,
    entries: files::Inventory,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    system_disks: BTreeMap<Uuid, systems::Receipt>,
}

impl Config {
    fn load(file: &Path) -> CliResult<Self> {
        let config: Self = serde_yaml_ng::from_slice(&files::bounded(file, 1024 * 1024)?)?;
        if config.installation_id.is_nil()
            || config.sqlite.is_some() == config.postgres.is_some()
            || !config.directories.contains_key("config")
            || config.directories.keys().any(|name| {
                name.is_empty()
                    || name.len() > 80
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
        {
            return Err("expected an installation UUID, exactly one database backend and named directories including config".into());
        }
        files::private_root(&config.repository)?;
        Ok(config)
    }

    async fn create(&self) -> CliResult<String> {
        let before = database::observe(self).await?;
        let temp = files::stage(&self.repository, ".creating-")?;
        let payload = temp.path().join("payload");
        fs::create_dir(&payload)?;
        for (name, source) in &self.directories {
            files::disjoint(source, &self.repository)?;
            files::copy(source, &payload.join("directories").join(name))?;
        }
        let system_disks = systems::capture(&self.system_disks, &self.repository, &payload)?;
        let gateway = if let Some(owner) = &self.gateway_owner {
            Some(gateway::capture(owner, &payload, self.installation_id).await?)
        } else {
            None
        };
        database::capture(self, &payload).await?;
        let mut object_binding = None;
        if let Some(s3) = &self.s3 {
            use goldenhoop_artifacts::{BlobStore, S3Config};
            let blobs = BlobStore::s3(
                S3Config {
                    endpoint: s3.endpoint.clone(),
                    bucket: s3.bucket.clone(),
                    region: s3.region.clone(),
                    access_key_id: std::env::var("GOLDENHOOP_ARTIFACT_ACCESS_KEY")?,
                    secret_access_key: std::env::var("GOLDENHOOP_ARTIFACT_SECRET_KEY")?,
                    session_token: std::env::var("GOLDENHOOP_ARTIFACT_SESSION_TOKEN").ok(),
                },
                self.installation_id,
            )?;
            blobs.export_offline(&payload.join("objects")).await?;
            object_binding = Some(blobs.binding().to_owned());
        }
        if before != database::observe(self).await? {
            return Err("database changed during backup".into());
        }
        let manifest = Manifest {
            format: if system_disks.is_empty() { 1 } else { 2 },
            system_disks,
            installation_id: self.installation_id,
            created_at: chrono::Utc::now(),
            database: before,
            gateway,
            object_binding,
            entries: files::inventory(&payload)?,
        };
        for (name, source) in &self.directories {
            if files::inventory(source)?
                != files::inventory(&payload.join("directories").join(name))?
            {
                return Err(format!("source changed during backup: {name}").into());
            }
        }
        if let Some(source) = &self.sqlite
            && files::digest(source)? != files::digest(&payload.join("metadata.sqlite"))?
        {
            return Err("SQLite changed during backup".into());
        }
        if let (Some(owner), Some(expected)) = (&self.gateway_owner, &manifest.gateway) {
            gateway::check_source(owner, expected).await?;
        }
        self.validate(&payload, &manifest, false).await?;
        let data = serde_json::to_vec_pretty(&manifest)?;
        let id = format!("{:x}", Sha256::digest(&data));
        files::write(&temp.path().join("manifest.json"), &data)?;
        files::publish(temp, &self.repository.join(&id))?;
        Ok(id)
    }

    fn manifest(&self, id: &str) -> CliResult<Manifest> {
        if !files::valid_id(id) {
            return Err("use the 64-character backup ID".into());
        }
        let folder = self.repository.join(id);
        files::private_root(&folder)?;
        let raw = files::bounded(&folder.join("manifest.json"), 64 * 1024 * 1024)?;
        if format!("{:x}", Sha256::digest(&raw)) != id {
            return Err("manifest digest mismatch".into());
        }
        let manifest: Manifest = serde_json::from_slice(&raw)?;
        if manifest.format
            != (if manifest.system_disks.is_empty() {
                1
            } else {
                2
            })
            || manifest.installation_id != self.installation_id
        {
            return Err("unexpected backup format or installation identity".into());
        }
        Ok(manifest)
    }

    async fn validate(&self, root: &Path, manifest: &Manifest, drill: bool) -> CliResult<()> {
        let binding = self
            .s3
            .as_ref()
            .map(|s3| {
                goldenhoop_artifacts::BlobStore::s3_binding(&s3.endpoint, &s3.bucket, &s3.region)
            })
            .transpose()?;
        if manifest.object_binding != binding {
            return Err("backup object namespace differs from the recovery plan".into());
        }
        if let Some(expected) = &manifest.database.artifact_backend {
            match &binding {
                Some(actual) if actual != expected => {
                    return Err("object namespace differs from the installation database".into());
                }
                None if !self.directories.contains_key("artifacts") => {
                    return Err("include the bound artifact store in the recovery plan".into());
                }
                _ => {}
            }
        }
        let roles = manifest
            .entries
            .keys()
            .filter_map(|name| name.strip_prefix("directories/"))
            .filter(|name| !name.contains('/'));
        if !roles.eq(self.directories.keys().map(String::as_str)) {
            return Err("backup directory roles differ from the recovery plan".into());
        }
        if files::inventory(root)? != manifest.entries {
            return Err("missing, changed or unexpected backed-up data".into());
        }
        systems::compare(&self.system_disks, &manifest.system_disks)?;
        if self.gateway_owner.is_some() != manifest.gateway.is_some() {
            return Err("gateway coverage differs from the recovery plan".into());
        }
        if let Some(expected) = &manifest.gateway {
            gateway::validate(root, self.installation_id, expected).await?;
        }
        // Reconcile committed objects with the source database. A valid listing
        // and a fresh manifest alone cannot reveal an already missing object.
        for (id, digest) in &manifest.database.available_artifacts {
            let name = if binding.is_some() {
                format!("objects/{id}")
            } else {
                format!(
                    "directories/artifacts/goldenhoop/{}/{id}",
                    self.installation_id
                )
            };
            if manifest
                .entries
                .get(&name)
                .and_then(|entry| entry.sha256.as_ref())
                != Some(digest)
            {
                return Err(format!("missing or corrupt committed artifact: {id}").into());
            }
        }
        for (name, hash) in &self.witnesses {
            if !files::valid_id(hash)
                || manifest.entries.get(name).and_then(|m| m.sha256.as_ref()) != Some(hash)
            {
                return Err(format!("recovery witness mismatch: {name}").into());
            }
        }
        database::validate(root, &manifest.database, self, drill).await
    }

    async fn recover(&self, id: &str, destination: Option<&Path>, drill: bool) -> CliResult<()> {
        let started = std::time::Instant::now();
        let manifest = self.manifest(id)?;
        let payload = self.repository.join(id).join("payload");
        self.validate(&payload, &manifest, false).await?;
        if destination.is_some() || drill {
            let parent = match destination {
                Some(path) => {
                    if !path.is_absolute() || path.try_exists()? || path.symlink_metadata().is_ok()
                    {
                        return Err("recovery requires a new absolute directory".into());
                    }
                    let root = path.parent().ok_or("invalid destination")?;
                    if root
                        .canonicalize()?
                        .starts_with(self.repository.canonicalize()?)
                    {
                        return Err("restore outside the backup repository".into());
                    }
                    root
                }
                None => &self.repository,
            };
            let stage = files::stage(parent, ".recovering-")?;
            files::copy(&payload, &stage.path().join("payload"))?;
            self.validate(&stage.path().join("payload"), &manifest, drill)
                .await?;
            systems::materialize(&manifest.system_disks, stage.path())?;
            files::write(
                &stage.path().join("manifest.json"),
                &serde_json::to_vec_pretty(&manifest)?,
            )?;
            if let Some(target) = destination {
                files::publish(stage, target)?;
            } else {
                stage.close()?;
            }
        }
        print_json(
            &serde_json::json!({"id":id,"installation_id":self.installation_id,
            "verified":true,"isolated_drill":drill,"destination":destination,"system_disks":manifest.system_disks.len(),
            "elapsed_ms":started.elapsed().as_millis(),
            "entries":manifest.entries.len(),"database":manifest.database,"witnesses":self.witnesses.len()}),
        )
    }

    fn backups(&self) -> CliResult<Vec<Summary>> {
        let mut backups = Vec::new();
        for entry in fs::read_dir(&self.repository)? {
            let id = entry?.file_name().to_string_lossy().into_owned();
            if files::valid_id(&id) {
                let manifest = self.manifest(&id)?;
                backups.push(Summary {
                    id,
                    created_at: manifest.created_at,
                    entries: manifest.entries.len(),
                });
            }
        }
        backups.sort_by_key(|item| std::cmp::Reverse(item.created_at));
        Ok(backups)
    }
}

#[derive(Serialize)]
struct Summary {
    id: String,
    created_at: chrono::DateTime<chrono::Utc>,
    entries: usize,
}

pub(super) async fn run(options: Options) -> CliResult<u8> {
    if let Action::Archive(archive) = options.action {
        return archive::run(archive);
    }
    let config = Config::load(
        options
            .config
            .as_deref()
            .ok_or("specify --config with an installation recovery plan")?,
    )?;
    match options.action {
        Action::Archive(_) => unreachable!(),
        Action::List => print_json(&config.backups()?)?,
        Action::Create { quiesced } => {
            if !quiesced {
                return Err("stop writers and confirm --quiesced".into());
            }
            let id = config.create().await?;
            print_json(&serde_json::json!({"id":id,"installation_id":config.installation_id}))?;
        }
        Action::VerifySet {
            id,
            peer_config,
            peer_id,
        } => {
            if peer_config.len() != peer_id.len() {
                return Err("pair each --peer-config with one --peer-id".into());
            }
            let expected = config
                .manifest(&id)?
                .gateway
                .ok_or("missing gateway backup")?;
            config
                .validate(
                    &config.repository.join(&id).join("payload"),
                    &config.manifest(&id)?,
                    false,
                )
                .await?;
            let mut seen = std::collections::BTreeSet::from([config.installation_id]);
            for (path, peer) in peer_config.iter().zip(peer_id) {
                let other = Config::load(path)?;
                let manifest = other.manifest(&peer)?;
                if manifest.gateway.as_ref() != Some(&expected)
                    || !seen.insert(other.installation_id)
                {
                    return Err("duplicate member or inconsistent gateway snapshot".into());
                }
                other
                    .validate(
                        &other.repository.join(&peer).join("payload"),
                        &manifest,
                        false,
                    )
                    .await?;
            }
            if seen != expected.members {
                return Err("missing deployment member backup".into());
            }
            print_json(
                &serde_json::json!({"verified_members":seen,"gateway_id":expected.gateway}),
            )?;
        }
        Action::Verify { id } => config.recover(&id, None, false).await?,
        Action::Restore { id, destination } => {
            config.recover(&id, Some(&destination), false).await?
        }
        Action::Drill { id } => {
            let id = match id {
                Some(id) => id,
                None => {
                    config
                        .backups()?
                        .into_iter()
                        .next()
                        .ok_or("no backup available for a drill")?
                        .id
                }
            };
            config.recover(&id, None, true).await?;
        }
    }
    Ok(0)
}
