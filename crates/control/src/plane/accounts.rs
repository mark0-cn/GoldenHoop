//! Short-lived console sessions for the shared workbench. Browsers keep a
//! bearer in memory only. No cookie is shared with a preview or desktop.
mod mail;
mod records;
mod resume;
use goldenhoop_protocol::WorkspaceNetwork as Network;

fn public_web() -> Network {
    Network::Public
}
pub(super) fn permits(limit: Network, requested: Network) -> bool {
    requested == Network::Offline || limit == Network::Public || limit == requested
}
pub(super) async fn web_limit(store: &Store, id: Uuid) -> std::result::Result<Network, StatusCode> {
    if id == store.installation_id() {
        return Ok(Network::Public);
    }
    let db = store.development_catalog().map_err(|_| UNAVAILABLE)?;
    let mut conn = db.acquire().await.map_err(|_| UNAVAILABLE)?;
    browser_web(&mut conn, id).await
}
// A published guest can also belong to an SDK principal. Its explicit
// network permission is independent of an email account's web ceiling.
// Recheck the current key (including rotations) on each gateway lease.
pub(super) async fn vm_web_limit(
    store: &Store,
    id: Uuid,
) -> std::result::Result<Network, StatusCode> {
    if id == store.installation_id() {
        return Ok(Network::Public);
    }
    let pool = store.development_catalog().map_err(|_| UNAVAILABLE)?;
    let mut db = pool.acquire().await.map_err(|_| UNAVAILABLE)?;
    if let Some(scope) = browser_policy(&mut db, id).await? {
        return Ok(scope);
    }
    let rows:Vec<(String,String)>=sqlx::query_as(
        "SELECT k.id,k.payload FROM api_keys k LEFT JOIN meta m ON m.key='workspace-principal-v1.' || k.id
         WHERE COALESCE(m.value,k.id)=$1 AND NOT EXISTS (SELECT 1 FROM meta s WHERE s.key='browser-session-v1.' || k.id)")
         .bind(id.to_string()).fetch_all(&mut *db).await.map_err(|_|UNAVAILABLE)?;
    let active = rows.iter().any(|(key, data)| {
        serde_json::from_str::<ApiKey>(data).is_ok_and(|grant| {
            grant.id.to_string() == *key
                && grant.resources == KeyResources::All
                && grant.revoked_at.is_none()
                && grant.expires_at > Utc::now()
                && [
                    KeyPermission::Read,
                    KeyPermission::Write,
                    KeyPermission::Execute,
                    KeyPermission::Network,
                ]
                .iter()
                .all(|p| grant.permissions.contains(p))
        })
    });
    Ok(if active {
        Network::Public
    } else {
        Network::Offline
    })
}
pub(super) async fn browser_web(
    db: &mut sqlx::AnyConnection,
    id: Uuid,
) -> std::result::Result<Network, StatusCode> {
    Ok(browser_policy(db, id).await?.unwrap_or(Network::Offline))
}
async fn browser_policy(
    db: &mut sqlx::AnyConnection,
    id: Uuid,
) -> std::result::Result<Option<Network>, StatusCode> {
    #[derive(Deserialize)]
    struct Web {
        id: Uuid,
        role: Role,
        enabled: bool,
        activated: bool,
        #[serde(default = "public_web")]
        network_limit: Network,
    }
    let record: Option<Web> = records::lookup(db, &records::user(id))
        .await
        .map_err(|_| UNAVAILABLE)?;
    Ok(record.map(|a| {
        if a.id == id && a.role == Role::Developer && a.enabled && a.activated {
            a.network_limit
        } else {
            Network::Offline
        }
    }))
}

pub(super) async fn owner(store: &Store, key: Uuid) -> std::result::Result<Uuid, StatusCode> {
    let db = store.development_catalog().map_err(|_| UNAVAILABLE)?;
    records::owner(&db, key)
        .await
        .map_err(|_| StatusCode::UNAUTHORIZED)
}
// The version editor needs only account identity and eligibility. Never return
// password data, activation tokens, SMTP settings or authentication events.
pub(super) async fn recipients(
    store: &Store,
) -> std::result::Result<Vec<Value>, goldenhoop_protocol::ApiError> {
    let unavailable = || {
        goldenhoop_protocol::ApiError::new(
            goldenhoop_protocol::ErrorCode::BackendUnavailable,
            "Account list unavailable",
        )
    };
    let items: Vec<String> = sqlx::query_scalar(
        "SELECT value FROM meta WHERE key LIKE 'browser-user-v1.%' ORDER BY key",
    )
    .fetch_all(&store.development_catalog()?)
    .await
    .map_err(|_| unavailable())?;
    items.iter().map(|s|{
        let a:Account=serde_json::from_str(s).map_err(|_|unavailable())?;
        Ok(json!({"id":a.id,"email":a.email,"enabled":a.enabled,"activated":a.activated,"role":a.role}))
    }).collect()
}
#[cfg(test)]
mod tests;

use super::*;
use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use chrono::{DateTime, Utc};
use goldenhoop_credentials::VaultKey;
use goldenhoop_protocol::{ApiKey, KeyPermission, KeyResources};
use goldenhoop_store::Store;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use sqlx::{Any, AnyPool, Transaction};
use std::collections::HashMap;
use std::time::Instant;
use tokio::sync::Mutex;

type Result<T> = std::result::Result<T, Failure>;
type Tx<'a> = Transaction<'a, Any>;

#[derive(Debug)]
struct Failure(StatusCode, &'static str);
impl From<sqlx::Error> for Failure {
    fn from(_: sqlx::Error) -> Self {
        unavailable()
    }
}
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"code":self.1}))).into_response()
    }
}
fn unavailable() -> Failure {
    Failure(UNAVAILABLE, "login_unavailable")
}
fn invalid() -> Failure {
    Failure(StatusCode::BAD_REQUEST, "invalid_login_input")
}
fn denied() -> Failure {
    Failure(FORBIDDEN, "access_denied")
}
fn unauthenticated() -> Failure {
    Failure(StatusCode::UNAUTHORIZED, "login_failed")
}
fn limited() -> Failure {
    Failure(StatusCode::TOO_MANY_REQUESTS, "login_throttled")
}
fn expired() -> Failure {
    Failure(StatusCode::GONE, "link_expired")
}
fn fingerprint(v: &str) -> String {
    format!("{:x}", Sha256::digest(v.as_bytes()))
}
fn nonce() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Role {
    Viewer,
    Developer,
}
#[derive(Serialize, Deserialize)]
struct Account {
    id: Uuid,
    email: String,
    role: Role,
    #[serde(default = "public_web")]
    network_limit: Network,
    enabled: bool,
    activated: bool,
    hash: String,
    revision: u64,
    temporary_until: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    last_login: Option<DateTime<Utc>>,
}
impl Account {
    fn view(&self) -> Value {
        json!({"id":self.id, "email":self.email, "role":self.role, "enabled":self.enabled,
            "activated":self.activated, "temporary_until":self.temporary_until,
            "network_limit":self.network_limit,"created_at":self.created_at, "last_login":self.last_login})
    }

    fn new(email: String, hash: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            email,
            role: Role::Viewer,
            network_limit: Network::Public,
            enabled: true,
            activated: false,
            hash,
            revision: 1,
            temporary_until: None,
            created_at: Utc::now(),
            last_login: None,
        }
    }
}

fn email(raw: &str) -> Result<String> {
    let s = raw.trim().to_ascii_lowercase();
    let (local, domain) = s.split_once('@').ok_or_else(invalid)?;
    if local.is_empty()
        || local.len() > 64
        || !local
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.+".contains(&c))
        || local.starts_with('.')
        || local.ends_with('.')
        || local.contains("..")
        || s.len() > 254
        || !mail::domain(domain)
    {
        return Err(Failure(StatusCode::BAD_REQUEST, "invalid_email"));
    }
    Ok(s)
}

struct Accounts {
    db: AnyPool,
    installation: Uuid,
    store: Store,
    vault: Option<VaultKey>,
    base: String,
    admin: BearerAuth,
    hashes: Arc<Semaphore>,
    deliveries: Arc<Semaphore>,
    attempts: Mutex<HashMap<String, (Instant, u32)>>,
    mailer: Arc<dyn mail::Mailer>,
}

pub(super) fn routes(
    store: Store,
    admin: BearerAuth,
    ip: Ipv4Addr,
    vault: Option<VaultKey>,
) -> std::result::Result<Router, Error> {
    let service = Arc::new(Accounts {
        db: store.development_catalog()?,
        installation: store.installation_id(),
        store,
        vault,
        base: format!("https://{ip}/console/"),
        admin,
        hashes: Arc::new(Semaphore::new(2)),
        deliveries: Arc::new(Semaphore::new(4)),
        attempts: Mutex::new(HashMap::new()),
        mailer: Arc::new(mail::Relay),
    });
    Ok(service.router())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    email: String,
    password: String,
    new_password: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    id: Uuid,
    role: Role,
    enabled: bool,
    #[serde(default)]
    network_limit: Option<Network>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Address {
    email: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    id: Uuid,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proof {
    code: String,
    password: Option<String>,
}

fn read<T: DeserializeOwned>(data: &[u8]) -> Result<T> {
    serde_json::from_slice(data).map_err(|_| invalid())
}

impl Accounts {
    fn router(self: Arc<Self>) -> Router {
        Router::new().route(
            "/console/auth/{action}",
            axum::routing::any(move |req: Request<Body>| {
                let app = self.clone();
                async move {
                    let mut cookie = None;
                    let mut response = match app.dispatch(req, &mut cookie).await {
                        Ok(value) => {
                            let mut r = Json(value).into_response();
                            if let Some(c) = cookie {
                                r.headers_mut().insert(header::SET_COOKIE, c);
                            }
                            r
                        }
                        Err(error) => error.into_response(),
                    };
                    response
                        .headers_mut()
                        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                    response.headers_mut().insert(
                        header::REFERRER_POLICY,
                        HeaderValue::from_static("no-referrer"),
                    );
                    response.headers_mut().insert(
                        header::X_CONTENT_TYPE_OPTIONS,
                        HeaderValue::from_static("nosniff"),
                    );
                    response
                }
            }),
        )
    }
    async fn dispatch(
        self: &Arc<Self>,
        req: Request<Body>,
        cookie: &mut Option<HeaderValue>,
    ) -> Result<Value> {
        let (head, body) = req.into_parts();
        if head.uri.query().is_some()
            || (head.headers.contains_key(header::COOKIE)
                && head.uri.path() != "/console/auth/restore")
            || head.headers.get_all(header::AUTHORIZATION).iter().count() > 1
            || head
                .headers
                .get_all(INSTALLATION)
                .iter()
                .any(|v| v.as_bytes() != self.installation.to_string().as_bytes())
        {
            return Err(denied());
        }
        let action = head
            .uri
            .path()
            .strip_prefix("/console/auth/")
            .ok_or_else(invalid)?;
        let admin = self.admin.accepts(&head.headers);
        if head.method == Method::GET {
            return match action {
                "options" => Ok(self.settings().await?.public()),
                "admin" if admin => self.dashboard().await,
                "me" => Ok(self.current(&head.headers).await?.view()),
                _ => Err(denied()),
            };
        }
        // No endpoint accepts ambient cookies alone. Restore additionally
        // requires an independent per-tab secret in the JSON request body.
        // A cross-origin form cannot supply this media type and custom header.
        if head.method != Method::POST
            || head
                .headers
                .get("x-goldenhoop-console")
                .and_then(|v| v.to_str().ok())
                != Some("1")
            || !head
                .headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|s| s.split(';').next() == Some("application/json"))
        {
            return Err(denied());
        }
        let data = Zeroizing::new(
            axum::body::to_bytes(body, 8192)
                .await
                .map_err(|_| invalid())?
                .to_vec(),
        );
        match action {
            "login"
                if head
                    .headers
                    .get("x-goldenhoop-resume")
                    .is_some_and(|v| v == "1") =>
            {
                self.login_for_tab(read(&data)?, cookie).await
            }
            "login" => self.login(read(&data)?).await,
            "restore" => self.restore(&head.headers, read(&data)?).await,
            "logout" | "password" => {
                let r = if action == "logout" {
                    self.logout(&head.headers).await?
                } else {
                    self.change_password(&head.headers, read(&data)?).await?
                };
                *cookie = resume::clear(&head.headers)?;
                Ok(r)
            }
            "register" | "resend" | "forgot" => self.clone().send_link(action, &data).await,
            "activate" | "reset" => self.consume(action, read(&data)?).await,
            "settings" if admin => self.save_settings(read(&data)?).await,
            "test" if admin => self.test_relay().await,
            "send-test" if admin => self.send_test_mail(read(&data)?).await,
            "create" if admin => self.create(read(&data)?).await,
            "update" if admin => self.update(read(&data)?).await,
            "temporary" if admin => self.temporary(read(&data)?).await,
            _ => Err(denied()),
        }
    }

    // The service is single-owner. Limit both total work and requests for one
    // address, with bounded memory even when every attempted address differs.
    async fn throttle(&self, action: &str, address: &str, max: u32) -> Result<()> {
        let mut limits = self.attempts.lock().await;
        limits.retain(|_, v| v.0.elapsed() < Duration::from_secs(60));
        if limits.len() >= 2048 {
            return Err(limited());
        }
        for (key, limit) in [
            (action.to_owned(), max * 20),
            (format!("{action}-{}", fingerprint(address)), max),
        ] {
            let pair = limits.entry(key).or_insert((Instant::now(), 0));
            if pair.1 >= limit {
                return Err(limited());
            }
            pair.1 += 1;
        }
        Ok(())
    }

    async fn digest(&self, password: String, previous: Option<String>) -> Result<String> {
        let password = Zeroizing::new(password);
        if password.len() > 512
            || (previous.is_none() && !(15..=128).contains(&password.chars().count()))
        {
            return Err(Failure(StatusCode::BAD_REQUEST, "password_length"));
        }
        let permit = self
            .hashes
            .clone()
            .try_acquire_owned()
            .map_err(|_| limited())?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let hash = Argon2::default();
            if let Some(phc) = previous {
                hash.verify_password(
                    password.as_bytes(),
                    &PasswordHash::new(&phc).map_err(|_| unauthenticated())?,
                )
                .map_err(|_| unauthenticated())?;
                return Ok(phc);
            }
            hash.hash_password(password.as_bytes())
                .map(|h| h.to_string())
                .map_err(|_| unavailable())
        })
        .await
        .map_err(|_| unavailable())?
    }
}
