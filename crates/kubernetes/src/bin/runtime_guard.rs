//! Trusted init process for the runsc loopback-only workload profile.
use std::{fs, process::ExitCode};

const GVISOR_MARKER: &str = "/proc/gvisor/kernel_is_gvisor";
const NETWORK_DEVICES: &str = "/proc/net/dev";

fn main() -> ExitCode {
    if !fs::metadata(GVISOR_MARKER).is_ok_and(|marker| marker.is_file()) {
        eprintln!("GoldenHoop init: gVisor runtime marker unavailable");
        return ExitCode::from(41);
    }
    let Ok(devices) = fs::read_to_string(NETWORK_DEVICES) else {
        eprintln!("GoldenHoop init: cannot observe network devices");
        return ExitCode::from(43);
    };
    let mut interfaces = devices.lines().skip(2);
    let only_loopback = interfaces
        .next()
        .and_then(|line| line.split_once(':'))
        .is_some_and(|(name, counters)| name.trim() == "lo" && !counters.trim().is_empty())
        && interfaces.next().is_none();
    if !only_loopback {
        eprintln!("GoldenHoop init: network devices are not limited to loopback");
        return ExitCode::from(42);
    }
    println!("GoldenHoop init: observed gVisor with loopback only");
    ExitCode::SUCCESS
}
