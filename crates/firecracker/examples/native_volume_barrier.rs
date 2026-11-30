//! Hardware fixture for a VM launched by firecracker_native_volume_contract.py.
//! The regular manager has no volume snapshot route in this increment.
#[cfg(target_os = "linux")]
mod linux {
    use goldenhoop_firecracker::{
        agent::AgentClient,
        api::{ApiClient, PeerIdentity},
        control::{GuestVolumeBarrierOperation, volume_boot::GuestVolumeBoot},
        machine::ProcessObservation,
    };
    use goldenhoop_protocol::{AgentReply, AgentRequest, AgentResponse, ErrorCode};
    use serde::Deserialize;
    use std::{fs, io::Read, path::PathBuf, time::Duration};
    use uuid::Uuid;

    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Action {
        Quiesce,
        Status,
        Thaw,
        RequireBlocked,
        RequireReady,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        jail: PathBuf,
        process: ProcessObservation,
        guest: GuestVolumeBoot,
        barrier: Uuid,
        action: Action,
    }

    fn verify_peer(process: &ProcessObservation) -> Result<(), Box<dyn std::error::Error>> {
        let stat = fs::read_to_string(format!("/proc/{}/stat", process.pid))?;
        let ticks: u64 = stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().nth(19))
            .ok_or("fixture VMM start time is absent")?
            .parse()?;
        let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
        if ticks != process.start_ticks || boot.trim() != process.boot_id || process.uid != 10000 {
            return Err("fixture VMM process identity differs".into());
        }
        Ok(())
    }

    pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
        let mut args = std::env::args_os().skip(1);
        let request_file = args.next().ok_or("original fixture request is required")?;
        if args.next().is_some() || unsafe { libc::geteuid() } != 0 {
            return Err("expected a root-owned original KVM fixture".into());
        }
        let mut data = Vec::new();
        fs::File::open(request_file)?
            .take(32769)
            .read_to_end(&mut data)?;
        if data.len() > 32768 {
            return Err("fixture request exceeds its bound".into());
        }
        let request: Request = serde_json::from_slice(&data)?;
        verify_peer(&request.process)?;
        let peer = PeerIdentity {
            pid: request.process.pid,
            uid: request.process.uid,
            instance: request.guest.generation,
        };
        let limit = Duration::from_secs(15);
        let api = ApiClient::new(request.jail.join("api.sock"), peer, limit)?;
        let client = AgentClient::new(api, request.jail.join("vsock.sock"), 52, limit)?;
        let original = client
            .control_info()
            .await?
            .volumes
            .ok_or("guest mount report absent")?;
        original.validate(&request.guest)?;
        let output = match request.action {
            Action::RequireBlocked | Action::RequireReady => {
                let reply = client.rpc_reply(&AgentRequest::Ping).await?;
                let good = match (&request.action, &reply) {
                    (Action::RequireBlocked, AgentReply::Error(error)) => {
                        error.code == ErrorCode::InvalidState
                    }
                    (Action::RequireReady, AgentReply::Success(AgentResponse::Pong { .. })) => true,
                    _ => false,
                };
                if !good {
                    return Err(format!("unexpected actual workload admission: {reply:?}").into());
                }
                serde_json::to_value(reply)?
            }
            action => {
                let operation = match action {
                    Action::Quiesce => GuestVolumeBarrierOperation::Quiesce,
                    Action::Status => GuestVolumeBarrierOperation::Status,
                    Action::Thaw => GuestVolumeBarrierOperation::Thaw,
                    _ => unreachable!(),
                };
                serde_json::to_value(
                    client
                        .volume_barrier(&original, request.barrier, operation)
                        .await?,
                )?
            }
        };
        verify_peer(&request.process)?;
        println!("{}", serde_json::to_string(&output)?);
        Ok(())
    }
}

#[cfg(target_os = "linux")]
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    linux::run().await
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("native volume barrier fixture requires the Linux KVM runner");
    std::process::exit(2);
}
