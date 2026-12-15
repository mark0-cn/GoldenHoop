//! Only the trusted client may publish a reviewed patch. Use a private index, keep HEAD and
//! the working tree unchanged, and never run code from the sandbox on the client.
use super::*;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::process::{Command as Process, Stdio};

#[derive(clap::Args)]
pub(crate) struct Options {
    /// A trusted checkout of the exact GitHub repository.
    repository: PathBuf,
    patch: PathBuf,
    /// Exact commit imported into the workspace.
    #[arg(long)]
    base_commit: String,
    /// GitHub repository in owner/name form.
    #[arg(long)]
    repo: String,
    #[arg(long, default_value = "main")]
    base: String,
    /// Explicitly authorize publishing one already inspected patch to a new branch.
    #[arg(long)]
    publish: bool,
    #[arg(long, requires = "publish")]
    approved_sha256: Option<String>,
}
fn safe_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && !s.starts_with(['-', '.'])
        && !s.ends_with('.')
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
fn checked(cmd: &mut Process, input: Option<&[u8]>) -> CliResult<String> {
    let mut child = cmd
        .env_remove("GOLDENHOOP_API_TOKEN")
        .env_remove("GOLDENHOOP_WEBHOOK_SECRET")
        .env_remove("GOLDENHOOP_WEBHOOK_URL")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .spawn()?;
    if let Some(input) = input {
        child
            .stdin
            .take()
            .ok_or("no command stdin")?
            .write_all(input)?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        return Err("Git operation was not confirmed".into());
    }
    Ok(String::from_utf8(out.stdout)?.trim_end().to_owned())
}
pub(super) fn run(opt: &Options) -> CliResult<()> {
    let Some((owner, name)) = opt.repo.split_once('/') else {
        return Err("expected owner/repository".into());
    };
    if !safe_name(owner)
        || !safe_name(name)
        || !safe_name(&opt.base)
        || !matches!(opt.base_commit.len(), 40 | 64)
        || !opt.base_commit.bytes().all(|v| v.is_ascii_hexdigit())
    {
        return Err("invalid GitHub target or base commit".into());
    }
    let mut data = Vec::new();
    std::fs::File::open(&opt.patch)?
        .take(64 * 1024 * 1024 + 1)
        .read_to_end(&mut data)?;
    if data.is_empty() || data.len() > 64 * 1024 * 1024 {
        return Err("review patches must be nonempty and at most 64 MiB".into());
    }
    let digest = format!("{:x}", Sha256::digest(&data));
    if opt.publish && opt.approved_sha256.as_deref() != Some(&digest) {
        return Err("publication requires the exact reviewed SHA-256".into());
    }
    let folder = tempfile::tempdir()?;
    let git = |args: &[&str], input: Option<&[u8]>| {
        checked(
            Process::new("git")
                .arg("-C")
                .arg(&opt.repository)
                .arg("-c")
                .arg(format!("core.hooksPath={}", folder.path().display()))
                .env("GIT_INDEX_FILE", folder.path().join("index"))
                .env("GIT_TERMINAL_PROMPT", "0")
                .args(args),
            input,
        )
    };
    let head = git(&["rev-parse", "--verify", "HEAD^{commit}"], None)?;
    if head != opt.base_commit {
        return Err("checkout HEAD differs from the imported commit".into());
    }
    let url = git(&["remote", "get-url", "--push", "--all", "origin"], None)?;
    if ![
        format!("https://github.com/{}", opt.repo),
        format!("git@github.com:{}", opt.repo),
    ]
    .contains(&url.trim_end_matches(".git").to_owned())
    {
        return Err("origin does not match the reviewed GitHub repository".into());
    }
    git(&["read-tree", &head], None)?;
    git(
        &["apply", "--cached", "--binary", "--whitespace=nowarn", "-"],
        Some(&data),
    )?;
    let paths = git(
        &[
            "diff",
            "--cached",
            "--name-only",
            "--no-renames",
            "-z",
            &head,
        ],
        None,
    )?;
    let paths: Vec<_> = paths.split_terminator('\0').collect();
    if paths.is_empty()
        || paths.iter().any(|p| {
            p.split('/').any(|component| {
                matches!(
                    component.to_ascii_lowercase().as_str(),
                    ".github" | ".gitmodules" | ".git" | ".env"
                )
            })
        })
    {
        return Err("empty patch or protected repository paths, inspect manually".into());
    }
    let branch = format!("goldenhoop/job-{}", &digest[..16]);
    print_json(
        &json!({"review_sha256":digest,"base":head,"repository":opt.repo,"branch":branch,"paths":paths}),
    )?;
    if !opt.publish {
        return Ok(());
    }
    let remote = git(
        &[
            "ls-remote",
            "--exit-code",
            "origin",
            &format!("refs/heads/{}", opt.base),
        ],
        None,
    )?;
    if remote.split_whitespace().next() != Some(head.as_str()) {
        return Err("remote base changed since review".into());
    }
    let tree = git(&["write-tree"], None)?;
    let commit = git(
        &[
            "commit-tree",
            &tree,
            "-p",
            &head,
            "-m",
            "Apply reviewed GoldenHoop workspace changes",
        ],
        None,
    )?;
    // Require that the destination ref does not exist, including in a race with another client.
    let dest = format!("refs/heads/{branch}");
    git(
        &[
            "push",
            &format!("--force-with-lease={dest}:"),
            &url,
            &format!("{commit}:{dest}"),
        ],
        None,
    )?;
    let link = checked(
        Process::new("gh")
            .current_dir(&opt.repository)
            .env("GH_HOST", "github.com")
            .args([
                "pr",
                "create",
                "--repo",
                &opt.repo,
                "--head",
                &branch,
                "--base",
                &opt.base,
                "--draft",
                "--title",
                "Review GoldenHoop workspace changes",
                "--body",
                &format!("Reviewed patch SHA-256 `{digest}` against `{head}`."),
            ]),
        None,
    )
    .map_err(|_| {
        format!(
            "branch {branch} was pushed, inspect existing pull requests before retrying creation"
        )
    })?;
    print_json(&json!({"draft":link,"commit":commit}))
}
