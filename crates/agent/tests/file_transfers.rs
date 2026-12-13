//! Private file stream ordering, integrity, and abandonment on a real workspace.
use base64::{Engine, engine::general_purpose::STANDARD};
use goldenhoop_agent::filesystem::Workspace;
use goldenhoop_protocol::{AgentResponse, FILE_CHUNK_BYTES, FileTransfer, WORKSPACE_FILE_LIMIT};
use sha2::{Digest, Sha256};
use uuid::Uuid;

fn begin(workspace: &Workspace) -> Uuid {
    let id = Uuid::new_v4();
    workspace
        .transfer(
            id,
            FileTransfer::Upload {
                path: "data.bin".into(),
            },
        )
        .unwrap();
    id
}

fn write(offset: u64, bytes: &[u8]) -> FileTransfer {
    FileTransfer::Write {
        offset,
        data_base64: STANDARD.encode(bytes),
    }
}

#[test]
fn upload_replaces_only_after_commit_and_download_is_pinned() {
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(root.path(), None).unwrap();
    workspace.write("data.bin", "b2xk").unwrap();
    let id = begin(&workspace);
    let first = vec![0xa5; FILE_CHUNK_BYTES];
    workspace.transfer(id, write(0, &first)).unwrap();
    workspace
        .transfer(id, write(FILE_CHUNK_BYTES as u64, &[1, 255]))
        .unwrap();
    assert_eq!(workspace.read("data.bin", 3).unwrap(), "b2xk");
    let digest = format!(
        "{:x}",
        Sha256::new()
            .chain_update(&first)
            .chain_update([1, 255])
            .finalize()
    );
    let length = FILE_CHUNK_BYTES as u64 + 2;
    workspace
        .transfer(
            id,
            FileTransfer::Commit {
                size: length,
                sha256: digest.clone(),
            },
        )
        .unwrap();
    assert_eq!(workspace.list(".").unwrap().len(), 1);
    let download = Uuid::new_v4();
    let info = workspace
        .transfer(
            download,
            FileTransfer::Download {
                path: "data.bin".into(),
                max_bytes: WORKSPACE_FILE_LIMIT,
                resume_at: None,
            },
        )
        .unwrap();
    assert!(
        matches!(info, AgentResponse::TransferInfo { size, sha256, suffix_sha256: None } if size == length && sha256 == digest)
    );
    let resumed = Uuid::new_v4();
    let offset = length - 3;
    let info = workspace
        .transfer(
            resumed,
            FileTransfer::Download {
                path: "data.bin".into(),
                max_bytes: WORKSPACE_FILE_LIMIT,
                resume_at: Some(offset),
            },
        )
        .unwrap();
    let suffix = [0xa5, 1, 255];
    assert!(
        matches!(info, AgentResponse::TransferInfo { size, sha256, suffix_sha256: Some(sum) }
        if size == length && sha256 == digest && sum == format!("{:x}", Sha256::digest(suffix)))
    );
    let reply = workspace
        .transfer(resumed, FileTransfer::Read { offset })
        .unwrap();
    assert!(
        matches!(reply, AgentResponse::File { data_base64 } if data_base64 == STANDARD.encode(suffix))
    );
    #[cfg(unix)]
    workspace.write("data.bin", "bmV3").unwrap();
    for (offset, expected) in [(0, first), (FILE_CHUNK_BYTES as u64, vec![1, 255])] {
        let reply = workspace
            .transfer(download, FileTransfer::Read { offset })
            .unwrap();
        assert!(
            matches!(reply, AgentResponse::File { data_base64 } if data_base64 == STANDARD.encode(expected))
        );
    }
    assert!(
        workspace
            .transfer(download, FileTransfer::Read { offset: length })
            .is_err()
    );
}

#[test]
fn abort_and_failed_frames_leave_no_partial_file() {
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(root.path(), None).unwrap();
    workspace.write("data.bin", "b2xk").unwrap();
    for final_frame in [
        FileTransfer::Abort,
        write(0, b"duplicate"),
        write(4, &vec![0; FILE_CHUNK_BYTES + 1]),
        FileTransfer::Commit {
            size: 4,
            sha256: "0".repeat(64),
        },
        FileTransfer::Commit {
            size: 3,
            sha256: format!("{:x}", Sha256::digest(b"data")),
        },
    ] {
        let id = begin(&workspace);
        workspace.transfer(id, write(0, b"data")).unwrap();
        let abort = matches!(final_frame, FileTransfer::Abort);
        assert_eq!(workspace.transfer(id, final_frame).is_ok(), abort);
        assert_eq!(workspace.list(".").unwrap().len(), 1);
        assert_eq!(workspace.read("data.bin", 3).unwrap(), "b2xk");
    }
    for path in ["../escape", "/absolute", ".", "/workspace/../../bad"] {
        assert!(
            workspace
                .transfer(Uuid::new_v4(), FileTransfer::Upload { path: path.into() })
                .is_err()
        );
    }
    let active: Vec<_> = (0..4).map(|_| begin(&workspace)).collect();
    assert!(
        workspace
            .transfer(
                Uuid::new_v4(),
                FileTransfer::Upload {
                    path: "overflow".into()
                }
            )
            .is_err()
    );
    for id in active {
        workspace.transfer(id, FileTransfer::Abort).unwrap();
    }
    assert_eq!(workspace.list(".").unwrap().len(), 1);
}

#[test]
fn a_resumed_upload_is_bound_to_one_identity_and_one_verified_prefix() {
    use goldenhoop_protocol::UploadStep;
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(root.path(), None).unwrap();
    workspace.write("target", "b2xk").unwrap();
    let id = Uuid::new_v4();
    let open = || UploadStep::Open {
        path: "target".into(),
        size: 6,
        sha256: format!("{:x}", Sha256::digest(b"abcdef")),
    };
    let part = |offset, prefix: &[u8], body: &[u8]| UploadStep::Append {
        offset,
        prefix_sha256: format!("{:x}", Sha256::digest(prefix)),
        data_base64: STANDARD.encode(body),
    };
    let send = |id, owner: &str, step| {
        workspace.transfer(
            id,
            FileTransfer::Resumable {
                binding: owner.repeat(64),
                step,
            },
        )
    };
    send(id, "a", open()).unwrap();
    send(id, "a", part(0, b"", b"abc")).unwrap();
    assert_eq!(workspace.read("target", 16).unwrap(), "b2xk");
    assert!(send(id, "b", open()).is_err());
    assert!(send(id, "b", UploadStep::Cancel).is_err());
    assert!(send(id, "a", part(0, b"", b"abc")).is_err());
    assert!(send(id, "a", part(3, b"bad", b"def")).is_err());
    assert!(send(id, "a", part(3, b"abc", b"xyz")).is_err());
    assert!(send(id, "a", part(u64::MAX, b"abc", b"x")).is_err());
    let AgentResponse::UploadProgress(progress) = send(id, "a", open()).unwrap() else {
        panic!()
    };
    assert_eq!(progress.offset, 3);
    assert!(!progress.complete);
    let reply = send(id, "a", part(3, b"abc", b"def")).unwrap();
    assert!(
        matches!(reply, AgentResponse::UploadProgress(value) if value.complete && value.offset == 6)
    );
    assert!(
        matches!(send(id, "a", open()).unwrap(), AgentResponse::UploadProgress(value) if value.complete)
    );
    send(id, "a", UploadStep::Cancel).unwrap();
    assert_eq!(
        workspace.read("target", 16).unwrap(),
        STANDARD.encode(b"abcdef")
    );
    let other = Uuid::new_v4();
    send(other, "a", open()).unwrap();
    workspace.write("target", "b2xk").unwrap();
    assert!(send(other, "a", part(0, b"", b"abcdef")).is_err());
    assert_eq!(workspace.read("target", 16).unwrap(), "b2xk");
    assert_eq!(workspace.list(".").unwrap().len(), 1);
}
