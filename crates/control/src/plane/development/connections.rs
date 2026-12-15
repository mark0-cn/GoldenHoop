//! A sandbox gets an HTTP address under .invalid, never a secret or a
//! controller credential. The authenticated proxy translates that address
//! to exactly one permitted HTTPS service through the existing broker.
use super::presets::{json_body, store_fault};
use super::*;
use goldenhoop_credentials::{BindingSpec, Injection, Scheme, Secret, VaultKey};
use goldenhoop_protocol::SandboxConnection;
use goldenhoop_store::Store;
mod broker;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewConnection {
    name: String,
    host: String,
    prefix: String,
    methods: std::collections::BTreeSet<String>,
    secret: Secret,
}

fn binding(c: &SandboxConnection) -> Result<BindingSpec, Fault> {
    if c.methods.is_empty()
        || c.methods
            .iter()
            .any(|v| !matches!(v.as_str(), "GET" | "POST" | "HEAD"))
        || c.prefix.len() > 512
        || c.prefix.contains(['?', '#'])
        || policy::domain(&c.host)? != c.host
    {
        return Err(invalid());
    }
    let b = BindingSpec {
        scheme: Scheme::Https,
        host: c.host.clone(),
        port: 443,
        methods: c.methods.clone(),
        path_prefix: c.prefix.clone(),
        injection: Injection::Bearer,
        substitutions: vec![],
    };
    if b.canonicalize().map_err(|_| invalid())? != b {
        return Err(invalid());
    }
    Ok(b)
}
impl NewConnection {
    fn validate(&self) -> Result<SandboxConnection, Fault> {
        if self.name.trim() != self.name
            || self.name.is_empty()
            || self.name.chars().count() > 64
            || self.name.chars().any(char::is_control)
            || self.secret.0.len() > 4096
            || !self.secret.0.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(invalid());
        }
        let c = SandboxConnection {
            id: Uuid::new_v4(),
            name: self.name.clone(),
            host: policy::domain(&self.host)?,
            prefix: self.prefix.clone(),
            methods: self.methods.clone(),
        };
        binding(&c)?;
        Ok(c)
    }
}

impl Unified {
    pub(super) async fn connections(
        &self,
        hub: &Hub,
        req: Request<Body>,
        rest: &[&str],
    ) -> Result<Response, Fault> {
        self.dev_permit(true, Network::Allowlist)?;
        let store = self.store()?;
        let owner = self.dev_actor();
        match (req.method(), rest) {
            (&Method::GET, []) => {
                let items = store
                    .sandbox_connections(owner)
                    .await
                    .map_err(store_fault)?;
                Ok(Json(json!({"configured":hub.vault.is_some(),"items":items})).into_response())
            }
            (&Method::POST, []) => {
                let key = hub.vault.as_ref().ok_or_else(no_key)?;
                let payload: NewConnection = json_body(req, 16384).await?;
                let record = payload.validate()?;
                store
                    .add_sandbox_connection(key, owner, &record, &payload.secret.0)
                    .await
                    .map_err(store_fault)?;
                Ok((StatusCode::CREATED, Json(record)).into_response())
            }
            (&Method::DELETE, [id]) => {
                store
                    .revoke_sandbox_connection(owner, Uuid::parse_str(id).map_err(|_| invalid())?)
                    .await
                    .map_err(store_fault)?;
                Ok(StatusCode::NO_CONTENT.into_response())
            }
            _ => Err(missing()),
        }
    }
}

fn no_key() -> Fault {
    Fault(
        UNAVAILABLE,
        "An administrator must configure the service credential vault",
    )
}

impl Hub {
    pub(super) async fn check_connections(
        &self,
        owner: Uuid,
        settings: &Settings,
    ) -> Result<(), Fault> {
        if settings.connections.is_empty() {
            return Ok(());
        }
        if settings.network == Network::Offline || settings.connections.len() > 8 || settings.memory
        {
            return Err(Fault(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Service connections require an online development environment",
            ));
        }
        self.vault.as_ref().ok_or_else(no_key)?;
        let refs = self
            .registry
            .as_ref()
            .ok_or_else(no_key)?
            .sandbox_connections(owner)
            .await
            .map_err(store_fault)?;
        for (name, id) in &settings.connections {
            if !name.ends_with("_URL")
                || name.len() < 5
                || name.len() > 64
                || !name.starts_with(|c: char| c.is_ascii_uppercase())
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                || name.starts_with("GOLDENHOOP_")
                || name.contains("PROXY")
                || settings.variables.contains_key(name)
                || settings.template_variables.contains_key(name)
            {
                return Err(Fault(
                    StatusCode::BAD_REQUEST,
                    "Use a separate uppercase NAME_URL variable for each connection",
                ));
            }
            if !refs.iter().any(|c| c.id == *id) {
                return Err(Fault::conflict(
                    "Connection was revoked or belongs to another user",
                ));
            }
        }
        Ok(())
    }
    pub(super) fn adapter(&self, owner: Uuid, sandbox: Uuid) -> Option<Adapter> {
        Some(Adapter {
            owner,
            sandbox,
            key: self.vault.clone()?,
            store: self.registry.clone()?,
        })
    }
}

pub(super) const SUFFIX: &str = ".goldenhoop.invalid";
pub(super) fn local_url(id: &Uuid) -> String {
    format!("http://{}{SUFFIX}", id.simple())
}
#[derive(Clone)]
pub(super) struct Adapter {
    owner: Uuid,
    sandbox: Uuid,
    store: Store,
    key: VaultKey,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn connections_accept_exact_https_identity_only() {
        let mut value:NewConnection=serde_json::from_value(json!({"name":"source","host":"api.example.org","prefix":"/v2","methods":["GET"],"secret":"test-only"})).unwrap();
        let c = value.validate().unwrap();
        assert_eq!(binding(&c).unwrap().port, 443);
        assert!(!serde_json::to_string(&c).unwrap().contains("test-only"));
        for host in [
            "cluster.local",
            "127.0.0.1",
            "*.example.org",
            "https://api.example.org",
            "api.example.org:80",
            "user@example.org",
        ] {
            value.host = host.to_owned();
            assert!(value.validate().is_err());
        }
        value.host = c.host;
        value.methods.insert("CONNECT".into());
        assert!(value.validate().is_err());
    }
}
