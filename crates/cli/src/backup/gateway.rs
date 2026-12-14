//! Offline gateway state accompanies each member backup. Only identities and
//! content digests enter the manifest. Credentials stay in the private payload.
use super::*;
use std::collections::BTreeSet;

#[derive(Deserialize)]
struct Owner {
    product: String,
    active: String,
    files: BTreeMap<String, String>,
    recovery: Plan,
}
#[derive(Deserialize)]
struct Plan {
    gateway: Uuid,
    members: BTreeSet<Uuid>,
    sqlite: PathBuf,
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Receipt {
    pub(super) gateway: Uuid,
    pub(super) members: BTreeSet<Uuid>,
    routing_id: Uuid,
    database_sha256: String,
    owner_sha256: String,
}

const FILES: [&str; 3] = ["access.json", "cert.pem", "key.pem"];

fn owner(path: &Path) -> CliResult<Owner> {
    let plan: Owner = serde_json::from_slice(&files::bounded(path, 1024 * 1024)?)?;
    if plan.product != "goldenhoop-console-gateway-v1"
        || !plan.active.strip_prefix("version-").is_some_and(|name| {
            name.len() == 8
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
        || plan.recovery.gateway.is_nil()
        || plan.recovery.members.is_empty()
        || plan.recovery.members.contains(&Uuid::nil())
    {
        return Err("invalid gateway recovery plan".into());
    }
    Ok(plan)
}

pub(super) async fn capture(source: &Path, root: &Path, member: Uuid) -> CliResult<Receipt> {
    let plan = owner(source)?;
    let active = source
        .parent()
        .ok_or("missing owner folder")?
        .join(&plan.active);
    files::private_root(&active)?;
    let dest = root.join("gateway");
    fs::create_dir(&dest)?;
    files::copy_file(source, &dest.join("owner.json"))?;
    for file in FILES {
        files::copy_file(&active.join(file), &dest.join(file))?;
    }
    let database = database::sqlite(&plan.recovery.sqlite).await?;
    files::copy_file(&plan.recovery.sqlite, &dest.join("routing.db"))?;
    let receipt = Receipt {
        gateway: plan.recovery.gateway,
        members: plan.recovery.members,
        routing_id: database.installation_id,
        database_sha256: files::digest(&dest.join("routing.db"))?,
        owner_sha256: files::digest(source)?,
    };
    validate(root, member, &receipt).await?;
    Ok(receipt)
}

pub(super) async fn check_source(path: &Path, expected: &Receipt) -> CliResult<()> {
    let plan = owner(path)?;
    if files::digest(path)? != expected.owner_sha256
        || database::sqlite(&plan.recovery.sqlite)
            .await?
            .installation_id
            != expected.routing_id
        || files::digest(&plan.recovery.sqlite)? != expected.database_sha256
    {
        return Err("gateway changed during backup".into());
    }
    Ok(())
}

pub(super) async fn validate(root: &Path, member: Uuid, expected: &Receipt) -> CliResult<()> {
    let base = root.join("gateway");
    let path = base.join("owner.json");
    let plan = owner(&path)?;
    if files::digest(&path)? != expected.owner_sha256
        || plan.recovery.gateway != expected.gateway
        || plan.recovery.members != expected.members
        || !expected.members.contains(&member)
    {
        return Err("gateway membership mismatch".into());
    }
    for file in FILES {
        if plan.files.get(file) != Some(&files::digest(&base.join(file))?) {
            return Err("gateway file changed".into());
        }
    }
    let config: serde_json::Value =
        serde_json::from_slice(&files::bounded(&base.join("access.json"), 1024 * 1024)?)?;
    let group = &config["unified"];
    let rows = group["members"]
        .as_array()
        .ok_or("missing gateway members")?;
    let ids = rows
        .iter()
        .map(|row| {
            row["installation"]
                .as_str()
                .ok_or("missing member installation")?
                .parse::<Uuid>()
                .map_err(|_| "invalid member ID")
        })
        .collect::<Result<BTreeSet<_>, _>>()?;
    let db = base.join("routing.db");
    if group["id"] != serde_json::json!(expected.gateway)
        || ids != expected.members
        || ids.len() != rows.len()
        || files::digest(&db)? != expected.database_sha256
        || database::sqlite(&db).await?.installation_id != expected.routing_id
    {
        return Err("gateway identity or database mismatch".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

    #[tokio::test]
    async fn stopped_gateway_recovers_the_same_database_and_member_set() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let payload = root.join("payload");
        let active = root.join("version-abcdefgh");
        fs::create_dir(&payload).unwrap();
        fs::create_dir(&active).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&active, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let gateway = Uuid::new_v4();
        let member = Uuid::new_v4();
        let db = root.join("routing.db");
        let mut conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&db)
                .create_if_missing(true),
        )
        .await
        .unwrap();
        sqlx::raw_sql("CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT); CREATE TABLE artifacts(id TEXT,state TEXT,payload TEXT); CREATE TABLE operations(id TEXT,state TEXT); CREATE TABLE sandboxes(id TEXT,cleanup TEXT); INSERT INTO meta VALUES('schema_version','33')").execute(&mut conn).await.unwrap();
        sqlx::query("INSERT INTO meta VALUES('installation_id',$1)")
            .bind(Uuid::new_v4().to_string())
            .execute(&mut conn)
            .await
            .unwrap();
        conn.close().await.unwrap();
        let config =
            serde_json::json!({"unified":{"id":gateway,"members":[{"installation":member}]}});
        files::write(
            &active.join("access.json"),
            &serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();
        files::write(&active.join("cert.pem"), b"fixture").unwrap();
        files::write(&active.join("key.pem"), b"fixture").unwrap();
        let hashes: BTreeMap<_, _> = FILES
            .iter()
            .map(|name| (name, files::digest(&active.join(name)).unwrap()))
            .collect();
        let record = serde_json::json!({"product":"goldenhoop-console-gateway-v1","active":"version-abcdefgh",
            "files":hashes,"recovery":{"members":[member],"gateway":gateway,"sqlite":db}});
        let owner = root.join("owner.json");
        files::write(&owner, &serde_json::to_vec(&record).unwrap()).unwrap();
        let receipt = capture(&owner, &payload, member).await.unwrap();
        check_source(&owner, &receipt).await.unwrap();
        assert!(validate(&payload, Uuid::new_v4(), &receipt).await.is_err());
        fs::write(payload.join("gateway/routing.db"), b"changed").unwrap();
        assert!(validate(&payload, member, &receipt).await.is_err());
    }
}
