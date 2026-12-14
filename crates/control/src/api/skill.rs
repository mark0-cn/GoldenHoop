//! Public, versioned, immutable Skill files. Never include request, member or credential data.
use super::desktop_viewer::asset;
use super::{Router, get};
use axum::{Json, http::header, response::IntoResponse};
use serde_json::json;
use sha2::{Digest, Sha256};
const BASE: &str = "/console/skills/goldenhoop";
const FILES: &[(&str, &str)] = &[
    ("SKILL.md", include_str!("skills/goldenhoop/SKILL.md")),
    (
        "references/capabilities.md",
        include_str!("skills/goldenhoop/references/capabilities.md"),
    ),
    (
        "references/python-sdk.md",
        include_str!("skills/goldenhoop/references/python-sdk.md"),
    ),
    (
        "references/rust-sdk.md",
        include_str!("skills/goldenhoop/references/rust-sdk.md"),
    ),
    (
        "references/typescript-sdk.md",
        include_str!("skills/goldenhoop/references/typescript-sdk.md"),
    ),
    (
        "references/mcp.md",
        include_str!("skills/goldenhoop/references/mcp.md"),
    ),
    (
        "references/http.md",
        include_str!("skills/goldenhoop/references/http.md"),
    ),
    (
        "workflows/sandbox.md",
        include_str!("skills/goldenhoop/workflows/sandbox.md"),
    ),
    (
        "workflows/data-analysis.md",
        include_str!("skills/goldenhoop/workflows/data-analysis.md"),
    ),
    (
        "workflows/desktop.md",
        include_str!("skills/goldenhoop/workflows/desktop.md"),
    ),
    (
        "workflows/browser.md",
        include_str!("skills/goldenhoop/workflows/browser.md"),
    ),
    (
        "workflows/snapshots.md",
        include_str!("skills/goldenhoop/workflows/snapshots.md"),
    ),
    (
        "workflows/parallel-tasks.md",
        include_str!("skills/goldenhoop/workflows/parallel-tasks.md"),
    ),
    (
        "scripts/discover.py",
        include_str!("skills/goldenhoop/scripts/discover.py"),
    ),
    (
        "scripts/doctor.py",
        include_str!("skills/goldenhoop/scripts/doctor.py"),
    ),
    (
        "openapi.json",
        include_str!("../../../../spec/domain.openapi.json"),
    ),
];

fn bundle() -> std::io::Result<Vec<u8>> {
    let mut tar = tar::Builder::new(Vec::new());
    for (path, text) in FILES {
        let mut header = tar::Header::new_ustar();
        header.set_size(text.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        header.set_cksum();
        tar.append_data(&mut header, format!("goldenhoop/{path}"), text.as_bytes())?;
    }
    tar.into_inner()
}

pub(super) fn routes() -> Router {
    let mut router = Router::new();
    for &(name, text) in FILES {
        let media = if name.ends_with(".md") {
            "text/markdown; charset=utf-8"
        } else if name.ends_with(".json") {
            "application/json"
        } else {
            "text/plain; charset=utf-8"
        };
        router = router.route(
            &format!("{BASE}/{name}"),
            get(move || async move { asset(media, text) }),
        );
    }
    let Ok(buffer) = bundle() else { return router };
    let digest = |b: &[u8]| format!("{:x}", Sha256::digest(b));
    let manifest = json!({"name":"goldenhoop","version":env!("CARGO_PKG_VERSION"),"schema_version":1,
        "archive":"bundle.tar","sha256":digest(&buffer),"bytes":buffer.len(),
        "files":FILES.iter().map(|(path,data)|json!({"path":path,"sha256":digest(data.as_bytes()),"bytes":data.len()})).collect::<Vec<_>>()});
    let body = axum::body::Bytes::from(buffer);
    router
        .route(
            &format!("{BASE}/manifest.json"),
            get(move || async move { ([(header::CACHE_CONTROL, "no-store")], Json(manifest)) }),
        )
        .route(
            &format!("{BASE}/bundle.tar"),
            get(move || async move {
                (
                    [
                        (header::CONTENT_TYPE, "application/x-tar"),
                        (
                            header::CONTENT_DISPOSITION,
                            "attachment; filename=goldenhoop-skill.tar",
                        ),
                        (header::CACHE_CONTROL, "no-store"),
                    ],
                    body,
                )
                    .into_response()
            }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skill_bundle_is_reproducible_and_only_contains_approved_files() {
        let data = bundle().unwrap();
        assert_eq!(data, bundle().unwrap());
        let mut archive = tar::Archive::new(&data[..]);
        let mut names = std::collections::BTreeSet::new();
        for item in archive.entries().unwrap() {
            let item = item.unwrap();
            assert!(item.header().entry_type().is_file());
            let name = item.path().unwrap();
            assert!(
                name.starts_with("goldenhoop")
                    && name
                        .components()
                        .all(|p| matches!(p, std::path::Component::Normal(_)))
            );
            assert!(names.insert(name.into_owned()));
        }
        assert_eq!(names.len(), FILES.len());
        for f in [
            "SKILL.md",
            "scripts/doctor.py",
            "scripts/discover.py",
            "references/python-sdk.md",
            "references/rust-sdk.md",
            "references/typescript-sdk.md",
            "openapi.json",
        ] {
            assert!(names.contains(&std::path::Path::new("goldenhoop").join(f)));
        }
    }
}
