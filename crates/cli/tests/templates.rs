//! Actual CLI must confirm the version after a successful retire operation.
use serde_json::json;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Command, Stdio},
    sync::{
        Arc,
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
            let _ = task.join();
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
fn successful_retire_operation_cannot_make_unconfirmed_version_closure_a_cli_success() {
    let (template, version, op, snapshot) = (
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    let operation = json!({"id":op,"resource_id":version,"state":"succeeded","created_at":"2026-01-01T00:00:00Z","finished_at":"2026-01-01T00:00:01Z","error":null});
    let record = json!({"id":version,"template_id":template,"snapshot_id":snapshot,"definition":{"defaults":{"profile":"fixture","image":"fixture-image"}},"version_sha256":"a".repeat(64),"expected_current":null,"state":"retiring","created_at":"2026-01-01T00:00:00Z","publication_operation":Uuid::new_v4(),"retire_operation":op,"error":null});
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let endpoint = format!("http://{address}");
    let (accepted, acceptance) = std::sync::mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let task = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !stopped.load(Ordering::SeqCst) && Instant::now() < deadline {
            let (mut socket, _) = match listener.accept() {
                Ok(value) => value,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            // Windows accept inherits listener properties. The accept loop is
            // nonblocking, while each bounded HTTP exchange intentionally blocks.
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let _ = accepted.send(());
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !request.windows(4).any(|s| s == b"\r\n\r\n") {
                let n = socket.read(&mut buffer).unwrap();
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..n]);
                assert!(request.len() < 65_536);
            }
            let request = String::from_utf8(request).unwrap();
            let line = request.lines().next().unwrap();
            let response = if line.starts_with("DELETE ") || line.contains("/operations/") {
                &operation
            } else {
                &record
            };
            let body = response.to_string();
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",body.len(),body).unwrap();
        }
    });
    let _server = Server {
        stop,
        task: Some(task),
    };
    // Withhold headers after acceptance so reading before data is exercised,
    // rather than depending on whether the CLI's first packet has already arrived.
    let mut delayed = TcpStream::connect(address).unwrap();
    delayed
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    acceptance.recv_timeout(Duration::from_secs(2)).unwrap();
    thread::sleep(Duration::from_millis(50));
    delayed
        .write_all(b"GET /fixture-probe HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut response = Vec::new();
    delayed.read_to_end(&mut response).unwrap();
    assert!(response.starts_with(b"HTTP/1.1 200 OK\r\n"));
    drop(delayed);
    let mut child = Child(Some(
        Command::new(env!("CARGO_BIN_EXE_goldenhoop"))
            .args([
                "--endpoint",
                &endpoint,
                "templates",
                "retire-version",
                &template.to_string(),
                &version.to_string(),
                "--idempotency-key",
                "original-close-key",
            ])
            .env(
                "GOLDENHOOP_API_TOKEN",
                "template-cli-fixture-token-0123456789",
            )
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    ));
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.0.as_mut().unwrap().try_wait().unwrap().is_none() {
        assert!(
            Instant::now() < deadline,
            "owned CLI exceeded its test deadline"
        );
        thread::sleep(Duration::from_millis(5));
    }
    let result = child.0.take().unwrap().wait_with_output().unwrap();
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("template version closure is not confirmed")
    );
}
