//! Transfer bounded, hashed chunks via the existing workload file API.
//! The archive never gets expanded or executed on the gateway.
use super::*;
use tokio::time::{Instant, sleep};
const CHUNK: usize = 4 * 1024 * 1024;
fn unavailable() -> Fault {
    Fault(
        UNAVAILABLE,
        "Workspace operation did not finish. Keep the current session and retry",
    )
}
pub(super) async fn running(member: &Member, sid: Uuid) -> Result<(), Fault> {
    let started = Instant::now();
    loop {
        let b = member.get(&format!("/v1/sandboxes/{sid}")).await?;
        if b["id"] != sid.to_string() {
            return Err(unavailable());
        }
        if b["state"] == "running" {
            return Ok(());
        }
        let managed = b["profile"] == goldenhoop_protocol::qemu::MANAGED;
        let budget = Duration::from_secs(if managed { 420 } else { 240 });
        if b["state"] == "failed" || b["state"] == "terminated" || started.elapsed() >= budget {
            return Err(unavailable());
        }
        sleep(Duration::from_millis(
            if managed && started.elapsed().as_secs() > 10 {
                1500
            } else {
                450
            },
        ))
        .await;
    }
}
pub(super) async fn close(member: &Member, sid: Uuid) -> Result<(), Fault> {
    let path = format!("/v1/sandboxes/{sid}");
    let _: Value = member
        .exchange(Method::DELETE, &path, Some(b"null".to_vec()))
        .await?;
    let started = Instant::now();
    loop {
        let b = member.get(&path).await?;
        if b["id"] != sid.to_string() {
            return Err(unavailable());
        }
        if b["cleanup"] == "complete" {
            return Ok(());
        }
        // The guest has a 60s ACPI grace period, followed by launcher and
        // attachment cleanup. Do not report a failed stop halfway through it.
        let vm = b["profile"]
            .as_str()
            .is_some_and(goldenhoop_protocol::qemu::profile);
        let wait = started.elapsed();
        if wait >= Duration::from_secs(if vm { 180 } else { 45 }) {
            return Err(unavailable());
        }
        sleep(Duration::from_millis(if vm && wait.as_secs() >= 10 {
            1500
        } else {
            450
        }))
        .await;
    }
}
pub(super) async fn execute(
    m: &Member,
    id: Uuid,
    script: &str,
    params: &[&str],
) -> Result<(), Fault> {
    let spec = CommandSpec::new(
        ["/bin/sh", "-ceu", script, "development"]
            .into_iter()
            .chain(params.iter().copied()),
    );
    execute_spec(m, id, spec).await
}
async fn execute_spec(m: &Member, id: Uuid, mut spec: CommandSpec) -> Result<(), Fault> {
    spec.timeout_seconds = 250;
    spec.max_output_bytes = 65536;
    // A probe can overlap the first reconciler observation. Keep one
    // idempotency key across transient rejections. Never replay a command
    // after it was accepted, or fall back to a different runtime.
    let key = Uuid::new_v4().to_string();
    let path = format!("/v1/sandboxes/{id}/commands");
    let admission = Instant::now() + Duration::from_secs(10);
    let job: Value = loop {
        match m.submit(&path, &key, &spec).await {
            Ok(job) => break job,
            Err(Fault(CONFLICT | UNAVAILABLE, _)) if Instant::now() < admission => {
                sleep(Duration::from_millis(450)).await
            }
            Err(err) => return Err(err),
        }
    };
    if job["sandbox_id"] != id.to_string() {
        return Err(unavailable());
    }
    let op =
        Uuid::parse_str(job["id"].as_str().ok_or_else(unavailable)?).map_err(|_| unavailable())?;
    let deadline = Instant::now() + Duration::from_secs(262);
    let mut pending = 0;
    loop {
        let v = m.get(&format!("/v1/executions/{op}")).await?;
        if v["sandbox_id"] != id.to_string() || v["id"] != op.to_string() {
            return Err(unavailable());
        }
        if v["state"] == "succeeded" && v["exit_code"] == 0 && v["cleanup"] == "complete" {
            return Ok(());
        }
        if v["state"] == "failed" && v["exit_code"] == 4 {
            return Err(Fault::conflict(
                "Project archive not saved. Check file permissions or stop busy writers",
            ));
        }
        if v["state"] == "pending" {
            pending += 1;
            if pending > 30 {
                let _: Result<Value, _> = m
                    .exchange(
                        Method::POST,
                        &format!("/v1/executions/{op}/cancel"),
                        Some(b"null".to_vec()),
                    )
                    .await;
                return Err(Fault::conflict(
                    "Finish running commands and close terminals before saving",
                ));
            }
        }
        let awaiting_cleanup =
            v["state"] == "succeeded" && v["exit_code"] == 0 && v["cleanup"] == "pending";
        if (!awaiting_cleanup
            && !matches!(v["state"].as_str(), Some("running" | "pending" | "queued")))
            || Instant::now() >= deadline
        {
            return Err(unavailable());
        }
        sleep(Duration::from_millis(400)).await;
    }
}
async fn read(m: &Member, sid: Uuid, name: &str) -> Result<Vec<u8>, Fault> {
    let path = format!("/v1/sandboxes/{sid}/files?path={name}&max_bytes={CHUNK}");
    let deadline = Instant::now() + Duration::from_secs(10);
    let v = loop {
        match m.get(&path).await {
            Ok(row) => break row,
            Err(CONFLICT | UNAVAILABLE) if Instant::now() < deadline => {
                sleep(Duration::from_millis(450)).await
            }
            Err(s) => return Err(s.into()),
        }
    };
    STANDARD
        .decode(v["data_base64"].as_str().ok_or_else(unavailable)?)
        .map_err(|_| unavailable())
}
pub(super) async fn prepare(
    m: &Member,
    sid: Uuid,
    archive: Option<Vec<u8>>,
    lease: Uuid,
) -> Result<u64, Fault> {
    let prefix = format!("gh-{}", lease.simple());
    let hash = push_archive(m, sid, archive, &prefix).await?;
    prepare_linux(m, sid, &prefix, &hash).await
}
async fn push_archive(
    m: &Member,
    sid: Uuid,
    archive: Option<Vec<u8>>,
    prefix: &str,
) -> Result<String, Fault> {
    let hash = if let Some(bytes) = archive {
        for (i, data) in bytes.chunks(CHUNK).enumerate() {
            let file =
                json!({"path":format!("{prefix}.{i:03}"),"data_base64":STANDARD.encode(data)});
            let _: Value = m
                .exchange(
                    Method::PUT,
                    &format!("/v1/sandboxes/{sid}/files"),
                    Some(file.to_string().into_bytes()),
                )
                .await?;
        }
        digest(&bytes)
    } else {
        String::new()
    };
    Ok(hash)
}
pub(super) async fn prepare_vm(
    m: &Member,
    sid: Uuid,
    archive: Option<Vec<u8>>,
    lease: Uuid,
) -> Result<(), Fault> {
    let prefix = format!("gh-{}", lease.simple());
    let hash = push_archive(m, sid, archive, &prefix).await?;
    execute_spec(
        m,
        sid,
        CommandSpec::new([
            "goldenhoop-workspace",
            "prepare",
            &prefix,
            if hash.is_empty() { "empty" } else { &hash },
        ]),
    )
    .await
}
async fn prepare_linux(m: &Member, sid: Uuid, prefix: &str, hash: &str) -> Result<u64, Fault> {
    execute(
        m,
        sid,
        r#"umask 077
test ! -f ".$1.ready" || exit 0
test ! -e project && test ! -e .dev-cache
if test -n "$2"; then
  cat "$1".??? > "$1.tar.gz"
  printf '%s  %s\n' "$2" "$1.tar.gz" | sha256sum -c -
  tar --no-same-owner -xzf "$1.tar.gz"
  rm -f "$1".??? "$1.tar.gz"
fi
mkdir -p project .dev-cache/home
test ! -L project && test ! -L .dev-cache && test ! -L .dev-cache/home
if test -f /etc/goldenhoop/interactive-users; then
  chmod 2770 project .dev-cache .dev-cache/home
  find project .dev-cache -type d -exec chmod g+rwx,g+s {} +
  find project .dev-cache -type f -exec chmod g+rw {} +
fi
df -Pk /workspace | awk 'NR==2 {print $2}' > "$1.capacity"
: > ".$1.ready"
"#,
        &[prefix, hash],
    )
    .await?;
    let bytes = read(m, sid, &format!("{prefix}.capacity")).await?;
    let kb = std::str::from_utf8(&bytes)
        .map_err(|_| unavailable())?
        .trim()
        .parse::<u64>()
        .map_err(|_| unavailable())?;
    Ok(kb / 1024)
}
async fn transfer(
    m: &Member,
    sid: Uuid,
    request: PreviewRequest,
) -> Result<PreviewResponse, Fault> {
    m.exchange(
        Method::POST,
        &format!("/v1/sandboxes/{sid}/preview"),
        Some(serde_json::to_vec(&request).map_err(|_| invalid())?),
    )
    .await
    .map_err(Fault::from)
}
async fn stream_archive(m: &Member, sid: Uuid, port: u16, token: &str) -> Result<Vec<u8>, Fault> {
    let until = Instant::now() + Duration::from_secs(29);
    let stream = loop {
        if let Ok(PreviewResponse::Opened { stream }) =
            transfer(m, sid, PreviewRequest::Open { port }).await
        {
            break stream;
        }
        if Instant::now() >= until {
            return Err(unavailable());
        }
        sleep(Duration::from_millis(350)).await;
    };
    let received = async {
        let mut archive = Vec::new();
        let mut sequence = 0;
        loop {
            sequence += 1;
            let data_base64 = if sequence == 1 {
                STANDARD.encode(format!("{token}\n"))
            } else {
                String::new()
            };
            let PreviewResponse::Data {
                sequence: seen,
                data_base64,
                eof,
            } = transfer(
                m,
                sid,
                PreviewRequest::Exchange {
                    stream,
                    sequence,
                    data_base64,
                },
            )
            .await?
            else {
                return Err(unavailable());
            };
            if seen != sequence {
                return Err(unavailable());
            }
            let chunk = STANDARD.decode(data_base64).map_err(|_| unavailable())?;
            if chunk.len() > 65536 || archive.len() + chunk.len() > MAX_ARCHIVE + 37 {
                return Err(too_large());
            }
            archive.extend_from_slice(&chunk);
            if eof {
                break;
            }
        }
        verify_stream(archive)
    };
    let result = timeout(Duration::from_secs(240), received).await;
    let _ = transfer(m, sid, PreviewRequest::Close { stream }).await;
    result.map_err(|_| unavailable())?
}
fn verify_stream(mut archive: Vec<u8>) -> Result<Vec<u8>, Fault> {
    if archive.len() <= 37 {
        return Err(unavailable());
    }
    let length = archive.len() - 37;
    let (bytes, footer) = archive.split_at(length);
    if !footer.starts_with(b"GHWS1") || Sha256::digest(bytes)[..] != footer[5..] {
        return Err(Fault::conflict("Saved file checksum mismatch"));
    }
    archive.truncate(length);
    Ok(archive)
}
pub(super) async fn save(m: &Member, sid: Uuid) -> Result<Vec<u8>, Fault> {
    let b = m.get(&format!("/v1/sandboxes/{sid}")).await?;
    if b["id"] != sid.to_string() {
        return Err(unavailable());
    }
    if b["profile"] == goldenhoop_protocol::qemu::MANAGED {
        let prefix = format!("gh-{}", Uuid::new_v4().simple());
        execute_spec(
            m,
            sid,
            CommandSpec::new(["goldenhoop-workspace", "save", &prefix]),
        )
        .await?;
        let result = async {
            let size = read(m, sid, &format!("{prefix}.size")).await?;
            let len = std::str::from_utf8(&size)
                .ok()
                .and_then(|n| n.parse::<usize>().ok())
                .filter(|n| *n > 37 && *n <= MAX_ARCHIVE + 37)
                .ok_or_else(unavailable)?;
            let mut data = Vec::with_capacity(len);
            for i in 0..len.div_ceil(CHUNK) {
                let part = read(m, sid, &format!("{prefix}.{i:03}")).await?;
                if part.len() != CHUNK.min(len - data.len()) {
                    return Err(unavailable());
                }
                data.extend(part)
            }
            verify_stream(data)
        }
        .await;
        execute_spec(
            m,
            sid,
            CommandSpec::new(["goldenhoop-workspace", "clean", &prefix]),
        )
        .await?;
        return result;
    }
    let nonce = Uuid::new_v4();
    let port = 32000 + (nonce.as_u128() % 28000) as u16;
    let token = nonce.simple().to_string();
    let number = port.to_string();
    let params = [include_str!("workloads/checkpoint.py"), &number, &token];
    let sender = execute(
        m,
        sid,
        r#"exec /usr/bin/python3 -I -S -B -c "$1" "$2" "$3""#,
        &params,
    );
    let (completed, data) = tokio::join!(sender, stream_archive(m, sid, port, &token));
    if matches!(&data, Err(Fault(StatusCode::PAYLOAD_TOO_LARGE, _))) {
        return data;
    }
    completed?;
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive_needs_a_matching_complete_receipt() {
        let mut wire = b"sampleGHWS1".to_vec();
        wire.extend_from_slice(&Sha256::digest(b"sample"));
        assert_eq!(verify_stream(wire.clone()).unwrap(), b"sample");
        wire[0] = 0;
        assert!(verify_stream(wire).is_err());
        assert!(verify_stream(vec![0; 37]).is_err());
    }
}
