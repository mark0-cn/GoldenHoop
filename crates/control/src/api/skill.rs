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
        "workflows/project-testing.md",
        include_str!("skills/goldenhoop/workflows/project-testing.md"),
    ),
    (
        "references/updates.md",
        include_str!("skills/goldenhoop/references/updates.md"),
    ),
    (
        "workflows/workbench.md",
        include_str!("skills/goldenhoop/workflows/workbench.md"),
    ),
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
        "scripts/updates.py",
        include_str!("skills/goldenhoop/scripts/updates.py"),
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
    let tag = format!(
        "\"{}\"",
        digest(&serde_json::to_vec(&manifest).expect("manifest is JSON"))
    );
    let body = axum::body::Bytes::from(buffer);
    router
        .route(
            &format!("{BASE}/manifest.json"),
            get(move |request: axum::http::HeaderMap| async move {
                let unchanged = request
                    .get(header::IF_NONE_MATCH)
                    .is_some_and(|s| s.as_bytes() == tag.as_bytes());
                let headers = [
                    (header::CACHE_CONTROL, "no-store"),
                    (header::ETAG, tag.as_str()),
                ];
                if unchanged {
                    (axum::http::StatusCode::NOT_MODIFIED, headers).into_response()
                } else {
                    (headers, Json(manifest)).into_response()
                }
            }),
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
    #[tokio::test]
    async fn public_manifest_revalidates_without_sending_a_bundle_or_credentials() {
        use axum::body::{Body, to_bytes};
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let api = routes();
        let path = format!("{BASE}/manifest.json");
        let status = api
            .clone()
            .oneshot(Request::get(&path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(status.status(), StatusCode::OK);
        let tag = status.headers()[header::ETAG].clone();
        let body = to_bytes(status.into_body(), 128 * 1024).await.unwrap();
        assert_eq!(
            tag.to_str().unwrap(),
            format!("\"{:x}\"", Sha256::digest(&body))
        );
        let manifest: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            manifest["sha256"],
            format!("{:x}", Sha256::digest(bundle().unwrap()))
        );
        let revalidated = api
            .clone()
            .oneshot(
                Request::get(&path)
                    .header(header::IF_NONE_MATCH, &tag)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(revalidated.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(revalidated.headers()[header::ETAG], tag);
        assert!(
            to_bytes(revalidated.into_body(), 1)
                .await
                .unwrap()
                .is_empty()
        );
        let changed = api
            .oneshot(
                Request::get(&path)
                    .header(header::IF_NONE_MATCH, "old")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(changed.status(), StatusCode::OK);
    }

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
            "scripts/updates.py",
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
