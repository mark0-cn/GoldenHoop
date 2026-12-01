use std::process::ExitCode;

use goldenhoop_protocol::{MAX_SANDBOX_GPUS, NVIDIA_PROBE_OUTPUT_BYTES, NvidiaProbeReceipt};
use uuid::Uuid;

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[path = "nvidia_probe/cuda.rs"]
mod cuda;

fn arguments(mut args: impl Iterator<Item = String>) -> Option<(u32, Uuid)> {
    if args.next()?.as_str() != "--devices" {
        return None;
    }
    let count = args.next()?;
    let devices: u32 = count.parse().ok()?;
    if devices > MAX_SANDBOX_GPUS || devices.to_string() != count {
        return None;
    }
    if args.next()?.as_str() != "--challenge" {
        return None;
    }
    let challenge = args.next()?;
    let id: Uuid = challenge.parse().ok()?;
    (!id.is_nil() && id.simple().to_string() == challenge && args.next().is_none())
        .then_some((devices, id))
}

fn observe(devices: u32, id: Uuid) -> Result<NvidiaProbeReceipt, String> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    {
        cuda::observe(devices, id)
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
    {
        let _ = (devices, id);
        Err("the NVIDIA probe requires Linux x86-64 with glibc".into())
    }
}

fn run() -> Result<(), String> {
    let (devices, id) = arguments(std::env::args().skip(1))
        .ok_or("expected --devices <0..16> --challenge <nonzero lowercase UUID without hyphens>")?;
    let proof = observe(devices, id)?;
    if !proof.verifies(id, devices) {
        return Err("NVIDIA probe result does not match its request".into());
    }
    let output = serde_json::to_string(&proof).map_err(|_| "cannot encode NVIDIA probe receipt")?;
    if output.len() as u64 >= NVIDIA_PROBE_OUTPUT_BYTES {
        return Err("NVIDIA probe receipt exceeds the output bound".into());
    }
    println!("{output}");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
