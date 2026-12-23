//! Bounded remote edits and opt-in local directory sync. Never interpret
//! received paths as absolute names or follow links. Missing files aren't deleted.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const MAX: u64 = 16 * 1024 * 1024;
use goldenhoop_client::capacity::{
    PROJECT_ARCHIVE_BYTES as TOTAL, PROJECT_FILES, PROJECT_TREE_ENTRIES,
};
fn safe(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 512
        && !p.contains(['\\', ':'])
        && !p.chars().any(char::is_control)
        && p.split('/').all(|part| {
            let lower = part.to_ascii_lowercase();
            let stem = lower.split('.').next().unwrap_or_default();
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && part.trim() == part
                && !matches!(stem, "prn" | "con" | "aux" | "nul")
                && !((stem.starts_with("com") || stem.starts_with("lpt"))
                    && stem.len() == 4
                    && stem.as_bytes()[3].is_ascii_digit())
        })
}
fn skip(s: &str) -> bool {
    let name = s.to_ascii_lowercase();
    matches!(
        name.as_str(),
        ".git"
            | ".svn"
            | ".hg"
            | ".ssh"
            | ".aws"
            | ".npmrc"
            | ".pypirc"
            | ".netrc"
            | ".venv"
            | "venv"
            | "node_modules"
            | "target"
            | "dist"
            | ".cache"
            | "__pycache__"
            | ".codex"
            | ".claude"
            | "credentials"
            | "credentials.json"
            | "id_rsa"
            | "id_ed25519"
    ) || name.starts_with(".env")
        || name.ends_with(".key")
        || name.ends_with(".pem")
        || name.ends_with(".pfx")
}

pub(super) fn remote(info: &AgentConnection, path: &str, root_ok: bool) -> CliResult<String> {
    let prefix = if info.project_root == "/workspace/project" {
        "project/"
    } else {
        ""
    };
    if root_ok && path == "." {
        return Ok(if prefix.is_empty() { "." } else { "project" }.to_owned());
    }
    if !safe(path) {
        return Err("Expected a safe project-relative file name".into());
    }
    Ok(format!("{prefix}{path}"))
}
async fn optional(c: &Client, id: Uuid, path: &str) -> CliResult<Option<Vec<u8>>> {
    match c.read_file(id, path, MAX).await {
        Ok(data) => Ok(Some(data)),
        Err(goldenhoop_client::Error::Api(e)) if e.code == ErrorCode::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
pub(super) async fn read_batch(
    c: &Client,
    info: &AgentConnection,
    paths: Vec<String>,
) -> CliResult<Value> {
    if paths.is_empty() || paths.len() > 64 {
        return Err("Select 1 to 64 files".into());
    }
    let sid = info.run_id()?;
    let mut files = vec![];
    let mut budget = 768 * 1024;
    for name in paths {
        let data = c
            .read_file(sid, &remote(info, &name, false)?, budget)
            .await?;
        budget = budget
            .checked_sub(data.len() as u64)
            .ok_or("File set too large")?;
        let body =
            std::str::from_utf8(&data).map_err(|_| "Use the binary SDK for non-text files")?;
        files.push(json!({"path":name,"sha256":hash(&data),"text":body}))
    }
    Ok(json!({"files":files}))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    path: String,
    text: String,
    base_sha256: Option<String>,
}
pub(super) async fn write_batch(
    c: &Client,
    info: &AgentConnection,
    files: Vec<Edit>,
) -> CliResult<Value> {
    let sid = info.run_id()?;
    if files.is_empty()
        || files.len() > 64
        || files.iter().map(|f| f.text.len()).sum::<usize>() > 768 * 1024
    {
        return Err("Invalid batch size".into());
    }
    let mut names = BTreeSet::new();
    let mut plan = vec![];
    let mut result = vec![];
    for e in files {
        let path = remote(info, &e.path, false)?;
        if !names.insert(path.clone()) {
            return Err("Duplicate edit".into());
        }
        let current = optional(c, sid, &path).await?.map(hash);
        let next = hash(&e.text);
        if current.as_ref() == Some(&next) {
            result.push(json!({"path":e.path,"state":"unchanged","sha256":next}));
        } else if current != e.base_sha256 {
            return Err(format!("Review the current digest before editing {}", e.path).into());
        } else {
            plan.push((path, e, next))
        }
    }
    for (path, edit, digest) in plan {
        let written: CliResult<()> = async {
            if optional(c, sid, &path).await?.map(hash) != edit.base_sha256 {
                return Err("Concurrent modification".into());
            }
            c.write_file(sid, &path, edit.text.as_bytes()).await?;
            if hash(c.read_file(sid, &path, MAX).await?) != digest {
                return Err("Read-back mismatch".into());
            }
            Ok(())
        }
        .await;
        if let Err(err) = written {
            return Ok(
                json!({"success":false,"files":result,"uncertain_path":edit.path,"error":err.to_string()}),
            );
        }
        result.push(json!({"path":edit.path,"state":"verified","sha256":digest}));
    }
    Ok(json!({"success":true,"files":result}))
}

type Index = BTreeMap<String, String>;
fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}
fn local_dir(root: &Path) -> CliResult<Index> {
    let mut pending = vec![root.to_owned()];
    let mut count = 0;
    let mut bytes = 0;
    let mut entries = BTreeMap::new();
    while let Some(path) = pending.pop() {
        for entry in fs::read_dir(path)? {
            let p = entry?.path();
            let relative = p
                .strip_prefix(root)?
                .to_str()
                .ok_or("Non-UTF-8 name")?
                .replace(std::path::MAIN_SEPARATOR, "/");
            if relative.split('/').any(skip) {
                continue;
            }
            let meta = p.symlink_metadata()?;
            if !safe(&relative) || linked(&meta) {
                return Err("Unsafe local path in sync directory".into());
            }
            count += 1;
            if count > PROJECT_TREE_ENTRIES {
                return Err("Select a smaller project directory".into());
            }
            if meta.is_dir() {
                pending.push(p);
                continue;
            }
            if entries.len() >= PROJECT_FILES || !meta.is_file() || meta.len() > MAX {
                return Err("Unsupported project entry or file exceeds 16 MiB".into());
            }
            bytes += meta.len();
            if bytes > TOTAL as u64 {
                return Err("Select at most 256 MiB across all project files".into());
            }
            entries.insert(relative, hash(fs::read(p)?));
        }
    }
    Ok(entries)
}
async fn remote_dir(c: &Client, info: &AgentConnection) -> CliResult<Index> {
    let sid = info.run_id()?;
    let mut paths = vec![".".to_owned()];
    let mut seen = BTreeSet::new();
    let mut files = Index::new();
    let mut bytes = 0;
    while let Some(dir) = paths.pop() {
        let parent = remote(info, &dir, true)?;
        for item in c.list_files(sid, &parent).await? {
            let child = item.path.strip_prefix("./").unwrap_or(&item.path);
            let leaf = if parent == "." {
                child
            } else {
                child
                    .strip_prefix(&format!("{parent}/"))
                    .ok_or("Invalid listing")?
            };
            if skip(leaf) {
                continue;
            }
            let name = if dir == "." {
                leaf.to_owned()
            } else {
                format!("{dir}/{leaf}")
            };
            if leaf.contains('/')
                || !safe(&name)
                || !seen.insert(name.to_lowercase())
                || seen.len() > PROJECT_TREE_ENTRIES
            {
                return Err("Unsafe or oversized project tree".into());
            }
            if item.kind == FileKind::Directory {
                paths.push(name);
                continue;
            }
            if files.len() >= PROJECT_FILES || item.kind != FileKind::File || item.size > MAX {
                return Err("Unsupported remote file".into());
            }
            bytes += item.size;
            if bytes > TOTAL as u64 {
                return Err("Select at most 256 MiB across all project files".into());
            }
            let content = c.read_file(sid, child, MAX).await?;
            if content.len() as u64 != item.size {
                return Err("Remote file changed during comparison".into());
            }
            files.insert(name, hash(content));
        }
    }
    Ok(files)
}

pub(super) async fn directory(
    c: &Client,
    info: &AgentConnection,
    dir: &Path,
    pull: bool,
    apply: bool,
) -> CliResult<Value> {
    if linked(&dir.symlink_metadata()?) || !dir.is_dir() {
        return Err("Choose an existing directory without links".into());
    }
    let root = dir.canonicalize()?;
    if root.parent().is_none() || root == home()?.canonicalize()? {
        return Err("Select a project, not the whole home or drive".into());
    }
    let sid = info.run_id()?;
    let file = config()?.join(format!(
        "sync-{}.json",
        hash(format!(
            "{}:{}:{}",
            info.agent_id,
            info.binding.id,
            root.display()
        ))
    ));
    let mut known: Index = if file.try_exists()? {
        serde_json::from_slice(&fs::read(&file)?)?
    } else {
        Index::new()
    };
    let local = local_dir(&root)?;
    let remote_files = remote_dir(c, info).await?;
    let (from, to) = if pull {
        (&remote_files, &local)
    } else {
        (&local, &remote_files)
    };
    let mut changed = vec![];
    let mut conflicts = vec![];
    for (name, digest) in from {
        if Some(digest) == to.get(name) {
            known.insert(name.clone(), digest.clone());
            continue;
        }
        if to.get(name) != known.get(name) {
            conflicts.push(name);
            continue;
        }
        changed.push(name);
    }
    if apply && !conflicts.is_empty() {
        return Err("Sync stopped. Resolve conflicts shown by the preview first.".into());
    }
    if apply {
        let local_root = cap_std::fs::Dir::open_ambient_dir(&root, cap_std::ambient_authority())?;
        for name in &changed {
            let path = remote(info, name, false)?;
            let original = optional(c, sid, &path).await?;
            if original.as_ref().map(hash).as_ref() != remote_files.get(*name) {
                return Err("Remote path changed during sync".into());
            }
            let target = root.join(name);
            if pull {
                for item in target.ancestors().take_while(|p| *p != root) {
                    if item.symlink_metadata().is_ok_and(|v| linked(&v)) {
                        return Err("Refusing a link".into());
                    }
                }
                if inspect_local(&target)?.as_ref() != local.get(*name) {
                    return Err("Local path changed during sync".into());
                }
                let parent = Path::new(name).parent().ok_or("Invalid file path")?;
                if !parent.as_os_str().is_empty() {
                    local_root.create_dir_all(parent)?
                }
                let data = original.ok_or("Remote file is missing")?;
                let temp = parent.join(format!(".gh-sync-{}", Uuid::new_v4()));
                let mut f = local_root.open_with(
                    &temp,
                    cap_std::fs::OpenOptions::new().write(true).create_new(true),
                )?;
                f.write_all(&data)?;
                f.sync_all()?;
                drop(f);
                if let Err(e) = local_root.rename(&temp, &local_root, name) {
                    let _ = local_root.remove_file(&temp);
                    return Err(e.into());
                }
                if hash(local_root.read(name)?) != from[*name] {
                    return Err("Local write did not verify".into());
                }
            } else {
                let bytes = local_root.read(name)?;
                if hash(&bytes) != from[*name] {
                    return Err("File changed during sync".into());
                }
                c.write_file(sid, &path, &bytes).await?;
                if hash(c.read_file(sid, &path, MAX).await?) != from[*name] {
                    return Err("Remote write did not verify".into());
                }
            }
            known.insert((*name).clone(), from[*name].clone());
            write_json(&file, &known)?;
        }
        write_json(&file, &known)?;
    }
    Ok(
        json!({"direction":if pull{"pull"}else{"push"},"apply":apply,"files":changed,"conflicts":conflicts,"delete":false}),
    )
}
fn inspect_local(file: &Path) -> CliResult<Option<String>> {
    Ok(if file.try_exists()? {
        Some(hash(fs::read(file)?))
    } else {
        None
    })
}
