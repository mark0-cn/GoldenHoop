//! Build workload images on a Docker host. Offline transfer uses a trusted
//! archive digest plus the exact image ID, independent of mutable tags.
use super::*;
use sha2::{Digest, Sha256};
use std::{fs::File, process::Command as Docker};

#[derive(Subcommand)]
pub(super) enum Action {
    List,
    /// Download dependencies and build one recipe. A custom context must contain a Dockerfile.
    Build {
        name: String,
        #[arg(long)]
        context: Option<PathBuf>,
    },
    /// Export to a new archive, returning its digest and exact image ID.
    Export {
        name: String,
        archive: PathBuf,
    },
    /// Load an authenticated, operator-provided Docker archive.
    Import {
        name: String,
        archive: PathBuf,
        sha256: String,
        image_id: String,
    },
}

const TEMPLATES: &[(&str, &str, &str)] = &[
    (
        "python",
        "python3-pip python3-venv",
        "pip3 install --break-system-packages uv==0.8.15 && uv --version",
    ),
    (
        "nodejs",
        "nodejs npm",
        "npm install -g pnpm@9.15.9 && pnpm --version",
    ),
    (
        "rust",
        "rustc cargo build-essential",
        "rustc --version && cargo --version",
    ),
    (
        "browser",
        "chromium chromium-sandbox python3-pip fonts-dejavu-core",
        "pip3 install --break-system-packages playwright==1.55.0 && python3 -c 'import playwright.sync_api' && chromium --version",
    ),
    (
        "office",
        "libreoffice-writer libreoffice-calc poppler-utils fonts-wqy-zenhei",
        "libreoffice --version && pdftotext -v",
    ),
    (
        "ai-coding",
        "git build-essential python3-pip python3-venv nodejs npm",
        "git --version && node --version && gcc --version",
    ),
    (
        "data-analysis",
        "jupyter-notebook python3-pandas python3-numpy python3-openpyxl",
        "python3 -c 'import pandas,numpy,openpyxl,notebook'",
    ),
    ("vscode", "git libatomic1", "code-server --version"),
];

fn recipe(name: &str) -> CliResult<String> {
    let (_, packages, check) = TEMPLATES
        .iter()
        .find(|t| t.0 == name)
        .ok_or("unknown recipe")?;
    let vscode = if name == "vscode" {
        "COPY --from=ghcr.io/coder/code-server:4.99.4 /usr/lib/code-server /usr/lib/code-server\nRUN ln -s /usr/lib/code-server/bin/code-server /usr/local/bin/code-server\n"
    } else {
        ""
    };
    Ok(format!(
        "FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e\n\
        {vscode}RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends python3 ca-certificates {packages} && ln -s /usr/bin/python3 /usr/local/bin/python && python --version && rm -rf /var/lib/apt/lists/* && {check}\n\
        WORKDIR /workspace\n"
    ))
}

fn checked(cmd: &mut Docker) -> CliResult<()> {
    if !cmd.status()?.success() {
        return Err("Docker command failed".into());
    }
    Ok(())
}

fn inspect(tag: &str) -> CliResult<String> {
    let output = Docker::new("docker")
        .args([
            "image",
            "inspect",
            "--format",
            "{{.Os}}/{{.Architecture}} {{.Id}}",
            tag,
        ])
        .output()?;
    if !output.status.success() {
        return Err("image unavailable".into());
    }
    let value = String::from_utf8(output.stdout)?;
    let id = value
        .trim()
        .strip_prefix("linux/amd64 sha256:")
        .ok_or("expected Linux amd64 image")?;
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid image digest".into());
    }
    Ok(format!("sha256:{id}"))
}

fn digest(file: &mut File) -> CliResult<String> {
    let mut hasher = Sha256::new();
    std::io::copy(file, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

pub(super) fn run(action: Action) -> CliResult<u8> {
    let name = match &action {
        Action::List => {
            let mut items:Vec<_> = TEMPLATES.iter().map(|(name,_,_)|serde_json::json!({
                "name":name,"version":1,"image":format!("goldenhoop-env/{name}:1"),"profile":"local-gvisor"
            })).collect();
            items.push(serde_json::json!({"name":"desktop","profile":"local-firecracker","source":"desktop/defaults.json"}));
            print_json(&items)?;
            return Ok(0);
        }
        Action::Build { name, .. } | Action::Export { name, .. } | Action::Import { name, .. } => {
            name.clone()
        }
    };
    let tag = environment(&name)?.image;
    match action {
        Action::Build { context, .. } => {
            let dir = tempfile::tempdir()?;
            let context = match context {
                Some(dir) => dir.canonicalize()?,
                None => {
                    std::fs::write(dir.path().join("Dockerfile"), recipe(&name)?)?;
                    dir.path().to_owned()
                }
            };
            checked(
                Docker::new("docker")
                    .args([
                        "build",
                        "--platform",
                        "linux/amd64",
                        "--label",
                        "dev.goldenhoop.owner=environment-catalog",
                        "--tag",
                        &tag,
                    ])
                    .arg(context),
            )?;
        }
        Action::Export { archive, .. } => {
            let id = inspect(&tag)?;
            let dir = archive
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            let mut output = tempfile::NamedTempFile::new_in(dir)?;
            checked(
                Docker::new("docker")
                    .args(["image", "save", &id])
                    .stdout(output.reopen()?),
            )?;
            let hash = digest(output.as_file_mut())?;
            output.persist_noclobber(&archive)?;
            print_json(&serde_json::json!({"sha256":hash,"image_id":id,"archive":archive}))?;
            return Ok(0);
        }
        Action::Import {
            archive,
            sha256,
            image_id,
            ..
        } => {
            use std::io::Seek;
            let mut sealed = tempfile::tempfile()?;
            std::io::copy(&mut File::open(archive)?, &mut sealed)?;
            sealed.rewind()?;
            if digest(&mut sealed)? != sha256 {
                return Err("archive digest mismatch".into());
            }
            if image_id.len() != 71
                || !image_id.starts_with("sha256:")
                || !image_id[7..].bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err("expected an immutable image ID".into());
            }
            sealed.rewind()?;
            checked(Docker::new("docker").args(["image", "load"]).stdin(sealed))?;
            if inspect(&image_id)? != image_id {
                return Err("image ID mismatch".into());
            }
            checked(Docker::new("docker").args(["image", "tag", &image_id, &tag]))?;
        }
        Action::List => unreachable!(),
    }
    print_json(&serde_json::json!({"name":name,"tag":tag,"image_id":inspect(&tag)?}))?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn catalog_python_is_the_installed_interpreter() {
        for (name, _, _) in super::TEMPLATES {
            let dockerfile = super::recipe(name).unwrap();
            assert!(
                dockerfile
                    .contains("ln -s /usr/bin/python3 /usr/local/bin/python && python --version")
            );
        }
    }
}
