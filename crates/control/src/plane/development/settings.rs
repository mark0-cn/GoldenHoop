//! Defaults for new processes. Existing processes keep their inherited state.
use super::*;

pub(super) fn project_dir() -> String {
    "/workspace/project".into()
}

impl Settings {
    pub(super) fn valid_defaults(&self) -> bool {
        let cwd = &self.working_directory;
        let valid_path = (self.memory && cwd == "/workspace")
            || cwd == "/workspace/project"
            || cwd
                .strip_prefix("/workspace/project/")
                .is_some_and(|suffix| {
                    suffix.split('/').all(|s| {
                        !s.is_empty() && s != "." && s != ".." && !s.chars().any(char::is_control)
                    })
                });
        valid_path
            && cwd.len() <= 1024
            && self.startup.len() <= 4096
            && !self.startup.contains('\0')
            && goldenhoop_core::variables::validate(&self.variables, 32).is_ok()
            && goldenhoop_core::variables::validate(&self.template_variables, 32).is_ok()
            && goldenhoop_core::variables::validate(&self.labels, 16).is_ok()
            && self
                .labels
                .values()
                .all(|v| v.len() <= 120 && !v.chars().any(char::is_control))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VariableChange {
    expected_revision: u64,
    connections: Option<BTreeMap<String, Uuid>>,
    sandbox_id: Option<Uuid>,
    variables: BTreeMap<String, String>,
}

impl Hub {
    pub(super) async fn change_variables(
        &self,
        w: &mut Workspace,
        body: Value,
    ) -> Result<Response, Fault> {
        let change: VariableChange = serde_json::from_value(body).map_err(|_| invalid())?;
        if change.expected_revision != w.settings_revision || change.sandbox_id != w.sandbox {
            return Err(Fault::conflict(
                "Environment or sandbox changed. Reload before editing",
            ));
        }
        goldenhoop_core::variables::validate(&change.variables, 32).map_err(|_| {
            Fault(
                StatusCode::BAD_REQUEST,
                "Check variable names and remove credentials or proxy settings",
            )
        })?;
        let mut candidate = w.settings.clone();
        candidate.variables = change.variables;
        if let Some(connections) = change.connections {
            candidate.connections = connections;
        }
        self.check_connections(w.owner, &candidate).await?;
        if w.settings != candidate {
            w.settings = candidate;
            w.settings_revision = w.settings_revision.checked_add(1).ok_or_else(invalid)?;
            self.update(w).await?;
        }
        Ok(Json(&*w).into_response())
    }
}

impl Unified {
    /// Run only an explicitly configured startup command. A retry against the
    /// same lease reuses the execution, even if the admission reply was lost.
    pub(super) async fn start_user_command(
        &self,
        hub: &Hub,
        w: &Workspace,
        sid: Uuid,
    ) -> Result<Uuid, Fault> {
        let mut spec = if w.settings.vm() {
            CommandSpec::new([
                "powershell.exe",
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &w.settings.startup,
            ])
        } else {
            CommandSpec::new(["/bin/sh", "-c", &w.settings.startup])
        };
        spec.timeout_seconds = w.settings.ttl_seconds.saturating_sub(60).max(1);
        self.configure_command(hub, w, sid, &mut spec, "commands")?;
        let execution: goldenhoop_protocol::Execution = self
            .dev_member()?
            .submit(
                &format!("/v1/sandboxes/{sid}/commands"),
                &format!("init-{}-{}", w.id, w.lease),
                &spec,
            )
            .await?;
        if execution.sandbox_id != sid {
            return Err(internal());
        }
        Ok(execution.id)
    }
}
