//! Pipe-only client of the private KVM contract; the fixture owns both ends.
use goldenhoop_client::{Client, WorkspaceDesktop};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    io::{self, BufRead, IsTerminal, Write},
    num::NonZeroU64,
};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    action: String,
    endpoint: String,
    token: String,
    workspace: Uuid,
    generation: NonZeroU64,
    sandbox: Uuid,
    key: Option<String>,
    pool: Option<Uuid>,
    text: Option<String>,
    point: Option<[u16; 2]>,
}

#[tokio::test]
#[ignore = "private pipes from tests/firecracker_desktop_contract.py"]
async fn private_call() {
    assert_eq!(std::env::var("GH_DESKTOP_PRIVATE_PIPE").as_deref(), Ok("1"));
    assert!(!io::stdin().is_terminal() && !io::stdout().is_terminal());
    let mut input = io::stdin().lock().lines();
    let call: Call = serde_json::from_str(&input.next().unwrap().unwrap()).unwrap();
    let client = Client::new(&call.endpoint, &call.token).unwrap();
    println!("GH_READY");
    io::stdout().flush().unwrap();
    assert_eq!(input.next().unwrap().unwrap(), "go");
    let key = call.key.as_deref().unwrap_or("");
    let result = match call.action.as_str() {
        "create" => json!(client.create_workspace_desktop(key).await.unwrap()),
        "claim" => json!(
            client
                .claim_workspace_desktop(call.pool.unwrap(), key)
                .await
                .unwrap()
        ),
        "start" => json!(
            client
                .start_desktop_service(call.sandbox, 1140, key)
                .await
                .unwrap()
                .id
        ),
        "enroll" => json!(client.enroll_workspace_desktop(call.sandbox).await.unwrap()),
        "launch" | "key" | "type" | "click" | "screenshot" => {
            let d = client.workspace_desktop(call.workspace).await.unwrap();
            assert!(d.generation == call.generation && d.sandbox_id == call.sandbox);
            let arg = call.text.as_deref().unwrap_or("");
            match call.action.as_str() {
                "launch" => json!(client.desktop_launch(&d, arg, key).await.unwrap()),
                "key" => json!(client.desktop_key(&d, arg, key).await.unwrap()),
                "type" => json!(client.desktop_type(&d, arg, key).await.unwrap()),
                "click" => {
                    let [x, y] = call.point.unwrap();
                    json!(client.desktop_click(&d, x, y, 1, key).await.unwrap())
                }
                "screenshot" => {
                    let png = client.desktop_screenshot(&d, key).await.unwrap();
                    assert_eq!(&png[16..24], &[0, 0, 4, 0, 0, 0, 3, 0]);
                    json!({"size":[1024,768],"png_bytes":png.len(),"png_sha256":format!("{:x}",Sha256::digest(png))})
                }
                _ => unreachable!(),
            }
        }
        "link" => {
            let w: WorkspaceDesktop = client.workspace_desktop(call.workspace).await.unwrap();
            assert!(w.generation == call.generation && w.sandbox_id == call.sandbox);
            let link = client.desktop_viewer_link(&w).await.unwrap();
            json!({"url": link.as_str()})
        }
        "hibernate" => json!(
            client
                .hibernate_workspace(call.workspace, call.generation)
                .await
                .unwrap()
        ),
        "resume" => json!(
            client
                .resume_workspace(call.workspace, call.generation)
                .await
                .unwrap()
        ),
        "discard" => json!(
            client
                .discard_workspace(call.workspace, call.generation)
                .await
                .unwrap()
        ),
        _ => panic!("unknown desktop contract action"),
    };
    println!("GH_RESULT {result}");
}
