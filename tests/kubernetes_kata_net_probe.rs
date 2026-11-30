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
        _ => Err(io::Error::other("invalid fixture action")),
    }
}
