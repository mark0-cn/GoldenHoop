//! Report evidence collected by worker inspection without opening a second
//! serial channel or VNC client when someone refreshes the console.
use super::*;
use chrono::DateTime;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Probe {
    at: DateTime<Utc>,
    machine: MachineStatus,
    guest: GuestStatus,
}

pub(super) fn guest(vm: &Value, managed: bool, pong: bool) -> GuestStatus {
    if managed {
        if pong {
            GuestStatus::AgentReady
        } else {
            GuestStatus::Waiting
        }
    } else if vm["status"]["conditions"]
        .as_array()
        .is_some_and(|conditions| {
            conditions
                .iter()
                .any(|c| c["type"] == "AgentConnected" && c["status"] == "True")
        })
    {
        GuestStatus::GuestAgentConnected
    } else {
        GuestStatus::Unverified
    }
}

impl Registry {
    pub(super) fn mark_display(&self, b: &Binding) -> Result<()> {
        let path = self.binding_path(b.id);
        let _guard = lock(&path.with_extension("lock"))?;
        let mut now: Binding = read(&path)?;
        if now.released
            || now.id != b.id
            || now.intent != b.intent
            || now.vmi != b.vmi
            || now.boot != b.boot
        {
            return Err(conflict("QEMU display belongs to an earlier boot"));
        }
        if !now.display_verified {
            now.display_verified = true;
            atomic(&path, &now)?;
        }
        Ok(())
    }

    pub(super) fn observe(
        &self,
        b: &Binding,
        machine: MachineStatus,
        guest: GuestStatus,
    ) -> Result<()> {
        let now = Utc::now();
        if b.probe.as_ref().is_some_and(|p| {
            p.machine == machine
                && p.guest == guest
                && (0..30).contains(&(now - p.at).num_seconds())
        }) {
            return Ok(());
        }
        let path = self.binding_path(b.id);
        // A reboot, release or newer observation wins the race. Leave the
        // optional signal unknown instead of resurrecting an older generation.
        let _guard = match lock(&path.with_extension("lock")) {
            Ok(f) => f,
            Err(e) if e.code == ErrorCode::Conflict => return Ok(()),
            Err(e) => return Err(e),
        };
        let mut current: Binding = read(&path)?;
        if current.released
            || current.id != b.id
            || current.intent != b.intent
            || current.boot != b.boot
            || current.vmi != b.vmi
            || current.probe.as_ref().map(|p| p.at) != b.probe.as_ref().map(|p| p.at)
        {
            return Ok(());
        }
        current.probe = Some(Probe {
            at: now,
            machine,
            guest,
        });
        atomic(&path, &current)
    }

    /// Project a recent worker observation onto the current logical binding.
    /// This read does not contact a guest, confer permissions, or imply login.
    pub fn vm_status(&self, binding: &SandboxBinding, enrolled: bool) -> VmStatus {
        let stopped = binding.sandbox_id.is_none()
            || matches!(binding.state.as_str(), "stopped" | "terminated" | "failed");
        let mut status = VmStatus {
            machine: if stopped {
                MachineStatus::Stopped
            } else if matches!(
                binding.state.as_str(),
                "starting" | "pending" | "restarting"
            ) {
                MachineStatus::Starting
            } else {
                MachineStatus::Unknown
            },
            display: if !binding.desktop {
                DisplayStatus::Disabled
            } else if stopped {
                DisplayStatus::Unknown
            } else {
                DisplayStatus::Waiting
            },
            guest: GuestStatus::Unverified,
            observed_at: None,
        };
        let Some(id) = binding.sandbox_id.filter(|_| {
            !stopped
                && matches!(
                    binding.state.as_str(),
                    "pending" | "starting" | "running" | "preparing"
                )
        }) else {
            return status;
        };
        let Ok(b) = read::<Binding>(&self.binding_path(id)) else {
            return status;
        };
        if b.id != id
            || !b.provisioned
            || b.vmi.is_none()
            || b.released
            || !profile(&b.profile)
            || b.image
                .split_once('@')
                .is_none_or(|(name, _)| name != binding.environment)
        {
            return status;
        }
        let Some(probe) = b.probe else { return status };
        if !(0..90).contains(&(Utc::now() - probe.at).num_seconds()) {
            status.machine = MachineStatus::Unknown;
            if binding.desktop {
                status.display = DisplayStatus::Unknown;
            }
            return status;
        }
        status.machine = probe.machine;
        status.guest = probe.guest;
        status.observed_at = Some(probe.at);
        if binding.desktop
            && enrolled
            && b.display_verified
            && status.machine == MachineStatus::Running
        {
            status.display = DisplayStatus::Verified;
        }
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn status_is_bound_to_an_observed_boot_and_expires() {
        let (_tmp, r) = crate::qemu::tests::isolated();
        let id = Uuid::new_v4();
        let env = environment(Uuid::new_v4());
        let mut target = SandboxBinding {
            id: Uuid::new_v4(),
            sandbox_id: Some(id),
            generation: 1,
            desktop_workspace_id: Some(id),
            desktop: true,
            name: "guest".into(),
            environment: env.clone(),
            persistence: SandboxPersistence::Temporary,
            state: "running".into(),
            startup_execution: None,
            vm_status: None,
        };
        let mut b = Binding {
            id,
            windows: None,
            web_workspace: None,
            profile: MANAGED.into(),
            image: format!("{env}@sha256:{}", "a".repeat(64)),
            disk: None,
            intent: Uuid::new_v4(),
            vmi: Some(Uuid::new_v4()),
            provisioned: true,
            released: false,
            boot: Uuid::nil(),
            probe: None,
            display_verified: false,
        };
        let path = r.binding_path(id);
        atomic(&path, &b).unwrap();
        r.observe(&b, MachineStatus::Running, GuestStatus::Waiting)
            .unwrap();
        let status = r.vm_status(&target, true);
        assert_eq!(status.machine, MachineStatus::Running);
        assert_eq!(status.display, DisplayStatus::Waiting);
        assert_eq!(status.guest, GuestStatus::Waiting);
        r.mark_display(&b).unwrap();
        assert_eq!(r.vm_status(&target, true).display, DisplayStatus::Verified);
        assert_eq!(r.vm_status(&target, false).display, DisplayStatus::Waiting);
        let old: Binding = read(&path).unwrap();
        b.boot = Uuid::new_v4();
        atomic(&path, &b).unwrap();
        assert!(r.mark_display(&old).is_err());
        r.observe(&old, MachineStatus::Running, GuestStatus::AgentReady)
            .unwrap();
        assert_eq!(r.vm_status(&target, true).guest, GuestStatus::Unverified);
        r.observe(&b, MachineStatus::Running, GuestStatus::AgentReady)
            .unwrap();
        assert_eq!(r.vm_status(&target, true).guest, GuestStatus::AgentReady);
        let mut stale: Binding = read(&path).unwrap();
        stale.probe.as_mut().unwrap().at -= chrono::Duration::seconds(92);
        atomic(&path, &stale).unwrap();
        assert_eq!(r.vm_status(&target, true).guest, GuestStatus::Unverified);
        assert_eq!(r.vm_status(&target, true).machine, MachineStatus::Unknown);
        target.sandbox_id = None;
        assert_eq!(r.vm_status(&target, true).machine, MachineStatus::Stopped);
    }

    #[test]
    fn guest_signals_must_not_be_inferred_from_display_or_scheduling() {
        let mut vm =
            json!({"status":{"phase":"Running","conditions":[{"type":"Ready","status":"True"}]}});
        assert_eq!(guest(&vm, false, false), GuestStatus::Unverified);
        assert_eq!(guest(&vm, true, false), GuestStatus::Waiting);
        vm["status"]["conditions"][0]["type"] = json!("AgentConnected");
        assert_eq!(guest(&vm, false, false), GuestStatus::GuestAgentConnected);
        assert_eq!(guest(&vm, true, false), GuestStatus::Waiting);
        assert_eq!(guest(&vm, true, true), GuestStatus::AgentReady);
        vm["status"]["conditions"][0]["status"] = json!("False");
        assert_eq!(guest(&vm, false, false), GuestStatus::Unverified);
    }
}
