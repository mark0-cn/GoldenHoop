//! Trusted init process. Kata waits for the original node's authorization.
use std::{fs, process::ExitCode};

const GVISOR_MARKER: &str = "/proc/gvisor/kernel_is_gvisor";
const NETWORK_DEVICES: &str = "/proc/net/dev";

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if !args.is_empty() {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            return match args.as_slice() {
                [action] if action == "kata-hold" => kata::hold(),
                [action] if action == "kata-authorize" => kata::authorize(),
                [action] if action == "kata-ready" => kata::ready(),
                _ => ExitCode::from(44),
            };
        }
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        return ExitCode::from(44);
    }
    if !fs::metadata(GVISOR_MARKER).is_ok_and(|marker| marker.is_file()) {
        eprintln!("GoldenHoop init: gVisor runtime marker unavailable");
        return ExitCode::from(41);
    }
    match loopback_only() {
        Ok(true) => {}
        Ok(false) => {
            eprintln!("GoldenHoop init: network devices are not limited to loopback");
            return ExitCode::from(42);
        }
        Err(_) => {
            eprintln!("GoldenHoop init: cannot observe network devices");
            return ExitCode::from(43);
        }
    }
    println!("GoldenHoop init: observed gVisor with loopback only");
    ExitCode::SUCCESS
}

fn loopback_only() -> std::io::Result<bool> {
    let devices = fs::read_to_string(NETWORK_DEVICES)?;
    let mut interfaces = devices.lines().skip(2);
    Ok(interfaces
        .next()
        .and_then(|line| line.split_once(':'))
        .is_some_and(|(name, counters)| name.trim() == "lo" && !counters.trim().is_empty())
        && interfaces.next().is_none())
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod kata {
    use std::{
        io::{self, Read, Write},
        os::{
            linux::net::SocketAddrExt,
            unix::net::{SocketAddr, UnixListener, UnixStream},
        },
        process::ExitCode,
        thread,
        time::{Duration, Instant},
    };

    const GATE: &[u8] = b"goldenhoop-kata-start-v1";
    const REQUEST: &[u8; 9] = b"authorize";
    const PROBE: &[u8; 9] = b"readiness";
    const ACK: &[u8; 8] = b"accepted";
    const IO: Duration = Duration::from_secs(2);
    const DEADLINE: Duration = Duration::from_secs(180);

    pub(super) fn hold() -> ExitCode {
        finish(wait_for_node())
    }

    pub(super) fn authorize() -> ExitCode {
        finish(ask_guard(REQUEST, "kata-start-authorized"))
    }

    pub(super) fn ready() -> ExitCode {
        finish(ask_guard(PROBE, "kata-start-ready"))
    }

    fn finish(result: io::Result<()>) -> ExitCode {
        match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("GoldenHoop Kata init: {error}");
                ExitCode::from(45)
            }
        }
    }

    fn require_loopback() -> io::Result<()> {
        if super::loopback_only()? {
            Ok(())
        } else {
            Err(io::Error::other(
                "guest interfaces are not limited to loopback",
            ))
        }
    }

    fn wait_for_node() -> io::Result<()> {
        require_loopback()?;
        // The abstract address lives in the guest's network namespace. This
        // ordinary init container runs before any other Pod process.
        let address = SocketAddr::from_abstract_name(GATE)?;
        let listener = UnixListener::bind_addr(&address)?;
        listener.set_nonblocking(true)?;
        println!("kata-start-held");
        let deadline = Instant::now() + DEADLINE;
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut peer, _)) => {
                    peer.set_read_timeout(Some(IO))?;
                    peer.set_write_timeout(Some(IO))?;
                    let mut request = [0; REQUEST.len()];
                    if peer.read_exact(&mut request).is_ok()
                        && (&request == REQUEST || &request == PROBE)
                    {
                        require_loopback()?;
                        peer.write_all(ACK)?;
                        if &request == PROBE {
                            continue;
                        }
                        let mut end = [0];
                        if peer.read(&mut end)? == 0 {
                            // Kubernetes reports actual workload startup.
                            return Ok(());
                        }
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "node authorization did not arrive",
        ))
    }

    fn ask_guard(request: &[u8], receipt: &str) -> io::Result<()> {
        require_loopback()?;
        let mut peer = UnixStream::connect_addr(&SocketAddr::from_abstract_name(GATE)?)?;
        peer.set_read_timeout(Some(IO))?;
        peer.set_write_timeout(Some(IO))?;
        peer.write_all(request)?;
        let mut reply = [0; ACK.len()];
        peer.read_exact(&mut reply)?;
        if &reply != ACK {
            return Err(io::Error::other("invalid guard acknowledgment"));
        }
        println!("{receipt}");
        io::stdout().flush()?;
        Ok(())
    }
}
