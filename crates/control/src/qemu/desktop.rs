//! Narrow control-to-node protocol for offline guest uploads and QEMU snapshots.
//! No guest paths, executable names, host paths or monitor commands come from clients.
use super::*;
use goldenhoop_runtime::RuntimeHandle;
#[cfg(unix)]
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Clone)]
pub(super) struct Node {
    name: String,
    pub(super) budget: u64,
    upload: u64,
}
impl Node {
    pub(super) fn configured() -> Result<Option<Self>> {
        let Some(value) = std::env::var_os("GOLDENHOOP_DESKTOP_TOOLS") else {
            return Ok(None);
        };
        let wrong = || invalid("Invalid desktop node configuration");
        let mut parts = value.to_str().ok_or_else(wrong)?.split(':');
        let name = parts.next().ok_or_else(wrong)?.to_owned();
        let budget = parts
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .ok_or_else(wrong)?;
        let upload = parts
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .ok_or_else(wrong)?;
        if name.len() > 253 || !name.split('.').all(label) || parts.next().is_some() {
            return Err(wrong());
        }
        Ok(Some(Self {
            name,
            budget: budget.into(),
            upload: u64::from(upload) << 20,
        }))
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Save,
    Restore,
    Delete,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub id: Uuid,
    pub previous: Option<Uuid>,
    pub operation: Operation,
    pub target: Option<Uuid>,
    pub name: Option<String>,
}
impl Action {
    /// Save uses the operation UUID as the new point ID. Restore and delete
    /// must reference a separate existing point and cannot name a device.
    pub fn valid(&self) -> bool {
        if self.id.is_nil()
            || self.previous == Some(self.id)
            || self.previous == Some(Uuid::nil())
            || self.target == Some(self.id)
        {
            return false;
        }
        match self.operation {
            Operation::Save => {
                self.target.is_none() && self.name.as_deref().is_some_and(valid_label)
            }
            _ => self.target.is_some_and(|id| !id.is_nil()) && self.name.is_none(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Upload {
    pub name: String,
    pub bytes: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", deny_unknown_fields)]
pub enum Request {
    Inspect,
    ListFiles,
    Upload(Upload),
    Export { name: String },
    Snapshot(Action),
}
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub installation: Uuid,
    pub sandbox: Uuid,
    pub pod: Uuid,
    pub vmi: Uuid,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub target: Target,
    pub request: Request,
}
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Point {
    pub id: Uuid,
    pub name: String,
    pub bytes: u64,
    pub created_at: i64,
}
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Pending,
    Ready,
    Failed,
}
#[derive(Debug, Serialize, Deserialize, Clone, Copy)]
pub struct Job {
    pub id: Uuid,
    pub operation: Operation,
    pub target: Uuid,
    pub phase: Phase,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct View {
    pub upload: bool,
    pub native: bool,
    pub points: Vec<Point>,
    pub job: Option<Job>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Reply {
    Status(View),
    Files {
        names: Vec<String>,
    },
    Started {
        job: Job,
    },
    Receiving,
    Sending {
        bytes: u64,
    },
    Verified {
        sha256: String,
    },
    Uploaded {
        name: String,
        bytes: u64,
        sha256: String,
    },
    Failure {
        reason: String,
    },
}

/// Bound the encoded snapshot name to the QCOW2 tag field.
pub fn valid_label(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 144
        && name.chars().count() <= 60
        && name.trim() == name
        && !name.chars().any(|c| {
            c.is_control()
                || matches!(c, '/' | '\\' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}
/// Transfers preserve the exact Windows leaf. Never admit a device, a
/// desktop configuration file or a path that would be silently normalized.
pub fn valid_file(name: &str) -> bool {
    export_name(name)
}
fn valid_windows_leaf(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 440
        && name.encode_utf16().count() <= 176
        && name.trim() == name
        && !name.ends_with('.')
        && !name.chars().any(|c| {
            c.is_control()
                || matches!(c, '/' | '\\' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}
/// Reject Windows device aliases even
/// when the caller adds an extension or a superscript digit.
pub fn export_name(name: &str) -> bool {
    if !valid_windows_leaf(name)
        || name.eq_ignore_ascii_case("desktop.ini")
        || name
            .chars()
            .any(|c| matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) {
        return false;
    }
    !["COM", "LPT"].iter().any(|p| {
        stem.strip_prefix(p).is_some_and(|s| {
            s.chars().count() == 1
                && s.chars()
                    .all(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
        })
    })
}
fn node_error() -> ApiError {
    unavailable("Desktop node did not confirm the operation")
}
impl Registry {
    /// Collect a single PNG from KubeVirt after explicit owner opt-in. Check
    /// the launcher and VMI again after reading, before publishing any bytes.
    pub async fn workflow_frame(&self, target: Target, h: &RuntimeHandle) -> Result<Vec<u8>> {
        if target.sandbox != h.sandbox_id || self.desktop_target(h).await? != target {
            return Err(missing());
        }
        let ns = &self.cluster.config.namespace;
        let route = format!(
            "/apis/subresources.kubevirt.io/v1/namespaces/{ns}/virtualmachineinstances/gh-run-{}/vnc/screenshot",
            target.sandbox
        );
        let mut response = self
            .cluster
            .request(reqwest::Method::GET, &route)?
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|_| node_error())?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(unavailable("Desktop screenshot unavailable"));
        }
        let mut data = Vec::new();
        while let Some(part) = response.chunk().await.map_err(|_| node_error())? {
            if data.len().saturating_add(part.len()) > 16 * 1024 * 1024 {
                return Err(unavailable("Desktop frame too large"));
            }
            data.extend_from_slice(&part);
        }
        if !data.starts_with(b"\x89PNG\r\n\x1a\n")
            || !data.ends_with(b"IEND\xaeB\x60\x82")
            || self.desktop_target(h).await? != target
        {
            return Err(unavailable("Desktop frame identity changed"));
        }
        Ok(data)
    }
    /// Per-file maximum in bytes. Zero disables all guest transfers.
    pub fn upload_limit(&self) -> u64 {
        self.cluster.config.desktop.as_ref().map_or(0, |n| n.upload)
    }
    /// True when a private desktop node was configured for this registry.
    pub fn desktop_enabled(&self) -> bool {
        self.cluster.config.desktop.is_some()
    }
    /// Check configuration only. The live launcher still validates the disk.
    pub fn native_enabled(&self) -> bool {
        self.cluster
            .config
            .desktop
            .as_ref()
            .is_some_and(|n| n.budget > 0)
    }

    /// Resolve the selected run to one owned launcher on the configured KVM
    /// node. The target is obtained afresh on every request.
    pub async fn desktop_target(&self, h: &RuntimeHandle) -> Result<Target> {
        let node = self
            .cluster
            .config
            .desktop
            .as_ref()
            .ok_or_else(node_error)?;
        self.live_launcher(h, &node.name).await
    }

    /// Read a single named public-desktop file. The internal consumer must
    /// drain the body through EOF to observe the verified guest digest.
    #[cfg(unix)]
    pub async fn export_file(&self, target: Target, name: String) -> Result<axum::body::Body> {
        use sha2::{Digest, Sha256};
        if !export_name(&name) || self.upload_limit() == 0 {
            return Err(invalid("Invalid public desktop file name"));
        }
        let mut socket = self
            .connect(&Message {
                target,
                request: Request::Export { name },
            })
            .await?;
        let Reply::Sending { bytes } = response(&mut socket).await? else {
            return Err(unavailable("Public desktop file unavailable"));
        };
        if bytes > self.upload_limit() {
            return Err(invalid("Public desktop file too large"));
        }
        let stream = async_stream::stream! {
            let mut left=bytes;
            let mut hash=Sha256::new();
            while left>0{
                let mut part=vec![0;left.min(65536) as usize];
                if let Err(e)=socket.read_exact(&mut part).await{yield Err(e);return}
                left-=part.len() as u64;
                hash.update(&part);
                yield Ok(axum::body::Bytes::from(part))
            }
            if !matches!(response(&mut socket).await,Ok(Reply::Verified{sha256}) if sha256==format!("{:x}",hash.finalize())){
                yield Err(std::io::Error::other("Guest export verification failed"))
            }
        };
        Ok(axum::body::Body::from_stream(stream))
    }
    #[cfg(not(unix))]
    pub async fn export_file(&self, _: Target, _: String) -> Result<axum::body::Body> {
        Err(node_error())
    }

    #[cfg(unix)]
    async fn connect(&self, message: &Message) -> Result<tokio::net::UnixStream> {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let path = self.root().join("desktop-node.sock");
        let meta = path.symlink_metadata().map_err(|_| node_error())?;
        if !meta.file_type().is_socket()
            || meta.mode() & 0o077 != 0
            || meta.uid() != self.root().metadata().map_err(|_| node_error())?.uid()
        {
            return Err(node_error());
        }
        let mut s = tokio::net::UnixStream::connect(path)
            .await
            .map_err(|_| node_error())?;
        let head = serde_json::to_vec(message).map_err(|_| node_error())?;
        if head.len() > 4096 {
            return Err(invalid("Desktop request too large"));
        }
        s.write_u32(head.len() as u32)
            .await
            .map_err(|_| node_error())?;
        s.write_all(&head).await.map_err(|_| node_error())?;
        Ok(s)
    }

    /// Issue a typed request without passing browser or Kubernetes credentials.
    #[cfg(unix)]
    pub async fn invoke(&self, target: Target, request: Request) -> Result<Reply> {
        let mut s = self.connect(&Message { target, request }).await?;
        response(&mut s).await
    }
    #[cfg(not(unix))]
    pub async fn invoke(&self, _: Target, _: Request) -> Result<Reply> {
        Err(node_error())
    }

    /// Stream just one declared file. Interrupted writes cannot produce a
    /// successful receipt. The digest covers bytes read back inside the VM.
    #[cfg(unix)]
    pub async fn transfer(
        &self,
        target: Target,
        file: Upload,
        body: axum::body::Body,
    ) -> Result<Reply> {
        use futures_util::TryStreamExt;
        use sha2::{Digest, Sha256};
        if !valid_file(&file.name) || self.upload_limit() == 0 || file.bytes > self.upload_limit() {
            return Err(invalid("Check the file name and upload size"));
        }
        let len = file.bytes;
        let expected = file.name.clone();
        let mut s = self
            .connect(&Message {
                target,
                request: Request::Upload(file),
            })
            .await?;
        match response(&mut s).await? {
            Reply::Receiving => (),
            res @ Reply::Failure { .. } => return Ok(res),
            _ => return Err(node_error()),
        }
        let mut stream = body.into_data_stream();
        let mut total = 0;
        let mut hash = Sha256::new();
        while let Some(part) = stream.try_next().await.map_err(|_| node_error())? {
            total += part.len() as u64;
            if total > len {
                return Err(invalid("Wrong file length"));
            }
            hash.update(&part);
            s.write_all(&part).await.map_err(|_| node_error())?;
        }
        if total != len {
            return Err(invalid("Incomplete file"));
        }
        s.shutdown().await.map_err(|_| node_error())?;
        let result = response(&mut s).await?;
        if let Reply::Uploaded {
            name,
            bytes,
            sha256,
        } = &result
            && *name == expected
            && *bytes == len
            && *sha256 == format!("{:x}", hash.finalize())
        {
            return Ok(result);
        }
        if matches!(result, Reply::Failure { .. }) {
            return Ok(result);
        }
        Err(node_error())
    }
    #[cfg(not(unix))]
    pub async fn transfer(&self, _: Target, _: Upload, _: axum::body::Body) -> Result<Reply> {
        Err(node_error())
    }
}

#[cfg(unix)]
async fn response(s: &mut tokio::net::UnixStream) -> Result<Reply> {
    let size = s.read_u32().await.map_err(|_| node_error())? as usize;
    if size == 0 || size > 1 << 20 {
        return Err(node_error());
    }
    let mut data = vec![0; size];
    s.read_exact(&mut data).await.map_err(|_| node_error())?;
    serde_json::from_slice(&data).map_err(|_| node_error())
}
#[cfg(test)]
mod tests {
    use super::super::tests::isolated;
    use super::*;
    use goldenhoop_protocol::capacity::Metric;
    use goldenhoop_store::capacity::Budget;

    fn fixture() -> (tempfile::TempDir, Registry, Target) {
        let (dir, mut r) = isolated();
        let cfg = Arc::make_mut(&mut r.cluster.config);
        cfg.desktop = Some(Node {
            name: "node".into(),
            budget: 4096,
            upload: 1 << 20,
        });
        let t = Target {
            installation: cfg.installation,
            sandbox: Uuid::new_v4(),
            vmi: Uuid::new_v4(),
            pod: Uuid::new_v4(),
        };
        let path = r.root().join(format!("run-{}.json", t.sandbox));
        registry::atomic(
            &path,
            &json!({"id":t.sandbox,"vmi":t.vmi,"intent":Uuid::new_v4(),
           "image":"image","profile":CONSOLE,"provisioned":true}),
        )
        .unwrap();
        (dir, r, t)
    }

    #[test]
    fn native_storage_follows_the_run_and_respects_shared_caps() {
        let (_dir, r, t) = fixture();
        let [actor, image, id, other] = std::array::from_fn(|_| Uuid::new_v4());
        let reserve = |target: &Target, id| r.reserve_native(target, actor, image, 2048, id);
        assert!(reserve(&Target { vmi: actor, ..t }, id).is_err());
        reserve(&t, id).unwrap();
        reserve(&t, id).unwrap();
        let usage = r.disk_usage().unwrap();
        assert_eq!(usage["global"]["snapshots"], 1);
        assert_eq!(usage["users"][actor.to_string()]["disk_mib"], 2048);
        assert_eq!(usage["templates"][environment(image)]["snapshots"], 1);
        for scope in ["global", "user", "template"] {
            let mut b = Budget::default();
            let p = &mut b.document.policy;
            let caps = match scope {
                "global" => &mut p.global,
                "user" => p.users.entry(actor).or_default(),
                _ => p.templates.entry(environment(image)).or_default(),
            };
            caps.insert(Metric::Snapshots, 1);
            r.set_copy_budget(b).unwrap();
            assert_eq!(
                reserve(&t, other).unwrap_err().code,
                ErrorCode::QuotaExceeded
            );
        }
        r.set_copy_budget(Budget::default()).unwrap();
        reserve(&t, other).unwrap();
        assert!(reserve(&t, Uuid::new_v4()).is_err());
        let mut v = View {
            upload: false,
            native: true,
            points: vec![],
            job: Some(Job {
                id: other,
                operation: Operation::Save,
                target: other,
                phase: Phase::Pending,
            }),
        };
        r.reconcile_native(&t, &v).unwrap();
        assert_eq!(r.disk_usage().unwrap()["global"]["snapshots"], 2);
        v.job = None;
        v.points.push(Point {
            id,
            name: "test".into(),
            bytes: 100,
            created_at: 1,
        });
        r.reconcile_native(&t, &v).unwrap();
        assert_eq!(r.disk_usage().unwrap()["global"]["snapshots"], 1);
        v.points[0].id = Uuid::new_v4();
        assert!(r.reconcile_native(&t, &v).is_err());
        r.clear_native(t.sandbox).unwrap();
        assert_eq!(r.disk_usage().unwrap()["global"]["snapshots"], 0);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn uploads_require_a_private_socket_and_a_matching_guest_digest() {
        use std::os::unix::fs::PermissionsExt;
        use tokio::net::UnixListener;
        let (_dir, r, t) = fixture();
        let path = r.root().join("desktop-node.sock");
        let socket = UnixListener::bind(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o660)).unwrap();
        assert!(r.invoke(t, Request::Inspect).await.is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let node = tokio::spawn(async move {
            for digest in [
                "bad",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ] {
                let (mut s, _) = socket.accept().await.unwrap();
                let mut buf = vec![0; s.read_u32().await.unwrap() as usize];
                s.read_exact(&mut buf).await.unwrap();
                let m: Message = serde_json::from_slice(&buf).unwrap();
                assert_eq!(m.target, t);
                assert!(matches!(
                    m.request,
                    Request::Upload(Upload { bytes: 3, .. })
                ));
                let send = |v| serde_json::to_vec(&v).unwrap();
                let ok = send(Reply::Receiving);
                s.write_u32(ok.len() as u32).await.unwrap();
                s.write_all(&ok).await.unwrap();
                let mut data = Vec::new();
                s.read_to_end(&mut data).await.unwrap();
                assert_eq!(data, b"abc");
                let end = send(Reply::Uploaded {
                    name: "a".into(),
                    bytes: 3,
                    sha256: digest.into(),
                });
                s.write_u32(end.len() as u32).await.unwrap();
                s.write_all(&end).await.unwrap();
            }
        });
        let send = || {
            r.transfer(
                t,
                Upload {
                    name: "a".into(),
                    bytes: 3,
                },
                axum::body::Body::from("abc"),
            )
        };
        assert!(send().await.is_err());
        assert!(matches!(
            send().await.unwrap(),
            Reply::Uploaded { bytes: 3, .. }
        ));
        node.await.unwrap();
    }

    #[test]
    fn a_request_cannot_smuggle_a_monitor_command_or_arbitrary_disk() {
        let id = Uuid::new_v4();
        let mut a = Action {
            id,
            previous: None,
            operation: Operation::Save,
            target: None,
            name: Some("test".into()),
        };
        assert!(a.valid());
        for field in ["execute", "tag", "devices", "vmstate", "command", "path"] {
            let mut v = serde_json::to_value(&a).unwrap();
            v[field] = json!("other");
            assert!(serde_json::from_value::<Action>(v).is_err());
        }
        a.operation = Operation::Restore;
        assert!(!a.valid());
        a.name = None;
        a.target = Some(id);
        assert!(!a.valid());
        a.target = Some(Uuid::new_v4());
        assert!(a.valid());
        a.previous = Some(id);
        assert!(!a.valid());
    }
    #[test]
    fn filenames_are_non_aliasing_leaf_names() {
        for name in [
            "CON.txt",
            "lpt2 ",
            "NUL .txt",
            "Com²",
            "prn",
            r"..\bad",
            "x:ads",
            "CONOUT$.log",
        ] {
            assert!(!export_name(name));
            assert!(!valid_file(name));
        }
        assert!(export_name("报告 1.log"));
        for good in [
            "报告 2026.csv",
            "a.tar.gz",
            "demo-1.txt",
            "hello🌟.pdf",
            "50% (最终).txt",
            ".gitignore",
        ] {
            assert!(valid_file(good));
        }
        for bad in [
            "",
            "..",
            "x.",
            "../run",
            r"C:\temp\a",
            "x:stream",
            "/file",
            "a\n.txt",
            "x\u{202e}pdf",
            " name",
            "trailing ",
            "DeSkToP.Ini",
        ] {
            assert!(!valid_file(bad));
        }
        assert!(!valid_file(&"x".repeat(177)));
    }
}
