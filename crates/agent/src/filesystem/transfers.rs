//! Bounded private RPCs over a pinned workspace descriptor. Only the final
//! verified upload becomes visible at the requested name.
use super::*;
mod resumable;
use goldenhoop_protocol::{AgentResponse, FILE_CHUNK_BYTES, FileTransfer};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    ffi::OsString,
    io::Seek,
    sync::Mutex,
    time::{Duration, Instant},
};

const IDLE: Duration = Duration::from_secs(60);
const MAX_ACTIVE: usize = 4;

pub(super) struct PendingWrite {
    pub(super) file: cap_std::fs::File,
    parent: Dir,
    temporary: String,
    target: OsString,
    published: bool,
}

impl PendingWrite {
    pub(super) fn create(parent: Dir, target: OsString) -> Result<Self, ApiError> {
        let temporary = format!(".goldenhoop-{}", Uuid::new_v4());
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = parent.open_with(&temporary, &options).map_err(io_error)?;
        Ok(Self {
            file,
            parent,
            temporary,
            target,
            published: false,
        })
    }

    #[cfg(unix)]
    fn still_owned(&self) -> bool {
        use cap_std::fs::MetadataExt;
        let Ok(open) = self.file.metadata() else {
            return false;
        };
        let Ok(named) = self.parent.symlink_metadata(&self.temporary) else {
            return false;
        };
        named.is_file() && open.dev() == named.dev() && open.ino() == named.ino()
    }

    #[cfg(not(unix))]
    fn still_owned(&self) -> bool {
        // The supervisor runs on Linux. Non-Unix builds exercise the workspace
        // helpers in temporary test directories only.
        true
    }

    pub(super) fn commit(mut self, workspace: &Workspace) -> Result<(), ApiError> {
        if !self.still_owned() {
            return Err(conflict());
        }
        #[cfg(unix)]
        {
            use cap_std::fs::MetadataExt;
            if self.file.metadata().map_err(io_error)?.nlink() != 1 {
                return Err(conflict());
            }
        }
        workspace.set_owner(&self.file)?;
        self.file.sync_all().map_err(io_error)?;
        self.parent
            .rename(&self.temporary, &self.parent, &self.target)
            .map_err(io_error)?;
        self.published = true;
        Ok(())
    }
}

impl Drop for PendingWrite {
    fn drop(&mut self) {
        if !self.published && self.still_owned() {
            let _ = self.parent.remove_file(&self.temporary);
        }
    }
}

#[derive(Default)]
pub(super) struct Transfers(Mutex<Active>);

#[derive(Default)]
struct Active {
    streams: HashMap<Uuid, Transfer>,
    uploads: resumable::Uploads,
}

struct Transfer {
    touched: Instant,
    offset: u64,
    stream: Stream,
}

enum Stream {
    Upload { write: PendingWrite, hash: Sha256 },
    Download { file: std::fs::File, size: u64 },
}

fn conflict() -> ApiError {
    ApiError::new(
        ErrorCode::Conflict,
        "file transfer identity, offset or digest mismatch",
    )
}

fn oversized() -> ApiError {
    ApiError::new(
        ErrorCode::QuotaExceeded,
        "workspace transfer exceeds the file or chunk limit",
    )
}

impl Workspace {
    /// Abandon incomplete uploads after a disconnect, including loss of the API
    /// process. The staging descriptor owns cleanup of its temporary name.
    pub fn reap_transfers(&self) {
        let mut active = self.transfers.0.lock().unwrap_or_else(|e| e.into_inner());
        active
            .streams
            .retain(|_, transfer| transfer.touched.elapsed() < IDLE);
        active.uploads.reap();
    }

    /// Execute one ordered frame. Never retry an uncertain frame. Start over
    /// with a fresh ID after a failure, verifying the result of a lost commit.
    pub fn transfer(&self, id: Uuid, request: FileTransfer) -> Result<AgentResponse, ApiError> {
        if id.is_nil() {
            return Err(conflict());
        }
        let mut state = self.transfers.0.lock().unwrap_or_else(|e| e.into_inner());
        state.uploads.reap();
        let slots = state.streams.len() + state.uploads.len();
        if let FileTransfer::Resumable { binding, step } = request {
            return state.uploads.handle(self, id, binding, step, slots);
        }
        let active = &mut state.streams;
        if matches!(request, FileTransfer::Abort) {
            active.remove(&id);
            return Ok(AgentResponse::Ok);
        }
        if matches!(
            request,
            FileTransfer::Upload { .. } | FileTransfer::Download { .. }
        ) {
            if active.contains_key(&id) {
                return Err(conflict());
            }
            if slots >= MAX_ACTIVE {
                return Err(ApiError::new(
                    ErrorCode::QuotaExceeded,
                    "workspace transfer slots full",
                ));
            }
            let (stream, reply, offset) = match request {
                FileTransfer::Upload { path } => (
                    Stream::Upload {
                        write: self.begin_write(&path)?,
                        hash: Sha256::new(),
                    },
                    AgentResponse::Ok,
                    0,
                ),
                FileTransfer::Download {
                    path,
                    max_bytes,
                    resume_at,
                } => {
                    let mut file = self.open_read(&path, max_bytes)?;
                    let offset = resume_at.unwrap_or(0);
                    let (size, sha256, suffix_sha256) = hash_file(&mut file, max_bytes, offset)?;
                    let info = AgentResponse::TransferInfo {
                        size,
                        sha256,
                        suffix_sha256,
                    };
                    if offset >= size {
                        return Ok(info);
                    }
                    (Stream::Download { file, size }, info, offset)
                }
                _ => unreachable!(),
            };
            active.insert(
                id,
                Transfer {
                    touched: Instant::now(),
                    offset,
                    stream,
                },
            );
            return Ok(reply);
        }
        // Remove first so every error path releases its descriptor and partial file.
        let mut transfer = active.remove(&id).ok_or_else(conflict)?;
        if transfer.touched.elapsed() >= IDLE {
            return Err(conflict());
        }
        let response = match (&mut transfer.stream, request) {
            (
                Stream::Upload { write, hash },
                FileTransfer::Write {
                    offset,
                    data_base64,
                },
            ) if offset == transfer.offset => {
                if data_base64.len() > FILE_CHUNK_BYTES.div_ceil(3) * 4 {
                    return Err(oversized());
                }
                let bytes = STANDARD.decode(data_base64).map_err(|_| conflict())?;
                if bytes.is_empty()
                    || bytes.len() > FILE_CHUNK_BYTES
                    || offset + bytes.len() as u64 > MAX_FILE_BYTES
                {
                    return Err(oversized());
                }
                write.file.write_all(&bytes).map_err(io_error)?;
                hash.update(&bytes);
                transfer.offset += bytes.len() as u64;
                AgentResponse::Ok
            }
            (Stream::Upload { hash, .. }, FileTransfer::Commit { size, sha256 }) => {
                if size != transfer.offset || format!("{:x}", hash.finalize_reset()) != sha256 {
                    return Err(conflict());
                }
                let Stream::Upload { write, .. } = transfer.stream else {
                    unreachable!()
                };
                write.commit(self)?;
                return Ok(AgentResponse::Ok);
            }
            (Stream::Download { file, size }, FileTransfer::Read { offset })
                if offset == transfer.offset =>
            {
                let mut bytes = vec![0; (*size - offset).min(FILE_CHUNK_BYTES as u64) as usize];
                file.read_exact(&mut bytes).map_err(io_error)?;
                transfer.offset += bytes.len() as u64;
                let chunk = AgentResponse::File {
                    data_base64: STANDARD.encode(bytes),
                };
                if transfer.offset == *size {
                    return Ok(chunk);
                }
                chunk
            }
            _ => return Err(conflict()),
        };
        transfer.touched = Instant::now();
        active.insert(id, transfer);
        Ok(response)
    }
}

fn hash_file(
    file: &mut std::fs::File,
    max: u64,
    offset: u64,
) -> Result<(u64, String, Option<String>), ApiError> {
    let mut hash = Sha256::new();
    let mut suffix = (offset > 0).then(Sha256::new);
    let mut total = 0_u64;
    let mut buffer = [0_u8; 65_536];
    loop {
        let count = file.read(&mut buffer).map_err(io_error)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        if total > max {
            return Err(oversized());
        }
        hash.update(&buffer[..count]);
        if let Some(suffix) = &mut suffix
            && total > offset
        {
            let start = count.saturating_sub((total - offset) as usize);
            suffix.update(&buffer[start..count]);
        }
    }
    file.seek(std::io::SeekFrom::Start(offset.min(total)))
        .map_err(io_error)?;
    Ok((
        total,
        format!("{:x}", hash.finalize()),
        suffix.map(|hash| format!("{:x}", hash.finalize())),
    ))
}
