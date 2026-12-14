use super::*;

const URL: &str = "/run/goldenhoop-gateway-contract/public-postgres-url";
const PAYLOAD: &str = "goldenhoop kubernetes postgres fixture";

pub(super) fn enabled() -> bool {
    match env::var("GH_KIND_GATEWAY_METADATA").as_deref() {
        Ok("postgres") => true,
        Ok("sqlite") | Err(env::VarError::NotPresent) => false,
        _ => panic!("expected a sqlite or postgres gateway fixture"),
    }
}

pub(super) fn options() -> (&'static str, &'static str) {
    if enabled() {
        ("--postgres-url-file", URL)
    } else {
        ("--database", STORE)
    }
}

async fn owned_database(node: &FixtureNode<'_>) -> String {
    let cluster = node.node.strip_suffix("-control-plane").unwrap();
    assert!(cluster.starts_with("gh-m5-res-pg-"));
    assert!(
        cluster
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    );
    let name = format!("{cluster}-postgres");
    let postgres = tokio::process::Command::new("docker")
        .args([
            "inspect",
            "--format",
            r#"{{index .Config.Labels "dev.goldenhoop.test-postgres"}}"#,
            &name,
        ])
        .output()
        .await
        .unwrap();
    assert!(postgres.status.success());
    assert_eq!(String::from_utf8_lossy(&postgres.stdout).trim(), name);
    name
}

// The worker keeps the two-integer session lock throughout this fault. Its
// one-integer transaction lock, shared with audit writers, must be available.
pub(super) async fn paused_between_writes(node: &FixtureNode<'_>) -> bool {
    let name = owned_database(node).await;
    let check = tokio::process::Command::new("docker")
        .args([
            "exec", &name, "psql", "-XqAt", "-v", "ON_ERROR_STOP=1",
            "-U", "gh_control", "-d", "gh_control", "-c",
            "SELECT CASE WHEN count(*) = 1
                AND bool_and(a.state='idle' AND a.xact_start IS NULL)
                THEN pg_catalog.pg_try_advisory_xact_lock(5136429404453076993::bigint)
                ELSE false END
             FROM pg_catalog.pg_locks l JOIN pg_catalog.pg_stat_activity a USING (pid)
             WHERE l.locktype='advisory' AND l.classid=1195923275::oid AND l.objid=1
               AND l.objsubid=2 AND l.mode='ExclusiveLock' AND l.granted
               AND l.database=(SELECT oid FROM pg_catalog.pg_database WHERE datname=current_database())",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        check.status.success(),
        "could not inspect the original PostgreSQL worker"
    );
    match check.stdout.as_slice() {
        b"t\n" => true,
        b"f\n" => false,
        _ => panic!("unexpected PostgreSQL advisory lock observation"),
    }
}

pub(super) async fn stop_session(node: &FixtureNode<'_>, executable: &str, expected_pid: &str) {
    let name = owned_database(node).await;
    let pid_file = format!("{ROOT}/gateway-worker.pid");
    node.run(
        &[
            "sh",
            "-ec",
            r#"pid=$(cat "$1"); test "$pid" = "$2"; test "$(readlink /proc/$pid/exe)" = "$3""#,
            "fixture",
            &pid_file,
            expected_pid,
            executable,
        ],
        None,
    )
    .await;
    let cut = tokio::process::Command::new("docker")
        .args([
            "exec", &name, "psql", "-XqAt", "-v", "ON_ERROR_STOP=1",
            "-U", "gh_control", "-d", "gh_control", "-c",
            "WITH owner AS MATERIALIZED (
                SELECT pid FROM pg_catalog.pg_locks
                WHERE locktype='advisory' AND classid=1195923275::oid AND objid=1
                AND objsubid=2 AND mode='ExclusiveLock' AND granted
                AND database=(SELECT oid FROM pg_catalog.pg_database WHERE datname=current_database())
            ) SELECT CASE WHEN (SELECT count(*) FROM owner)=1
                THEN pg_catalog.pg_terminate_backend((SELECT pid FROM owner),5000)
                ELSE false END",
        ])
        .output()
        .await
        .unwrap();
    assert!(cut.status.success());
    assert_eq!(String::from_utf8_lossy(&cut.stdout).trim(), "t");
    node.run(
        &[
            "sh",
            "-ec",
            r#"pid=$(cat "$1"); test "$pid" = "$2"; i=0
while test -d "/proc/$pid"; do i=$((i+1)); test "$i" -lt 160; sleep 0.1; done
grep -Fq 'PostgreSQL worker session lost' "$3"
rm -- "$1""#,
            "fixture",
            &pid_file,
            expected_pid,
            &format!("{ROOT}/gateway-worker.log"),
        ],
        None,
    )
    .await;
}

pub(super) async fn capture(api: &Gateway<'_>, sandbox: &str) -> String {
    let path = "postgres-fixture.txt";
    assert_eq!(
        api.request(
            "PUT",
            &format!("{sandbox}/files"),
            "",
            Some(json!({"path":path, "data_base64":STANDARD.encode(PAYLOAD)})),
            true,
        )
        .await
        .0,
        204
    );
    let captured = api
        .json(
            "POST",
            &format!("{sandbox}/artifacts"),
            202,
            Some(json!({"path":path})),
        )
        .await;
    api.wait_field(
        &format!(
            "/v1/operations/{}",
            captured["operation"]["id"].as_str().unwrap()
        ),
        "state",
        "succeeded",
        25,
    )
    .await;
    captured["artifact"]["id"].as_str().unwrap().to_owned()
}

pub(super) async fn verify_and_collect(api: &Gateway<'_>, artifact: &str) {
    let path = format!("/v1/artifacts/{artifact}");
    let (status, value) = api
        .request("GET", &format!("{path}/content"), "", None, true)
        .await;
    assert_eq!(status, 200);
    assert_eq!(value, PAYLOAD);
    let deletion = api.json("DELETE", &path, 202, None).await;
    api.wait_field(
        &format!("/v1/operations/{}", deletion["id"].as_str().unwrap()),
        "state",
        "succeeded",
        25,
    )
    .await;
    assert_eq!(api.get(&path).await["cleanup"], "complete");
}

pub(super) async fn no_sqlite(node: &FixtureNode<'_>) {
    for path in [STORE, &format!("{PUBLIC_ROOT}/state")] {
        node.run(&["test", "!", "-e", path], None).await;
    }
}
