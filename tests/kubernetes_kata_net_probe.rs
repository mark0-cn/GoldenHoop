//! A small, static TCP peer embedded in the owned Kata network fixture.
use std::{
    env, fs,
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    time::Duration,
};

const PORT: u16 = 30803;
const TIMEOUT: Duration = Duration::from_secs(2);

fn valid_marker(marker: &str) -> io::Result<()> {
    if marker.len() == 32 && marker.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(io::Error::other("invalid fixture marker"))
    }
}

fn serve(marker: &str) -> io::Result<()> {
    valid_marker(marker)?;
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT))?;
    for incoming in listener.incoming() {
        let mut stream = incoming?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        // A readiness or negative test may close without reading.
        let _ = stream.write_all(marker.as_bytes());
    }
    Ok(())
}

fn dial(address: &str, marker: &str) -> io::Result<bool> {
    valid_marker(marker)?;
    let address = address
        .parse::<Ipv4Addr>()
        .map_err(|_| io::Error::other("expected a literal IPv4 address"))?;
    let mut conn = match TcpStream::connect_timeout(&SocketAddr::from((address, PORT)), TIMEOUT) {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::ConnectionRefused
                    | io::ErrorKind::TimedOut
                    | io::ErrorKind::HostUnreachable
                    | io::ErrorKind::NetworkUnreachable
            ) =>
        {
            return Ok(false);
        }
        Err(error) => return Err(error),
    };
    conn.set_read_timeout(Some(TIMEOUT))?;
    let mut reply = [0; 32];
    conn.read_exact(&mut reply)?;
    if reply != marker.as_bytes() {
        return Err(io::Error::other("connected to the wrong fixture peer"));
    }
    Ok(true)
}

fn interfaces() -> io::Result<()> {
    let mut names = fs::read_dir("/sys/class/net")?
        .map(|entry| entry.map(|e| e.file_name()))
        .collect::<Result<Vec<_>, _>>()?;
    names.sort();
    for name in names {
        println!("{}", name.to_string_lossy());
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [action, marker] if action == "listen" => serve(marker),
        [action, address, marker] if action == "dial" => {
            println!(
                "{}",
                if dial(address, marker)? {
                    "connected"
                } else {
                    "blocked"
                }
            );
            Ok(())
        }
        [action, marker] if action == "ready" => {
            if dial("127.0.0.1", marker)? {
                Ok(())
            } else {
                Err(io::Error::other("fixture listener is not ready"))
            }
        }
        [action] if action == "interfaces" => interfaces(),
        [action] if action == "supervisor-limits" => supervisor_limits(),
        [action] if action == "workload-limits" => workload_limits(),
        [action] if action == "gateway-once" => {
            use std::io::Write;
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open("/workspace/gateway-once.txt")?
                .write_all(b"once\n")?;
            std::thread::sleep(std::time::Duration::from_secs(7));
            workload_limits()
        }
        _ => Err(io::Error::other("invalid fixture action")),
    }
}

fn supervisor_limits() -> io::Result<()> {
    let command = fs::read("/proc/1/cmdline")?;
    if !command.starts_with(b"/usr/local/bin/goldenhoop-agent\0serve\0--guest-task-limit\0") {
        return Err(io::Error::other(
            "the container supervisor is not the pinned agent",
        ));
    }
    let status = fs::read_to_string("/proc/1/status")?;
    if !status.lines().any(|line| {
        line.strip_prefix("NoNewPrivs:")
            .is_some_and(|value| value.trim() == "1")
    }) {
        return Err(io::Error::other(
            "supervisor does not enforce no new privileges",
        ));
    }
    print_task_limit("/proc/1/limits")
}

fn workload_limits() -> io::Result<()> {
    let status = fs::read_to_string("/proc/self/status")?;
    for identity in ["Uid:", "Gid:"] {
        if !status.lines().any(|line| {
            line.strip_prefix(identity)
                .is_some_and(|value| value.split_whitespace().eq(["1000"; 4]))
        }) {
            return Err(io::Error::other(
                "the routed command did not use the workload identity",
            ));
        }
    }
    if !status.lines().any(|line| {
        line.strip_prefix("NoNewPrivs:")
            .is_some_and(|value| value.trim() == "1")
    }) {
        return Err(io::Error::other(
            "the routed command permits new privileges",
        ));
    }
    print_task_limit("/proc/self/limits")
}

fn print_task_limit(path: &str) -> io::Result<()> {
    let limits = fs::read_to_string(path)?;
    let process_limit = limits
        .lines()
        .find_map(|line| line.strip_prefix("Max processes"))
        .map(|limits| limits.split_whitespace().collect::<Vec<_>>())
        .filter(|fields| fields.len() == 3)
        .ok_or_else(|| io::Error::other("missing workload task limit"))?;
    println!("{} {}", process_limit[0], process_limit[1]);
    Ok(())
}
