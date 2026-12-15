//! Explicit client-side transfers for larger files. Fixed-size chunks keep every RPC within
//! the service limit. Verification and assembly run inside the selected sandbox.
use super::*;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs::File, path::Path};
const CHUNK: usize = 8 * 1024 * 1024;
const LIMIT: u64 = 1024 * 1024 * 1024;

pub(super) fn path_ok(s: &str) -> CliResult<()> {
    if s.len() > 512
        || s.split('/').any(|c| {
            c.is_empty()
                || matches!(c, "." | "..")
                || c.len() > 180
                || c.chars().any(|x| x.is_control() || x == '\\')
        })
    {
        return Err("supply a relative workspace file path without dot segments".into());
    }
    Ok(())
}

pub(super) async fn execute(
    client: &Client,
    sid: Uuid,
    script: &str,
    args: &[&str],
) -> CliResult<Vec<u8>> {
    let mut command = CommandSpec::new(
        ["/bin/sh", "-ceu", script, "gh-transfer"]
            .into_iter()
            .chain(args.iter().copied()),
    );
    command.timeout_seconds = 300;
    let out = client.run(sid, &command).await?;
    if out.execution.state != ExecutionState::Succeeded
        || out.execution.exit_code != Some(0)
        || out.execution.output_truncated
    {
        return Err(format!(
            "workspace command {} failed, inspect its execution log",
            out.execution.id
        )
        .into());
    }
    Ok(out.stdout)
}

fn digest(path: &Path) -> CliResult<(u64, String)> {
    let mut reader = File::open(path)?.take(LIMIT + 1);
    let mut sha = Sha256::new();
    let size = std::io::copy(&mut reader, &mut sha)?;
    if size > LIMIT {
        return Err("file exceeds 1 GiB transfer limit".into());
    }
    Ok((size, format!("{:x}", sha.finalize())))
}

fn transfer_id(id: Uuid, remote: &str, hash: &str) -> String {
    format!(
        "gh-transfer-{:x}",
        Sha256::digest(format!("{id}/{remote}/{hash}"))
    )
}

pub(super) async fn upload(
    client: &Client,
    sid: Uuid,
    source: &Path,
    remote: &str,
) -> CliResult<String> {
    path_ok(remote)?;
    let (size, hash) = digest(source)?;
    let prefix = transfer_id(sid, remote, &hash);
    let existing = execute(
        client,
        sid,
        r#"for p in "$1".part-???; do
  if test -f "$p" && ! test -L "$p"; then sha256sum "$p"; fi
done"#,
        &[&prefix],
    )
    .await?;
    let resume = std::str::from_utf8(&existing)?;
    let mut file = File::open(source)?;
    let count = size.div_ceil(CHUNK as u64).max(1);
    for index in 0..count {
        let mut chunk = Vec::new();
        Read::by_ref(&mut file)
            .take(CHUNK as u64)
            .read_to_end(&mut chunk)?;
        let name = format!("{prefix}.part-{index:03}");
        let expected = format!("{:x}  {name}", Sha256::digest(&chunk));
        if !resume.lines().any(|v| v == expected) {
            client.write_file(sid, &name, &chunk).await?;
        }
        eprintln!("uploaded {}/{}", index + 1, count);
    }
    execute(client,sid,r#"out="./$2"
if test -e "$out" || test -L "$out"; then
  test -f "$out" && ! test -L "$out" && test "$(sha256sum < "$out" | cut -d ' ' -f1)" = "$3" || exit 2
else
  tmp=$(mktemp "${out}.upload.XXXXXXXX")
  trap 'rm -f -- "$tmp"' EXIT
  i=0
  while test "$i" -lt "$4"; do
    p=$(printf '%s.part-%03d' "$1" "$i")
    test -f "$p" && ! test -L "$p" && cat "$p" >> "$tmp" || exit 3
    i=$((i+1))
  done
  test "$(sha256sum < "$tmp" | cut -d ' ' -f1)" = "$3"
  ln -T -- "$tmp" "$out"
fi
i=0
while test "$i" -lt "$4"; do
  rm -f -- "$(printf '%s.part-%03d' "$1" "$i")"
  i=$((i+1))
done"#,&[&prefix,remote,&hash,&count.to_string()]).await?;
    Ok(hash)
}

pub(super) async fn download(
    client: &Client,
    sid: Uuid,
    remote: &str,
    target: &Path,
) -> CliResult<String> {
    path_ok(remote)?;
    if target.try_exists()? {
        return Err("destination already exists".into());
    }
    let data = execute(
        client,
        sid,
        r#"test -f "./$1" && ! test -L "./$1"
wc -c < "./$1"
sha256sum < "./$1""#,
        &[remote],
    )
    .await?;
    let text = std::str::from_utf8(&data)?;
    let mut fields = text.split_ascii_whitespace();
    let size: u64 = fields.next().ok_or("missing size")?.parse()?;
    let hash = fields.next().ok_or("missing digest")?;
    if size > LIMIT || hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid file bounds or digest".into());
    }
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let prefix = transfer_id(sid, remote, hash);
    let partial = parent.join(format!(".{prefix}.partial"));
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    let mut start = 0;
    if partial
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= size && m.len().is_multiple_of(CHUNK as u64))
    {
        let n = std::io::copy(&mut File::open(&partial)?.take(size), &mut tmp)?;
        start = n / (CHUNK as u64);
    }
    let stage = format!("gh-export-{}", Uuid::new_v4());
    let fetch = async {
        for i in start..size.div_ceil(CHUNK as u64) {
            execute(
                client,
                sid,
                r#"dd if="./$1" of="$2" bs=1048576 skip="$3" count=8 2>/dev/null"#,
                &[remote, &stage, &(i * 8).to_string()],
            )
            .await?;
            let data = client.read_file(sid, &stage, CHUNK as u64).await?;
            if data.len() as u64 != (size - i * CHUNK as u64).min(CHUNK as u64) {
                return Err("short download".into());
            }
            tmp.write_all(&data)?;
        }
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    if start < size.div_ceil(CHUNK as u64) {
        let cleanup = client.remove_file(sid, &stage).await;
        if let Err(e) = cleanup {
            eprintln!("temporary file {stage} cleanup unconfirmed: {e}");
        }
    }
    tmp.as_file().sync_all()?;
    if let Err(e) = fetch {
        if !partial.try_exists()? {
            tmp.persist_noclobber(&partial)?;
        }
        return Err(e);
    }
    if digest(tmp.path())? != (size, hash.to_string()) {
        return Err("source changed or an incomplete part failed verification".into());
    }
    tmp.persist_noclobber(target)?;
    if partial.symlink_metadata().is_ok_and(|m| m.is_file()) {
        let mut original = File::open(&partial)?;
        let mut check = File::open(target)?.take(original.metadata()?.len());
        let mut a = Sha256::new();
        let mut b = Sha256::new();
        std::io::copy(&mut original, &mut a)?;
        std::io::copy(&mut check, &mut b)?;
        if a.finalize() == b.finalize() {
            std::fs::remove_file(partial)?;
        }
    }
    Ok(hash.to_string())
}

/// Export a committed tree only, excluding local credentials and untracked files.
pub(super) async fn import(
    client: &Client,
    sid: Uuid,
    source: &Path,
    destination: &str,
) -> CliResult<()> {
    path_ok(destination)?;
    let folder = tempfile::tempdir()?;
    let archive = folder.path().join("tree.tar");
    let run = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(source)
            .args(args)
            .env_remove("GOLDENHOOP_API_TOKEN")
            .env_remove("GOLDENHOOP_WEBHOOK_SECRET")
            .stdin(std::process::Stdio::null())
            .output()
    };
    let head = run(&["rev-parse", "--verify", "HEAD^{commit}"])?;
    let revision = std::str::from_utf8(&head.stdout)?.trim();
    if !head.status.success()
        || !matches!(revision.len(), 40 | 64)
        || !revision.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err("select a trusted local checkout with a committed HEAD".into());
    }
    if !run(&[
        "archive",
        "--format=tar",
        "--output",
        archive.to_str().ok_or("archive path is not UTF-8")?,
        revision,
    ])?
    .status
    .success()
    {
        return Err("could not archive the committed tree".into());
    }
    let remote = format!("gh-tree-{revision}.tar");
    let hash = upload(client, sid, &archive, &remote).await?;
    let outcome=execute(client,sid,r#"dest="./$2"
test ! -e "$dest" && test ! -L "$dest"
mkdir -- "$dest"
tar -xf "$1" -C "$dest"
git -C "$dest" init -q
git -C "$dest" add -f -- .
git -C "$dest" -c user.name=GoldenHoop -c user.email=workspace@localhost commit --allow-empty -qm "Imported $3""#,&[&remote,destination,revision]).await;
    let cleanup = client.remove_file(sid, &remote).await;
    outcome?;
    cleanup?;
    print_json(
        &json!({"sandbox_id":sid,"source_commit":revision,"workspace":destination,"archive_sha256":hash}),
    )
}
