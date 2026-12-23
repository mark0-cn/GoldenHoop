//! Offline content-addressed storage for immutable snapshot files or image archives.
//! The manifest contains no paths. Each data block and the reconstructed file are verified.
use super::*;
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde_json::json;
use std::io::{Read, Seek, SeekFrom, Write};
const BLOCK: usize = 4 * 1024 * 1024;
const MAX: u64 = 1024 * 1024 * 1024 * 1024;

#[derive(clap::Args)]
pub(crate) struct Archive {
    /// Existing absolute private directory, separate from the live installation.
    #[arg(long)]
    store: PathBuf,
    #[command(subcommand)]
    operation: Operation,
}
#[derive(clap::Subcommand)]
enum Operation {
    /// Compress a stopped, immutable source. Reuse blocks already verified in this store.
    Pack { source: PathBuf },
    /// Reconstruct a new file and verify its overall digest.
    Restore { id: String, destination: PathBuf },
    /// Read only blocks covering the requested range, verify each and publish a new file.
    Extract {
        id: String,
        destination: PathBuf,
        #[arg(long)]
        offset: u64,
        #[arg(long)]
        length: u64,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    version: u8,
    length: u64,
    sha256: String,
    blocks: Vec<Option<String>>,
}
fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn block(store: &Path, hash: &str, n: usize) -> CliResult<Vec<u8>> {
    if !files::valid_id(hash) || n > BLOCK {
        return Err("invalid block reference".into());
    }
    let source = files::open(&store.join(format!("block-{hash}.gz")))?;
    if source.metadata()?.len() > BLOCK as u64 + 65536 {
        return Err("invalid block size".into());
    }
    let mut data = Vec::with_capacity(n);
    GzDecoder::new(source)
        .take(n as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() != n || digest(&data) != hash {
        return Err("archive block failed verification".into());
    }
    Ok(data)
}

fn publish(store: &Path, dest: &Path, bytes: &[u8]) -> CliResult<bool> {
    let mut temp = tempfile::NamedTempFile::new_in(store)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(dest) {
        Ok(_) => Ok(true),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn pack(store: &Path, path: &Path) -> CliResult<serde_json::Value> {
    let mut source = files::open(path)?;
    let len = source.metadata()?.len();
    if len > MAX {
        return Err("archive input exceeds 1 TiB".into());
    }
    let mut left = len;
    let mut chunks = Vec::new();
    let mut sha = Sha256::new();
    let mut written = 0u64;
    let mut reused = 0;
    while left > 0 {
        let n = left.min(BLOCK as u64) as usize;
        let mut bytes = vec![0; n];
        source.read_exact(&mut bytes)?;
        sha.update(&bytes);
        if bytes.iter().all(|&b| b == 0) {
            chunks.push(None);
        } else {
            let hash = digest(&bytes);
            let target = store.join(format!("block-{hash}.gz"));
            let mut fresh = false;
            if !target.try_exists()? {
                let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
                encoder.write_all(&bytes)?;
                let data = encoder.finish()?;
                fresh = publish(store, &target, &data)?;
                if fresh {
                    written += data.len() as u64;
                }
            }
            block(store, &hash, n)?;
            if !fresh {
                reused += 1;
            }
            chunks.push(Some(hash));
        }
        left -= n as u64;
    }
    let sha256 = format!("{:x}", sha.finalize());
    if files::digest(path)? != sha256 {
        return Err("archive source changed during capture".into());
    }
    let index = Index {
        version: 1,
        length: len,
        sha256,
        blocks: chunks,
    };
    let body = serde_json::to_vec(&index)?;
    let id = digest(&body);
    let manifest = store.join(format!("index-{id}.json"));
    if !publish(store, &manifest, &body)? && files::digest(&manifest)? != id {
        return Err("archive index collision".into());
    }
    Ok(
        json!({"archive_id":id,"sha256":index.sha256,"bytes":len,"new_block_bytes":written,"reused_blocks":reused,"blocks":index.blocks.len()}),
    )
}

pub(super) fn restore(
    store: &Path,
    id: &str,
    target: &Path,
    range: Option<(u64, u64)>,
) -> CliResult<serde_json::Value> {
    if !files::valid_id(id) || target.try_exists()? {
        return Err("use a verified archive ID and a new destination".into());
    }
    let raw = files::bounded(&store.join(format!("index-{id}.json")), 32 * 1024 * 1024)?;
    if digest(&raw) != id {
        return Err("archive index digest mismatch".into());
    }
    let index: Index = serde_json::from_slice(&raw)?;
    if index.version != 1
        || index.length > MAX
        || index.length.div_ceil(BLOCK as u64) != index.blocks.len() as u64
        || !files::valid_id(&index.sha256)
    {
        return Err("invalid archive geometry".into());
    }
    let (start, length) = range.unwrap_or((0, index.length));
    let end = start
        .checked_add(length)
        .filter(|v| *v <= index.length)
        .ok_or("invalid archive range")?;
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut out = tempfile::NamedTempFile::new_in(parent)?;
    for i in start / BLOCK as u64..end.div_ceil(BLOCK as u64) {
        let base = i * BLOCK as u64;
        let n = (index.length - base).min(BLOCK as u64) as usize;
        let from = start.saturating_sub(base) as usize;
        let to = (end - base).min(n as u64) as usize;
        if let Some(hash) = &index.blocks[i as usize] {
            let data = block(store, hash, n)?;
            out.write_all(&data[from..to])?;
        } else {
            out.seek(SeekFrom::Current((to - from) as i64))?;
        }
    }
    out.as_file().set_len(length)?;
    out.as_file().sync_all()?;
    let hash = files::digest(out.path())?;
    if start == 0 && length == index.length && hash != index.sha256 {
        return Err("archive file failed verification".into());
    }
    out.persist_noclobber(target)?;
    Ok(json!({"archive_id":id,"offset":start,"bytes":length,"sha256":hash}))
}
pub(super) fn run(args: Archive) -> CliResult<u8> {
    files::private_root(&args.store)?;
    let value = match args.operation {
        Operation::Pack { source } => pack(&args.store, &source)?,
        Operation::Extract {
            id,
            destination,
            offset,
            length,
        } => restore(&args.store, &id, &destination, Some((offset, length)))?,
        Operation::Restore { id, destination } => restore(&args.store, &id, &destination, None)?,
    };
    print_json(&value)?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incremental_and_sparse_restore_verify_before_publication() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        let source = dir.join("disk");
        let mut data = vec![1; BLOCK];
        data.resize(BLOCK * 2, 0);
        data.extend_from_slice(b"end");
        fs::write(&source, &data).unwrap();
        let first = pack(dir, &source).unwrap();
        let second = pack(dir, &source).unwrap();
        assert_eq!(second["reused_blocks"], 2);
        assert_eq!(second["new_block_bytes"], 0);
        let id = first["archive_id"].as_str().unwrap();
        let output = dir.join("out");
        restore(dir, id, &output, Some((BLOCK as u64 - 2, 4))).unwrap();
        assert_eq!(fs::read(&output).unwrap(), [1, 1, 0, 0]);
        assert!(restore(dir, id, &output, None).is_err());
        restore(dir, id, &dir.join("full"), None).unwrap();
        assert_eq!(fs::read(dir.join("full")).unwrap(), data);
        fs::write(dir.join(format!("block-{}.gz", digest(b"end"))), b"bad").unwrap();
        assert!(restore(dir, id, &dir.join("broken"), None).is_err());
        assert!(!dir.join("broken").exists());
    }
}
