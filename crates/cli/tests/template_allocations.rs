//! A succeeded operation cannot make an unconfirmed original target Running.
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

struct Server {
    stop: Arc<AtomicBool>,
    task: Option<thread::JoinHandle<()>>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(task) = self.task.take() {
            task.join().unwrap();
        }
    }
}
struct Child(Option<std::process::Child>);
impl Drop for Child {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[test]
fn successful_allocation_operation_requires_the_original_target_to_be_confirmed_running() {
    allocation_wait_refuses_unconfirmed(false);
}

#[test]
fn successful_allocation_operation_cannot_hide_an_unknown_original_startup() {
    allocation_wait_refuses_unconfirmed(true);
}

fn allocation_wait_refuses_unconfirmed(startup_unknown: bool) {
    let (template, version, target, op) = (
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    let operation = json!({"id":op,"resource_id":target,"state":"succeeded","created_at":"2026-01-01T00:00:00Z","finished_at":"2026-01-01T00:00:01Z","error":null});
    let mut pending = json!({"template_id":template,"version_id":version,"version_sha256":"a".repeat(64),
        "sandbox":{"id":target,"profile":"fixture","image":"fixture-image","state":"pending","desired_state":"running","cleanup":"pending","created_at":"2026-01-01T00:00:00Z","expires_at":"2099-01-01T00:05:00Z","observed_at":null,"resources":{"cpu_millis":500,"memory_bytes":268435456,"pids":64},"metadata":{},"reason":null},
        "operation":{"id":op,"resource_id":target,"state":"pending","created_at":"2026-01-01T00:00:00Z","finished_at":null,"error":null}});
    let startup = Uuid::new_v4();
    if startup_unknown {
        pending["startup"] = json!({"id":startup,"sandbox_id":target,"state":"pending",
            "exit_code":null,"created_at":"2026-01-01T00:00:00Z","started_at":null,
            "finished_at":null,"output_truncated":false,"cleanup":"not_required","reason":null});
    }
    let mut unknown = pending.clone();
    unknown["sandbox"]["state"] = json!("unknown");
    unknown["sandbox"]["cleanup"] = json!("unknown");
    unknown["operation"] = operation.clone();
    if startup_unknown {
        unknown["sandbox"]["state"] = json!("running");
        unknown["sandbox"]["cleanup"] = json!("pending");
        unknown["startup"]["state"] = json!("unknown");
        unknown["startup"]["cleanup"] = json!("unknown");
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let requests = seen.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let task = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !stopped.load(Ordering::SeqCst) && Instant::now() < deadline {
            let mut socket = match listener.accept() {
                Ok((socket, _)) => socket,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut data = Vec::new();
            let mut buf = [0u8; 4096];
            let header = loop {
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0);
                data.extend_from_slice(&buf[..n]);
                assert!(data.len() < 16384);
                if let Some(end) = data.windows(4).position(|v| v == b"\r\n\r\n") {
                    break end + 4;
                }
            };
            let headers = String::from_utf8(data[..header].to_vec()).unwrap();
            let length = headers
                .lines()
                .find_map(|line| {
                    line.split_once(':')
                        .filter(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                        .map(|(_, value)| value.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            while data.len() < header + length {
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0);
                data.extend_from_slice(&buf[..n]);
            }
            let route = headers.lines().next().unwrap().to_owned();
            requests.lock().unwrap().push(route.clone());
            let value = if route.starts_with("POST ") {
                assert!(route.contains(&format!("/v1/templates/{template}/allocations")));
                assert!(
                    headers
                        .to_lowercase()
                        .contains("idempotency-key: original-key")
                );
                assert_eq!(
                    serde_json::from_slice::<serde_json::Value>(&data[header..header + length])
                        .unwrap(),
                    json!({"version_id":version})
                );
                &pending
            } else if route.contains("/v1/operations/") {
                &operation
            } else {
                assert!(route.contains(&format!("/v1/sandboxes/{target}/template-allocation")));
                &unknown
            };
            let body = value.to_string();
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        }
    });
    let _server = Server {
        stop,
        task: Some(task),
    };
    let mut child = Child(Some(
        Command::new(env!("CARGO_BIN_EXE_goldenhoop"))
            .args([
                "--endpoint",
                &endpoint,
                "templates",
                "allocate",
                &template.to_string(),
                "--version",
                &version.to_string(),
                "--idempotency-key",
                "original-key",
            ])
            .env(
                "GOLDENHOOP_API_TOKEN",
                "template-allocation-cli-fixture-token-0123456789",
            )
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    ));
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.0.as_mut().unwrap().try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    let output = child.0.take().unwrap().wait_with_output().unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("original template target is not confirmed Running"),
        "{stderr}"
    );
    assert!(
        stderr.contains("idempotency_key=original-key")
            && stderr.contains(&format!("sandbox_id={target}"))
            && stderr.contains(&format!("operation_id={op}"))
    );
    if startup_unknown {
        assert!(stderr.contains(&format!("startup_execution_id={startup}")));
    }
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 3);
    assert!(!seen.iter().any(|v| v.starts_with("DELETE ")));
}
