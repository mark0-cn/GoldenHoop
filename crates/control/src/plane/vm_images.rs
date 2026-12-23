//! Administrator-only, same-origin QEMU disk ingestion. Public catalog and
//! launch requests only see immutable published version identifiers.
use super::*;
use goldenhoop_control::{
    http::HttpError,
    qemu::{BootDefaults, Registry},
};
use goldenhoop_protocol::{
    ApiError, AuditAction, AuditActor, AuditEvent, AuditPhase, ErrorCode,
    qemu::{self, Import},
};
fn bad() -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, "Invalid QEMU image request")
}
async fn body<T: serde::de::DeserializeOwned>(r: Request<Body>) -> Result<T, ApiError> {
    let bytes = axum::body::to_bytes(r.into_body(), 8192)
        .await
        .map_err(|_| bad())?;
    serde_json::from_slice(&bytes).map_err(|_| bad())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    sha256: String,
    confirmed_clean_sha256: Option<String>,
}
// Keep the original flat request shape strict. A flattened Import can silently
// consume unknown fields instead of rejecting misspelled disk options.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BeginImage {
    image_version: Option<String>,
    name: String,
    format: qemu::Format,
    os: qemu::Guest,
    firmware: qemu::Firmware,
    bus: qemu::Bus,
    managed: bool,
    bytes: u64,
    sha256: Option<String>,
}
impl BeginImage {
    fn into_parts(self) -> (Import, Option<String>) {
        (
            Import {
                name: self.name,
                format: self.format,
                os: self.os,
                firmware: self.firmware,
                bus: self.bus,
                managed: self.managed,
                bytes: self.bytes,
                sha256: self.sha256,
            },
            self.image_version,
        )
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LabelImage {
    sha256: String,
    image_version: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BootChange {
    sha256: String,
    previous: Option<BootDefaults>,
    network_change: Option<NetworkChange>,
    // An explicit null resets the defaults. A missing field is a malformed request.
    #[serde(deserialize_with = "Option::deserialize")]
    boot_defaults: Option<BootDefaults>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NetworkChange {
    previous: goldenhoop_protocol::WorkspaceNetwork,
    next: goldenhoop_protocol::WorkspaceNetwork,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Distribution {
    sha256: String,
    revision: u64,
    grants: Vec<goldenhoop_store::DiskGrant>,
    confirmed_clean_sha256: Option<String>,
}
pub(super) fn reviewed(sha: &str, claim: Option<&str>) -> Result<(), ApiError> {
    if qemu::digest(sha) && claim == Some(sha) {
        return Ok(());
    }
    Err(ApiError::new(
        ErrorCode::Forbidden,
        "Confirm that this exact version was cleared for distribution",
    ))
}
async fn handle(
    vm: &Registry,
    store: &goldenhoop_store::Store,
    req: Request<Body>,
    parts: &[&str],
) -> Result<Response, ApiError> {
    let method = req.method().clone();
    if method == Method::GET && parts == ["images"] {
        let (windows, problem) = match timeout(Duration::from_secs(6), vm.import_profile()).await {
            Ok(Ok(profile)) => (Some(profile), None),
            Ok(Err(e)) => (None, Some(e.message)),
            Err(_) => (None, Some("Provider check timed out".to_string())),
        };
        let mut boot_defaults = std::collections::BTreeMap::new();
        let mut network_defaults = std::collections::BTreeMap::new();
        let items: Vec<_> = vm
            .launch_choices()?
            .into_iter()
            .map(|item| {
                if let Some(value) = item.boot {
                    boot_defaults.insert(item.image.id, value);
                }
                if item.network != goldenhoop_protocol::WorkspaceNetwork::Offline {
                    network_defaults.insert(item.image.id, item.network);
                }
                item.image
            })
            .collect();
        let free_staging = vm
            .max_staging_size()
            .saturating_sub(Registry::staging_usage(&items));
        let local = vm.local_budget(&items)?;
        let projects = store.project_image_references().await?;
        let mut assignments = std::collections::BTreeMap::new();
        for image in items.iter().filter(|img| img.admin_only) {
            let policy = store
                .disk_access(image.id, image.sha256.as_deref().ok_or_else(bad)?)
                .await?;
            assignments.insert(image.id, policy.grants.len());
        }
        return Ok(Json(json!({"items":items,"boot_defaults":boot_defaults,"upload_enabled":vm.uploads_enabled(),"configured_limits":vm.configured_limits(),
          "desktop_web":vm.web_configured(),"network_defaults":network_defaults,
          "projects":projects,"assigned_users":assignments,"clones":vm.clones_enabled(),"disk_tasks":vm.copies_enabled(),"max_bytes":vm.max_size(),"max_disk_bytes":vm.max_disk_size(),
          "max_staging_bytes":vm.max_staging_size(),"remaining_staging_bytes":free_staging,
          "windows_profile":windows,"local_budget_bytes":local,"private_layers":vm.layer_counts(&items)?,"part_bytes":qemu::PART,"problem":problem})).into_response());
    }
    let ["images", raw, rest @ ..] = parts else {
        return Err(bad());
    };
    let id = Uuid::parse_str(raw).map_err(|_| bad())?;
    if id.is_nil() || id.to_string() != *raw {
        return Err(bad());
    }
    if method == Method::PUT && rest == ["boot-defaults"] {
        let change: BootChange = body(req).await?;
        let network = change.network_change.map(|n| (n.previous, n.next));
        if network.is_some_and(|(old, next)| {
            old != next && next != goldenhoop_protocol::WorkspaceNetwork::Offline
        }) && vm.web_gateway().await?.is_none()
        {
            return Err(bad());
        }
        let (defaults, mode) = vm.set_launch_defaults(
            id,
            &change.sha256,
            change.previous,
            change.boot_defaults,
            network,
        )?;
        return Ok(Json(
            json!({"id":id,"sha256":change.sha256,"boot_defaults":defaults,"network_default":mode}),
        )
        .into_response());
    }
    let _lock = matches!(
        rest,
        ["access" | "retire" | "publish" | "purge" | "admin-review"]
    )
    .then(|| vm.distribution_lock(id))
    .transpose()?;
    if matches!(rest, ["retire" | "publish" | "purge" | "admin-review"])
        && store.project_image_references().await?.contains_key(&id)
    {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "Project image still linked; remove project references first",
        ));
    }
    if rest == ["access"] {
        let img = vm.selected(&qemu::environment(id), true)?;
        if !img.admin_only {
            return Err(bad());
        }
        let sha = img.sha256.as_deref().ok_or_else(bad)?;
        let access = match method {
            Method::GET => {
                let roster = accounts::recipients(store).await?;
                let mut access =
                    serde_json::to_value(store.disk_access(id, sha).await?).map_err(|_| bad())?;
                access["users"] = json!(roster);
                return Ok(Json(access).into_response());
            }
            Method::PUT => {
                let raw = axum::body::to_bytes(req.into_body(), 1024 * 1024)
                    .await
                    .map_err(|_| bad())?;
                let next: Distribution = serde_json::from_slice(&raw).map_err(|_| bad())?;
                let before = store.disk_access(id, sha).await?;
                let expands = next.grants.iter().any(|g| {
                    !before.grants.iter().any(|v| {
                        v.user_id == g.user_id && v.can_use && (!g.can_snapshot || v.can_snapshot)
                    })
                });
                if expands && img.spec.os == qemu::Guest::Windows {
                    reviewed(sha, next.confirmed_clean_sha256.as_deref())?;
                }
                store
                    .replace_disk_access(
                        id,
                        sha,
                        goldenhoop_store::DiskAccess {
                            revision: next.revision,
                            sha256: next.sha256,
                            grants: next.grants,
                        },
                    )
                    .await?
            }
            _ => return Err(bad()),
        };
        return Ok(Json(access).into_response());
    }
    let image = match (method, rest) {
        (Method::GET, []) => vm
            .list()?
            .into_iter()
            .find(|item| item.id == id)
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "Unknown upload"))?,
        (Method::PUT, []) => {
            let (spec, image_version) = body::<BeginImage>(req).await?.into_parts();
            vm.check_target(spec.os).await?;
            vm.begin_versioned(id, spec, image_version)?
        }
        (Method::PUT, ["version"]) => {
            let version: LabelImage = body(req).await?;
            vm.label_version(id, &version.sha256, &version.image_version)?
        }
        (Method::PUT, ["parts", index]) => {
            let sha = req
                .headers()
                .get("x-content-sha256")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(bad)?
                .to_owned();
            let offset = index
                .parse::<u64>()
                .map_err(|_| bad())?
                .checked_mul(qemu::PART as u64)
                .ok_or_else(bad)?;
            let bytes = axum::body::to_bytes(req.into_body(), qemu::PART)
                .await
                .map_err(|_| bad())?;
            vm.part(id, offset, &sha, &bytes).await?
        }
        (Method::GET, ["parts", index]) => {
            let p = vm.part_digest(id, index.parse().map_err(|_| bad())?)?;
            return Ok(Json(json!({"sha256":p.sha256,"bytes":p.size_bytes})).into_response());
        }
        (Method::POST, ["verify"]) => vm.verify(id)?,
        (Method::POST, ["admin-review"]) => {
            let review: Review = body(req).await?;
            vm.admin_review(id, &review.sha256).await?
        }
        (Method::POST, [action @ ("publish" | "retire")]) => {
            let review: Review = body(req).await?;
            if *action == "publish"
                && vm
                    .list()?
                    .into_iter()
                    .find(|i| i.id == id)
                    .ok_or_else(bad)?
                    .spec
                    .os
                    == qemu::Guest::Windows
            {
                reviewed(&review.sha256, review.confirmed_clean_sha256.as_deref())?;
            }
            let list = store.disk_access(id, &review.sha256).await?;
            if !list.grants.is_empty() {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "Revoke assigned users before changing distribution",
                ));
            }
            vm.publish(id, &review.sha256, *action == "retire").await?
        }
        (Method::POST, ["purge"]) => {
            let review: Review = body(req).await?;
            if !store
                .disk_access(id, &review.sha256)
                .await?
                .grants
                .is_empty()
            {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "Revoke assigned users first",
                ));
            }
            vm.purge_retired(id, &review.sha256).await?
        }
        (Method::DELETE, []) => vm.cancel(id).await?,
        _ => return Err(bad()),
    };
    Ok(Json(image).into_response())
}
impl Unified {
    pub(super) async fn qemu_images(
        &self,
        hub: &development::Hub,
        req: Request<Body>,
        parts: &[&str],
    ) -> Response {
        let (Some(vm), Some(store)) = (&hub.qemu, &hub.registry) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let mutation = req.method() != Method::GET;
        let audit = AuditEvent {
            actor: AuditActor::Bootstrap,
            key_id: None,
            request_id: Some(Uuid::new_v4()),
            target_id: parts.get(1).and_then(|s| s.parse().ok()),
            sandbox_id: None,
            action: AuditAction::Template,
            phase: AuditPhase::RequestStarted,
            http_status: None,
        };
        if mutation && store.append_audit(&audit).await.is_err() {
            return UNAVAILABLE.into_response();
        }
        let mut out = handle(vm, store, req, parts)
            .await
            .unwrap_or_else(|e| HttpError::from(e).into_response());
        if mutation
            && store
                .append_audit(&AuditEvent {
                    phase: AuditPhase::HttpReturned,
                    http_status: Some(out.status().as_u16()),
                    ..audit
                })
                .await
                .is_err()
        {
            return UNAVAILABLE.into_response();
        }
        out.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        out
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn boot_defaults_require_an_explicit_value_or_reset() {
        use serde_json::{from_value, json};
        let mut change = json!({"sha256":"x"});
        assert!(from_value::<super::BootChange>(change.clone()).is_err());
        change["boot_defaults"] = json!(null);
        assert!(
            from_value::<super::BootChange>(change.clone())
                .unwrap()
                .boot_defaults
                .is_none()
        );
        change["boot_defaults"] = json!({"cpu_millis":2000,"memory_mib":2048,"pvc":"other"});
        assert!(from_value::<super::BootChange>(change).is_err());
    }
    #[test]
    fn upload_label_is_optional_and_never_accepts_extra_inputs() {
        let mut req = serde_json::json!({"name":"test","format":"qcow2","os":"windows","bus":"sata","firmware":"bios","managed":false,"bytes":1024});
        let plain: super::BeginImage = serde_json::from_value(req.clone()).unwrap();
        assert!(plain.image_version.is_none());
        req["image_version"] = serde_json::json!("v4.0.1");
        let named: super::BeginImage = serde_json::from_value(req.clone()).unwrap();
        assert_eq!(named.image_version.as_deref(), Some("v4.0.1"));
        assert_eq!(named.into_parts().0, plain.into_parts().0);
        req["pvc"] = serde_json::json!("unknown");
        assert!(serde_json::from_value::<super::BeginImage>(req).is_err());
    }

    #[test]
    fn clearance_cannot_be_reused_for_another_version() {
        let digest = "a".repeat(64);
        assert!(super::reviewed(&digest, None).is_err());
        assert!(super::reviewed(&digest, Some(&"b".repeat(64))).is_err());
        assert!(super::reviewed(&digest, Some(&digest)).is_ok());
    }
}
