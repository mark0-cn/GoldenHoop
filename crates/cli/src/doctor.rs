use chrono::{DateTime, Utc};
use goldenhoop_client::{CleanupState, DesiredState, Sandbox, SandboxState};
use serde_json::{Value, json};

fn cleanup_signal(
    desired: DesiredState,
    state: SandboxState,
    cleanup: CleanupState,
    observation_age_seconds: Option<i64>,
    stale_seconds: u32,
) -> Option<&'static str> {
    if cleanup == CleanupState::Unknown {
        return Some("cleanup_unknown");
    }
    let retiring = desired == DesiredState::Terminated
        || matches!(
            state,
            SandboxState::Stopping | SandboxState::Terminated | SandboxState::Failed
        );
    if !retiring || cleanup != CleanupState::Pending {
        return None;
    }
    Some(match observation_age_seconds {
        Some(age) if age >= i64::from(stale_seconds) => "cleanup_observation_stale",
        Some(_) => "cleanup_pending",
        None => "cleanup_observation_missing",
    })
}

pub(crate) fn sandbox(
    sandbox: &Sandbox,
    now: DateTime<Utc>,
    stale_seconds: u32,
    include_healthy: bool,
) -> Option<Value> {
    let age = sandbox
        .observed_at
        .map(|at| now.signed_duration_since(at).num_seconds())
        .filter(|seconds| *seconds >= 0);
    let collecting = cleanup_signal(
        sandbox.desired_state,
        sandbox.state,
        sandbox.cleanup,
        age,
        stale_seconds,
    );
    let attention = sandbox.state == SandboxState::Failed || collecting.is_some();
    (attention || include_healthy).then(|| {
        json!({
            "id": sandbox.id,
            "profile": sandbox.profile,
            "state": sandbox.state,
            "desired_state": sandbox.desired_state,
            "cleanup": sandbox.cleanup,
            "observed_at": sandbox.observed_at,
            "observation_age_seconds": age,
            "cleanup_signal": collecting,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cleanup_age_applies_only_when_retiring() {
        assert_eq!(
            cleanup_signal(
                DesiredState::Running,
                SandboxState::Running,
                CleanupState::Pending,
                Some(900),
                300
            ),
            None
        );
        assert_eq!(
            cleanup_signal(
                DesiredState::Terminated,
                SandboxState::Stopping,
                CleanupState::Pending,
                Some(300),
                300
            ),
            Some("cleanup_observation_stale")
        );
        assert_eq!(
            cleanup_signal(
                DesiredState::Terminated,
                SandboxState::Failed,
                CleanupState::Pending,
                None,
                300
            ),
            Some("cleanup_observation_missing")
        );
    }

    #[test]
    fn unknown_cleanup_is_reported_even_without_an_observation() {
        assert_eq!(
            cleanup_signal(
                DesiredState::Running,
                SandboxState::Unknown,
                CleanupState::Unknown,
                None,
                300
            ),
            Some("cleanup_unknown")
        );
        assert_eq!(
            cleanup_signal(
                DesiredState::Terminated,
                SandboxState::Terminated,
                CleanupState::Complete,
                Some(900),
                300
            ),
            None
        );
    }
}
