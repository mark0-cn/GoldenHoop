//! Personal and team configuration templates. Publish a reviewed definition,
//! never the contents of a running sandbox or a credential reference.
use super::*;
use goldenhoop_protocol::{ErrorCode, PublishSandboxPreset, SandboxPreset};

pub(super) fn store_fault(err: goldenhoop_protocol::ApiError) -> Fault {
    match err.code {
        ErrorCode::Forbidden => Fault(FORBIDDEN, "This action requires additional permissions"),
        ErrorCode::InvalidRequest => invalid(),
        ErrorCode::Conflict => Fault::conflict("Name or revision changed. Refresh and try again"),
        ErrorCode::NotFound => missing(),
        ErrorCode::QuotaExceeded => Fault::conflict("Item limit reached"),
        _ => internal(),
    }
}

pub(super) async fn json_body<T: serde::de::DeserializeOwned>(
    req: Request<Body>,
    limit: usize,
) -> Result<T, Fault> {
    if req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_none_or(|s| s.split(';').next() != Some("application/json"))
    {
        return Err(invalid());
    }
    let bytes = axum::body::to_bytes(req.into_body(), limit)
        .await
        .map_err(|_| too_large())?;
    serde_json::from_slice(&bytes).map_err(|_| invalid())
}

impl Unified {
    pub(super) async fn presets(
        &self,
        config: &Config,
        req: Request<Body>,
        rest: &[&str],
    ) -> Result<Response, Fault> {
        let owner = self.dev_actor();
        let team_access = self
            .caller
            .as_ref()
            .is_none_or(|k| k.permissions.contains(&KeyPermission::Templates));
        let personal = self.dev_permit(true, Network::Offline).is_ok();
        let store = self.store()?;
        let id = |s: &str| {
            Uuid::parse_str(s)
                .ok()
                .filter(|u| !u.is_nil())
                .ok_or_else(invalid)
        };
        match (req.method(), rest) {
            (&Method::GET, [] | [_]) => {
                let selected = rest.first().map(|v| id(v)).transpose()?;
                let items = store
                    .sandbox_presets(owner, selected)
                    .await
                    .map_err(store_fault)?;
                if selected.is_some() && items.is_empty() {
                    return Err(missing());
                }
                Ok(Json(json!({"items":items,"can_publish":personal,"can_publish_team":personal&&team_access})).into_response())
            }
            (&Method::PUT, [target]) => {
                self.dev_permit(true, Network::Offline)?;
                let mut p: PublishSandboxPreset = json_body(req, 128 * 1024).await?;
                if p.expected_version < 0
                    || p.name.is_empty()
                    || p.name.trim() != p.name
                    || p.name.chars().count() > 60
                    || p.name.chars().any(char::is_control)
                    || !p.definition.connections.is_empty()
                {
                    return Err(invalid());
                }
                self.dev_permit(true, p.definition.network)?;
                // Never reuse a source name as the name of a new sandbox. The
                // next caller can override the inherited values individually.
                p.definition.name.clear();
                p.definition
                    .template_variables
                    .append(&mut p.definition.variables);
                let sample = Workspace::from_launch(owner, p.definition.clone())?;
                self.check_environment(
                    config.dev.as_ref().ok_or_else(missing)?,
                    &sample.settings,
                    None,
                )
                .await?;
                self.check_display(config, &sample.settings)?;
                let preset = SandboxPreset {
                    id: id(target)?,
                    name: p.name,
                    team: p.team,
                    version: p.expected_version.checked_add(1).ok_or_else(invalid)?,
                    definition: p.definition,
                };
                store
                    .publish_sandbox_preset(owner, team_access, &preset)
                    .await
                    .map_err(store_fault)?;
                Ok((StatusCode::CREATED, Json(preset)).into_response())
            }
            (&Method::DELETE, [target, version]) => {
                self.dev_permit(true, Network::Offline)?;
                store
                    .remove_sandbox_preset(
                        owner,
                        team_access,
                        id(target)?,
                        version.parse().map_err(|_| invalid())?,
                    )
                    .await
                    .map_err(store_fault)?;
                Ok(StatusCode::NO_CONTENT.into_response())
            }
            _ => Err(missing()),
        }
    }
}
