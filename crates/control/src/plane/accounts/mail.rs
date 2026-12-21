//! The relay is usable only after the administrator configures authenticated
//! TLS. Public links are built from the installation origin, never Host.
use super::*;
use goldenhoop_credentials::Sealed;
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    transport::smtp::authentication::Credentials,
};
use records::{event, lookup, put, user};

mod delivery;
use delivery::{Template, letter, skipped};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Sample {
    email: String,
    template: Template,
    revision: u64,
}

const SETTINGS: &str = "browser-settings-v1";
const MAIL_KEY: Uuid = Uuid::from_u128(0x031d7854092d4504863126559d6aba68);

#[derive(Serialize, Deserialize)]
pub(super) struct Settings {
    registration: bool,
    domain: String,
    host: String,
    port: u16,
    sender: String,
    username: String,
    minutes: u16,
    revision: u64,
    secret: Option<Sealed>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            registration: false,
            domain: String::new(),
            host: String::new(),
            port: 465,
            sender: String::new(),
            username: String::new(),
            minutes: 15,
            revision: 0,
            secret: None,
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    registration: bool,
    domain: String,
    host: String,
    port: u16,
    sender: String,
    username: String,
    minutes: u16,
    revision: u64,
    #[serde(default)]
    password: String,
    #[serde(default)]
    clear: bool,
}
pub(super) fn domain(name: &str) -> bool {
    name.len() <= 253
        && name.contains('.')
        && name.split('.').all(|s| {
            !s.is_empty()
                && s.len() <= 63
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|v| v.is_ascii_alphanumeric() || v == b'-')
        })
        && name
            .rsplit('.')
            .next()
            .is_some_and(|s| s.bytes().any(|c| c.is_ascii_alphabetic()))
}
fn not_ready() -> Failure {
    Failure(StatusCode::SERVICE_UNAVAILABLE, "mail_not_ready")
}
fn smtp_failure() -> Failure {
    Failure(StatusCode::BAD_GATEWAY, "mail_failed")
}

impl Settings {
    pub(super) fn public(&self) -> Value {
        json!({"email_login":true,"registration":self.registration && self.secret.is_some(),
            "domain":self.domain,"reset":self.secret.is_some(),"minutes":self.minutes})
    }
    pub(super) fn view(&self) -> Value {
        json!({"registration":self.registration,"domain":self.domain,"host":self.host,"port":self.port,
            "sender":self.sender,"username":self.username,"configured":self.secret.is_some(),
            "revision":self.revision,"minutes":self.minutes})
    }
    pub(super) fn permit(&self, address: &str) -> Result<()> {
        if !self.domain.is_empty()
            && address.split_once('@').map(|p| p.1) != Some(self.domain.as_str())
        {
            return Err(Failure(StatusCode::BAD_REQUEST, "email_domain"));
        }
        Ok(())
    }
    fn open(&self, ctx: &Accounts) -> Result<Zeroizing<String>> {
        let raw = ctx
            .vault
            .as_ref()
            .ok_or_else(not_ready)?
            .unseal(
                ctx.installation,
                MAIL_KEY,
                MAIL_KEY,
                self.revision,
                self.secret.as_ref().ok_or_else(not_ready)?,
            )
            .map_err(|_| unavailable())?;
        Ok(Zeroizing::new(
            std::str::from_utf8(&raw)
                .map_err(|_| unavailable())?
                .to_string(),
        ))
    }
}

pub(super) async fn settings(db: &mut sqlx::AnyConnection) -> Result<Settings> {
    Ok(lookup(db, SETTINGS).await?.unwrap_or_default())
}
#[async_trait::async_trait]
pub(super) trait Mailer: Send + Sync {
    async fn deliver(
        &self,
        cfg: &Settings,
        password: Zeroizing<String>,
        letter: Option<Message>,
    ) -> Result<()>;
}
pub(super) struct Relay;
#[async_trait::async_trait]
impl Mailer for Relay {
    async fn deliver(
        &self,
        cfg: &Settings,
        password: Zeroizing<String>,
        letter: Option<Message>,
    ) -> Result<()> {
        let relay = if cfg.port == 465 {
            AsyncSmtpTransport::<Tokio1Executor>::relay(&cfg.host)
        } else {
            AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&cfg.host)
        }
        .map_err(delivery::smtp_error)?
        .port(cfg.port)
        .timeout(Some(Duration::from_secs(12)))
        .credentials(Credentials::new(cfg.username.clone(), password.to_string()))
        .build();
        timeout(Duration::from_secs(24), async {
            if let Some(message) = letter {
                relay.send(message).await.map_err(delivery::smtp_error)?;
            } else if !relay
                .test_connection()
                .await
                .map_err(delivery::smtp_error)?
            {
                return Err(smtp_failure());
            }
            Ok(())
        })
        .await
        .map_err(|_| Failure(StatusCode::GATEWAY_TIMEOUT, "mail_timeout"))?
    }
}

#[derive(Serialize, Deserialize)]
struct Link {
    id: Uuid,
    revision: u64,
    address: String,
    purpose: String,
    expires_at: DateTime<Utc>,
    verifier: String,
}
fn link_key(purpose: &str, id: Uuid) -> String {
    format!("browser-link-v1.{purpose}.{id}")
}
impl Accounts {
    pub(super) async fn settings(&self) -> Result<Settings> {
        settings(&mut *self.db.acquire().await?).await
    }
    pub(super) async fn save_settings(&self, input: Policy) -> Result<Value> {
        let mut tx = self.write().await?;
        let previous = settings(&mut tx).await?;
        if previous.revision != input.revision {
            return Err(Failure(StatusCode::CONFLICT, "settings_changed"));
        }
        let next = previous.revision + 1;
        let host = input.host.trim().to_ascii_lowercase();
        let allowed = input
            .domain
            .trim()
            .trim_start_matches('@')
            .to_ascii_lowercase();
        let sender = input.sender.trim().to_ascii_lowercase();
        let login = input.username.trim();
        let username = if login.is_empty() {
            sender.clone()
        } else {
            login.to_owned()
        };
        if (!allowed.is_empty() && !domain(&allowed))
            || (!host.is_empty() && !domain(&host))
            || !matches!(input.port, 465 | 587)
            || !(5..=60).contains(&input.minutes)
            || username.len() > 254
            || username.chars().any(char::is_control)
            || input.password.len() > 512
            || input.password.chars().any(char::is_control)
            || (input.clear && !input.password.is_empty())
        {
            return Err(invalid());
        }
        let password = if input.clear {
            None
        } else if !input.password.is_empty() {
            Some(Zeroizing::new(input.password))
        } else if previous.secret.is_some() {
            if previous.host != host
                || previous.port != input.port
                || previous.username != username
                || previous.sender != sender
            {
                return Err(Failure(StatusCode::BAD_REQUEST, "relay_secret_required"));
            }
            Some(previous.open(self)?)
        } else {
            None
        };
        let secret = if let Some(password) = password {
            email(&sender)?;
            if !domain(&host) || username.is_empty() {
                return Err(invalid());
            }
            Some(
                self.vault
                    .as_ref()
                    .ok_or_else(not_ready)?
                    .seal(
                        self.installation,
                        MAIL_KEY,
                        MAIL_KEY,
                        next,
                        password.as_bytes(),
                    )
                    .map_err(|_| unavailable())?,
            )
        } else {
            None
        };
        if input.registration && (allowed.is_empty() || secret.is_none()) {
            return Err(not_ready());
        }
        let cfg = Settings {
            revision: next,
            domain: allowed,
            host,
            port: input.port,
            sender,
            username,
            minutes: input.minutes,
            registration: input.registration,
            secret,
        };
        put(&mut tx, SETTINGS, &cfg).await?;
        event(&mut tx, "settings", "").await?;
        tx.commit().await?;
        Ok(cfg.view())
    }

    pub(super) async fn test_relay(&self) -> Result<Value> {
        self.throttle("relay", "admin", 4).await?;
        let cfg = self.settings().await?;
        let result = self.mailer.deliver(&cfg, cfg.open(self)?, None).await;
        let mut tx = self.write().await?;
        delivery::record_mail(
            &mut tx,
            if result.is_ok() {
                "relay_ok"
            } else {
                "relay_failed"
            },
            "",
            None,
            result.as_ref().err().map(|e| e.1),
        )
        .await?;
        tx.commit().await?;
        result?;
        Ok(json!({"verified":true}))
    }

    // Unregistered, already registered and disabled addresses receive the
    // same response. Send asynchronously so response time does not reflect
    // a relay round trip. A failed delivery never invalidates a password.
    pub(super) async fn send_link(self: Arc<Self>, action: &str, data: &[u8]) -> Result<Value> {
        let (address, registration) = if action == "register" {
            let req: Login = read(data)?;
            (email(&req.email)?, Some(req.password))
        } else {
            (email(&read::<Address>(data)?.email)?, None)
        };
        let activate = action != "forgot";
        let template = if activate {
            Template::Activate
        } else {
            Template::Reset
        };
        let purpose = template.key();
        self.throttle("mail", &address, 3).await?;
        let cfg = self.settings().await?;
        if activate && !cfg.registration {
            return Err(Failure(FORBIDDEN, "signup_closed"));
        }
        cfg.permit(&address)?;
        let password = cfg.open(&self)?;
        let slot = self
            .deliveries
            .clone()
            .try_acquire_owned()
            .map_err(|_| limited())?;
        let hash = match registration {
            Some(value) => Some(self.digest(value, None).await?),
            None => None,
        };
        let response = json!({"accepted":true});
        let mut tx = self.write().await?;
        if settings(&mut tx).await?.revision != cfg.revision {
            return Err(not_ready());
        }
        let existing: Option<Uuid> = lookup(&mut tx, &records::index(&address)).await?;
        let account = match existing {
            Some(id) => {
                let a: Account = lookup(&mut tx, &user(id)).await?.ok_or_else(unavailable)?;
                if a.email != address {
                    return Err(unavailable());
                }
                if !a.enabled {
                    return skipped(tx, template, &address, "account_disabled").await;
                }
                if a.activated == activate {
                    let reason = if activate {
                        "already_activated"
                    } else {
                        "not_activated"
                    };
                    return skipped(tx, template, &address, reason).await;
                }
                if let Some(new_hash) = hash {
                    // A fresh registration can replace an unverified password.
                    // Invalidate all links tied to its previous value.
                    let mut a = a;
                    a.hash = new_hash;
                    a.revision += 1;
                    put(&mut tx, &user(id), &a).await?;
                    a
                } else {
                    a
                }
            }
            None => {
                let Some(hash) = hash else {
                    return skipped(tx, template, &address, "account_missing").await;
                };
                let a = Account::new(address.clone(), hash);
                records::insert(&mut tx, &a).await?;
                a
            }
        };
        let code = format!("{}.{}", account.id.simple(), nonce());
        let proof = Link {
            id: account.id,
            revision: account.revision,
            address: address.clone(),
            purpose: purpose.into(),
            expires_at: Utc::now() + chrono::Duration::minutes(i64::from(cfg.minutes)),
            verifier: fingerprint(&code),
        };
        put(&mut tx, &link_key(purpose, account.id), &proof).await?;
        let message = letter(
            &cfg,
            &address,
            template.render(&self.base, cfg.minutes, Some(&code)),
        )?;
        tx.commit().await?;
        tokio::spawn(async move {
            let _slot = slot;
            let result = self.mailer.deliver(&cfg, password, Some(message)).await;
            let action = match (activate, result.is_ok()) {
                (true, true) => "activation_sent",
                (false, true) => "reset_sent",
                (true, false) => "activation_failed",
                (false, false) => "reset_failed",
            };
            if let Ok(mut tx) = self.write().await
                && delivery::record_mail(
                    &mut tx,
                    action,
                    &address,
                    Some(template),
                    result.as_ref().err().map(|e| e.1),
                )
                .await
                .is_ok()
            {
                let _ = tx.commit().await;
            }
        });
        Ok(response)
    }

    pub(super) async fn consume(&self, purpose: &str, proof: Proof) -> Result<Value> {
        use subtle::ConstantTimeEq;
        let (id, secret) = proof.code.split_once('.').ok_or_else(expired)?;
        if id.len() != 32 || secret.len() != 64 || !secret.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(expired());
        }
        let id = Uuid::parse_str(id).map_err(|_| expired())?;
        self.throttle("verify", &id.to_string(), 8).await?;
        let key = link_key(purpose, id);
        let same = |l: &Link| {
            l.id == id
                && l.purpose == purpose
                && l.expires_at > Utc::now()
                && bool::from(
                    l.verifier
                        .as_bytes()
                        .ct_eq(fingerprint(&proof.code).as_bytes()),
                )
        };
        // Check before expensive password hashing and again under the write lock.
        let link: Link = lookup(&mut *self.db.acquire().await?, &key)
            .await?
            .filter(same)
            .ok_or_else(expired)?;
        let replacement = if purpose == "reset" {
            Some(
                self.digest(proof.password.ok_or_else(invalid)?, None)
                    .await?,
            )
        } else {
            None
        };
        let mut tx = self.write().await?;
        let live: Link = lookup(&mut tx, &key)
            .await?
            .filter(same)
            .ok_or_else(expired)?;
        let mut a: Account = lookup(&mut tx, &user(id)).await?.ok_or_else(expired)?;
        let cfg = settings(&mut tx).await?;
        if !a.enabled
            || a.revision != live.revision
            || a.email != link.address
            || a.email != live.address
            || (purpose == "activate" && (!cfg.registration || a.activated))
            || (purpose == "reset" && !a.activated)
        {
            return Err(expired());
        }
        cfg.permit(&a.email)?;
        if let Some(hash) = replacement {
            records::replace_password(&mut tx, &mut a, hash).await?;
        } else {
            a.activated = true;
            a.revision += 1;
            put(&mut tx, &user(a.id), &a).await?;
        }
        sqlx::query("DELETE FROM meta WHERE key=$1")
            .bind(key)
            .execute(&mut *tx)
            .await?;
        event(&mut tx, purpose, &a.email).await?;
        tx.commit().await?;
        Ok(json!({"completed":true}))
    }
}
