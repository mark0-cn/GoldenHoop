//! A bounded set of uploads surviving HTTP disconnects, scoped to one agent.
use super::*;
use goldenhoop_protocol::{UploadProgress, UploadStep};

const RESERVED_BYTES: u64 = 2 * MAX_FILE_BYTES;
const MAX_RECEIPTS: usize = 64;

#[derive(Default)]
pub(super) struct Uploads {
    pending: HashMap<Uuid, Upload>,
    finished: HashMap<Uuid, Receipt>,
}

struct Upload {
    write: PendingWrite,
    original: Option<String>,
    hash: Sha256,
    expected: String,
    size: u64,
    receipt: Receipt,
}

struct Receipt {
    binding: String,
    path: String,
    progress: UploadProgress,
    touched: Instant,
}

fn digest(file: &mut std::fs::File) -> Result<String, ApiError> {
    hash_file(file, MAX_FILE_BYTES, 0).map(|(_, sha, _)| sha)
}

fn current(workspace: &Workspace, path: &str) -> Result<Option<String>, ApiError> {
    match workspace.open_read(path, MAX_FILE_BYTES) {
        Ok(mut file) => Ok(Some(digest(&mut file)?)),
        Err(error) if error.code == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

impl Uploads {
    pub(super) fn len(&self) -> usize {
        self.pending.len()
    }

    pub(super) fn reap(&mut self) {
        self.pending
            .retain(|_, upload| upload.receipt.touched.elapsed() < IDLE);
        self.finished
            .retain(|_, receipt| receipt.touched.elapsed() < IDLE);
    }

    pub(super) fn handle(
        &mut self,
        workspace: &Workspace,
        id: Uuid,
        binding: String,
        step: UploadStep,
        slots: usize,
    ) -> Result<AgentResponse, ApiError> {
        if binding.len() != 64 || !binding.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(conflict());
        }
        if self
            .pending
            .get(&id)
            .is_some_and(|upload| upload.receipt.binding != binding)
            || self
                .finished
                .get(&id)
                .is_some_and(|receipt| receipt.binding != binding)
        {
            return Err(conflict());
        }
        let progress = match step {
            UploadStep::Cancel => {
                self.pending.remove(&id);
                return Ok(AgentResponse::Ok);
            }
            UploadStep::Open { path, size, sha256 } => {
                if let Some(receipt) = self.finished.get(&id) {
                    if receipt.path != path
                        || receipt.progress.prefix_sha256 != sha256
                        || receipt.progress.offset != size
                        || current(workspace, &path)?.as_deref() != Some(&sha256)
                    {
                        return Err(conflict());
                    }
                    return Ok(AgentResponse::UploadProgress(receipt.progress.clone()));
                }
                if let Some(upload) = self.pending.get(&id) {
                    if upload.receipt.path != path
                        || upload.size != size
                        || upload.expected != sha256
                    {
                        return Err(conflict());
                    }
                    return Ok(AgentResponse::UploadProgress(
                        upload.receipt.progress.clone(),
                    ));
                }
                if size > MAX_FILE_BYTES
                    || slots >= MAX_ACTIVE
                    || self.pending.values().map(|u| u.size).sum::<u64>() + size > RESERVED_BYTES
                {
                    return Err(oversized());
                }
                if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(conflict());
                }
                let original = current(workspace, &path)?;
                let write = workspace.begin_write(&path)?;
                let progress = UploadProgress {
                    upload_id: id,
                    offset: 0,
                    prefix_sha256: format!("{:x}", Sha256::digest([])),
                    complete: false,
                };
                let receipt = Receipt {
                    binding,
                    path,
                    progress,
                    touched: Instant::now(),
                };
                let upload = Upload {
                    write,
                    original,
                    hash: Sha256::new(),
                    expected: sha256,
                    size,
                    receipt,
                };
                self.keep_or_publish(workspace, upload)?
            }
            UploadStep::Append {
                offset,
                prefix_sha256,
                data_base64,
            } => {
                let upload = self.pending.get(&id).ok_or_else(conflict)?;
                if offset != upload.receipt.progress.offset
                    || prefix_sha256 != upload.receipt.progress.prefix_sha256
                {
                    return Err(conflict());
                }
                if data_base64.len() > FILE_CHUNK_BYTES.div_ceil(3) * 4 {
                    return Err(oversized());
                }
                let bytes = STANDARD.decode(data_base64).map_err(|_| conflict())?;
                if bytes.is_empty()
                    || bytes.len() > FILE_CHUNK_BYTES
                    || offset + bytes.len() as u64 > upload.size
                {
                    return Err(oversized());
                }
                let mut next = upload.hash.clone();
                next.update(&bytes);
                let sha = format!("{:x}", next.clone().finalize());
                let end = offset + bytes.len() as u64;
                if end == upload.size && sha != upload.expected {
                    return Err(conflict());
                }
                // Remove before modifying the descriptor. A short write cannot
                // be retried against an ambiguous prefix.
                let mut upload = self.pending.remove(&id).ok_or_else(conflict)?;
                upload.write.file.write_all(&bytes).map_err(io_error)?;
                upload.hash = next;
                upload.receipt.progress.offset = end;
                upload.receipt.progress.prefix_sha256 = sha;
                upload.receipt.touched = Instant::now();
                self.keep_or_publish(workspace, upload)?
            }
        };
        Ok(AgentResponse::UploadProgress(progress))
    }

    fn keep_or_publish(
        &mut self,
        workspace: &Workspace,
        mut upload: Upload,
    ) -> Result<UploadProgress, ApiError> {
        let id = upload.receipt.progress.upload_id;
        if upload.receipt.progress.offset < upload.size {
            let progress = upload.receipt.progress.clone();
            self.pending.insert(id, upload);
            return Ok(progress);
        }
        let path = &upload.receipt.path;
        if upload.receipt.progress.prefix_sha256 != upload.expected
            || current(workspace, path)? != upload.original
        {
            return Err(conflict());
        }
        #[cfg(unix)]
        {
            use cap_std::fs::MetadataExt;
            let path = Workspace::relative(path, false)?;
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let current = workspace
                .dir
                .open_dir(parent)
                .map_err(io_error)?
                .dir_metadata()
                .map_err(io_error)?;
            let pinned = upload.write.parent.dir_metadata().map_err(io_error)?;
            if current.dev() != pinned.dev() || current.ino() != pinned.ino() {
                return Err(conflict());
            }
        }
        upload.write.commit(workspace)?;
        upload.receipt.progress.complete = true;
        let progress = upload.receipt.progress.clone();
        if self.finished.len() >= MAX_RECEIPTS
            && let Some(oldest) = self
                .finished
                .iter()
                .min_by_key(|(_, r)| r.touched)
                .map(|(&id, _)| id)
        {
            self.finished.remove(&oldest);
        }
        self.finished.insert(id, upload.receipt);
        Ok(progress)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_bytes_and_expiry_bound_abandoned_staging() {
        let root = tempfile::tempdir().unwrap();
        let workspace = Workspace::open(root.path(), None).unwrap();
        let mut uploads = Uploads::default();
        let reserve = |uploads: &mut Uploads| {
            let id = Uuid::new_v4();
            let open = UploadStep::Open {
                path: id.to_string(),
                size: MAX_FILE_BYTES,
                sha256: "a".repeat(64),
            };
            uploads.handle(&workspace, id, "b".repeat(64), open, uploads.len())
        };
        reserve(&mut uploads).unwrap();
        reserve(&mut uploads).unwrap();
        assert!(reserve(&mut uploads).is_err());
        for upload in uploads.pending.values_mut() {
            upload.receipt.touched -= IDLE;
        }
        uploads.reap();
        assert_eq!(uploads.len(), 0);
        assert!(workspace.list(".").unwrap().is_empty());
    }
}
