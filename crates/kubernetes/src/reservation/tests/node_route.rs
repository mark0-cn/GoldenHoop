use std::net::{IpAddr, SocketAddr};

use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{node_exec::node_output, *};

mod exit;
pub(super) use exit::{install_bundled_crd, verify as verify_exit};

const DIR: &str = "/run/goldenhoop-fixture-route";
const PORT: u16 = 38463;
const TLS_NAME: &str = "primary.worker.goldenhoop.test";
const MARK: &str = "open('/dev/shm/gh-route-dispatched','ab').write(b'x')";

pub(super) async fn verify(
    binary: &str,
    node: &str,
    name: &str,
    uid: &str,
    scope: &[u8],
    reader: &[u8],
    fixture: &Fixture,
) -> Value {
    let cluster = node.strip_suffix("-control-plane").unwrap();
    assert!(cluster.starts_with("gh-m5-route-"));
    let peer = format!("{cluster}-worker");
    let primary = FixtureNode { node, binary };
    let other = FixtureNode {
        node: &peer,
        binary,
    };
    for endpoint in [&primary, &other] {
        endpoint.run(&["mkdir", "-m", "700", DIR], None).await;
        endpoint.put("scope.json", scope).await;
        endpoint.put("reader.json", reader).await;
    }

    let (nodes_ca, node_issuer) = issuer("fixture node CA");
    let (controllers_ca, controller_issuer) = issuer("fixture controller CA");
    let (untrusted_ca, untrusted_issuer) = issuer("fixture independent CA");
    drop(untrusted_ca);
    let actual = leaf(&node_issuer, TLS_NAME, ExtendedKeyUsagePurpose::ServerAuth);
    let decoy = leaf(&node_issuer, TLS_NAME, ExtendedKeyUsagePurpose::ServerAuth);
    let controller = leaf(
        &controller_issuer,
        "controller.goldenhoop.test",
        ExtendedKeyUsagePurpose::ClientAuth,
    );
    let unregistered = leaf(
        &controller_issuer,
        "unregistered.goldenhoop.test",
        ExtendedKeyUsagePurpose::ClientAuth,
    );
    let untrusted = leaf(
        &untrusted_issuer,
        "untrusted.goldenhoop.test",
        ExtendedKeyUsagePurpose::ClientAuth,
    );
    assert_ne!(actual.pin, decoy.pin);

    primary
        .start(&actual, &controllers_ca, &controller.pin)
        .await;
    other.start(&decoy, &controllers_ca, &controller.pin).await;
    other.put("node-ca.pem", nodes_ca.as_bytes()).await;
    for (label, leaf) in [
        ("authorized", &controller),
        ("unregistered", &unregistered),
        ("untrusted", &untrusted),
    ] {
        other
            .put(&format!("{label}.pem"), leaf.pem.as_bytes())
            .await;
        other
            .put(&format!("{label}.key"), leaf.key.as_bytes())
            .await;
    }

    let primary_addr = address("GH_KIND_NODE_ROUTE_PRIMARY_IP");
    let other_addr = address("GH_KIND_NODE_ROUTE_SECONDARY_IP");
    assert_ne!(primary_addr, other_addr);
    for (label, target, address, pin) in [
        ("valid", node, primary_addr, actual.pin.as_str()),
        ("missing", peer.as_str(), other_addr, decoy.pin.as_str()),
        ("bad-server", node, other_addr, actual.pin.as_str()),
        ("wrong-node", node, other_addr, decoy.pin.as_str()),
    ] {
        let json = serde_json::to_vec(&json!([{
            "node": target,
            "address": address,
            "tlsName": TLS_NAME,
            "certificateSha256": pin,
        }]))
        .unwrap();
        other.put(&format!("{label}.json"), &json).await;
    }

    let request = FixtureRequest {
        runner: &other,
        name,
        uid,
    };
    let nonzero = request
        .exit("4", "import os; assert os.geteuid()==65532; os.write(1,bytes([0,255])); os.write(2,b'routed'); raise SystemExit(7)")
        .await;
    assert_eq!(nonzero["podUid"], uid);
    assert_eq!(nonzero["exitCode"], 7);
    assert_eq!(nonzero["stdoutBase64"], "AP8=");
    assert_eq!(nonzero["stderrBase64"], "cm91dGVk");
    for (routes, certificate, errors) in [
        ("missing", "authorized", &["Placement"][..]),
        ("bad-server", "authorized", &["Connection"]),
        ("wrong-node", "authorized", &["Denied"]),
        ("valid", "unregistered", &["Denied"]),
        ("valid", "untrusted", &["Connection", "Unconfirmed"]),
    ] {
        let result = request.run(routes, certificate, "4", MARK).await;
        refused(result, errors);
    }
    let timeout_script = format!("{MARK}; import time; time.sleep(4)");
    refused(
        request
            .run("valid", "authorized", "1", &timeout_script)
            .await,
        &["Unconfirmed"],
    );
    let after = request
        .exit("4", "import os; data=open('/dev/shm/gh-route-dispatched','rb').read(); assert data==b'x',len(data); os.write(1,data)")
        .await;
    assert_eq!(after["exitCode"], 0);
    assert_eq!(after["stdoutBase64"], "eA==");
    let live = request.inventory(uid).await;
    assert_eq!(live["podUid"], uid);
    assert_eq!(live["node"], node);
    assert_eq!(live["readySandboxes"], 1);
    assert_eq!(live["runningContainers"], 1);
    refused(
        request.observe("wrong-node", "authorized", uid).await,
        &["Denied"],
    );
    refused(
        request.observe("valid", "unregistered", uid).await,
        &["Denied"],
    );
    let mut replacement = fixture.pods.get(name).await.unwrap();
    replacement.metadata = ObjectMeta {
        name: Some(name.into()),
        namespace: replacement.metadata.namespace.take(),
        ..ObjectMeta::default()
    };
    replacement.status = None;
    let spec = replacement.spec.as_mut().unwrap();
    spec.node_name = None;
    spec.scheduling_gates = Some(vec![PodSchedulingGate {
        name: "fixture.goldenhoop.io/hold".into(),
    }]);
    timeout(Duration::from_secs(85), async {
        loop {
            let cr = fixture.allocations.get(name).await.unwrap();
            if let Some(status) = cr.status.filter(|s| s.phase == AllocationPhase::Collected) {
                assert_eq!(status.pod_uid.as_deref(), Some(uid));
                assert_eq!(status.node_name.as_deref(), Some(node));
                assert!(fixture.pods.get_opt(name).await.unwrap().is_none());
                break;
            }
            sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("original Pod API collection not observed");
    let replacement = fixture
        .pods
        .create(&PostParams::default(), &replacement)
        .await
        .unwrap();
    let replacement_uid = replacement.uid().unwrap();
    assert_ne!(replacement_uid, uid);
    refused(
        request
            .observe("valid", "authorized", &replacement_uid)
            .await,
        &["Placement"],
    );
    let after_api_collection = timeout(Duration::from_secs(10), async {
        loop {
            let sample = request.inventory(uid).await;
            assert_eq!(sample["podUid"], uid);
            assert_eq!(sample["node"], node);
            if sample["readySandboxes"] == 0 && sample["runningContainers"] == 0 {
                return sample;
            }
            sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .expect("original native inventory did not settle");
    let untouched = fixture.pods.get(name).await.unwrap();
    assert_eq!(untouched.uid().as_deref(), Some(replacement_uid.as_str()));
    assert!(untouched.spec.unwrap().node_name.is_none());
    fixture
        .pods
        .delete(
            name,
            &DeleteParams {
                grace_period_seconds: Some(0),
                preconditions: Some(Preconditions {
                    uid: Some(replacement_uid),
                    resource_version: None,
                }),
                ..DeleteParams::default()
            },
        )
        .await
        .unwrap();
    timeout(Duration::from_secs(8), async {
        while fixture.pods.get_opt(name).await.unwrap().is_some() {
            sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .expect("inert replacement was not cleaned up");
    primary.stop().await;
    refused(
        request.observe("valid", "authorized", uid).await,
        &["Connection"],
    );
    other.stop().await;

    json!({
        "controller_node": peer, "execution_node": node, "pod_uid": uid,
        "exit": nonzero, "missing_node_mapping_refused":true,
        "same_CA_and_SAN_wrong_node_certificate_refused":true,
        "authenticated_worker_with_other_node_identity_refused":true,
        "same_CA_unregistered_client_refused":true, "foreign_CA_refused":true,
        "timeout_unconfirmed":true, "dispatch_count_after_denials_and_timeout":1,
        "inventory_live": live,
        "inventory_after_api_collection": after_api_collection,
        "inventory_replacement_uid_refused_and_left_unscheduled": true,
        "inventory_wrong_node_and_unregistered_client_refused": true,
        "inventory_unreachable_is_error": true,
        "owned_listeners_and_fixture_credentials_removed": true,
    })
}

fn address(env_var: &str) -> SocketAddr {
    let ip: IpAddr = env::var(env_var).unwrap().parse().unwrap();
    SocketAddr::new(ip, PORT)
}

struct FixtureNode<'a> {
    node: &'a str,
    binary: &'a str,
}

impl FixtureNode<'_> {
    async fn run(&self, args: &[&str], stdin: Option<&[u8]>) -> std::process::Output {
        let output = node_output(self.node, args, stdin).await;
        assert!(
            output.status.success(),
            "trusted node fixture operation failed on {}: {}",
            self.node,
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    async fn put(&self, file: &str, contents: &[u8]) {
        let path = format!("{DIR}/{file}");
        self.run(
            &[
                "sh",
                "-ec",
                "umask 077; set -C; cat > \"$1\"",
                "fixture",
                &path,
            ],
            Some(contents),
        )
        .await;
    }

    async fn start(&self, server: &Leaf, ca: &str, controller_pin: &str) {
        self.put("server.pem", server.pem.as_bytes()).await;
        self.put("server.key", server.key.as_bytes()).await;
        self.put("controller-ca.pem", ca.as_bytes()).await;
        let setup = format!(
            "umask 077; echo \"$$\" > {DIR}/listener.pid; exec \"$@\" > {DIR}/listener.log 2>&1"
        );
        let output = tokio::process::Command::new("docker")
            .args([
                "exec",
                "-d",
                self.node,
                "sh",
                "-ec",
                &setup,
                "fixture",
                self.binary,
            ])
            .args([
                "--scope",
                &format!("{DIR}/scope.json"),
                "--kubeconfig",
                &format!("{DIR}/reader.json"),
            ])
            .args([
                "serve",
                "--node",
                self.node,
                "--listen",
                &format!("0.0.0.0:{PORT}"),
                "--controller-ca",
                &format!("{DIR}/controller-ca.pem"),
                "--controller-certificate-sha256",
                controller_pin,
                "--certificate",
                &format!("{DIR}/server.pem"),
                "--key",
                &format!("{DIR}/server.key"),
            ])
            .output()
            .await
            .unwrap();
        assert!(output.status.success());
        let check = format!(
            "test \"$(readlink /proc/$(cat {DIR}/listener.pid)/exe)\" = \"$1\" && ss -Hltn 'sport = :{PORT}' | grep -q LISTEN"
        );
        let ready = timeout(Duration::from_secs(8), async {
            loop {
                let ready = node_output(
                    self.node,
                    &["sh", "-ec", &check, "fixture", self.binary],
                    None,
                )
                .await;
                if ready.status.success() {
                    break;
                }
                sleep(Duration::from_millis(100)).await;
            }
        })
        .await;
        if ready.is_err() {
            let log = node_output(
                self.node,
                &["tail", "-30", &format!("{DIR}/listener.log")],
                None,
            )
            .await;
            panic!(
                "trusted node listener did not start: {}",
                String::from_utf8_lossy(&log.stdout)
            );
        }
    }

    async fn stop(&self) {
        // The subtree was created empty on this disposable cluster. Check the
        // exact process before signaling it, then verify closed before cleanup.
        let stop = format!(
            "pid=$(cat {DIR}/listener.pid); test \"$(readlink /proc/$pid/exe)\" = \"$1\"; kill -TERM \"$pid\"; i=0; while test -d \"/proc/$pid\"; do i=$((i+1)); test \"$i\" -lt 60; sleep 0.1; done; test -z \"$(ss -Hltn 'sport = :{PORT}')\"; rm -r -- {DIR}; test ! -e {DIR}"
        );
        self.run(&["sh", "-ec", &stop, "fixture", self.binary], None)
            .await;
    }
}

struct FixtureRequest<'a> {
    runner: &'a FixtureNode<'a>,
    name: &'a str,
    uid: &'a str,
}

impl FixtureRequest<'_> {
    async fn request(
        &self,
        action: &str,
        routes: &str,
        identity: &str,
        uid: &str,
        tail: &[&str],
    ) -> std::process::Output {
        let scope = format!("{DIR}/scope.json");
        let reader = format!("{DIR}/reader.json");
        let routes = format!("{DIR}/{routes}.json");
        let ca = format!("{DIR}/node-ca.pem");
        let cert = format!("{DIR}/{identity}.pem");
        let key = format!("{DIR}/{identity}.key");
        let mut args = vec![
            self.runner.binary,
            "--scope",
            &scope,
            "--kubeconfig",
            &reader,
            action,
            "--routes",
            &routes,
            "--node-ca",
            &ca,
            "--certificate",
            &cert,
            "--key",
            &key,
            "--allocation",
            self.name,
            "--pod-uid",
            uid,
        ];
        args.extend_from_slice(tail);
        node_output(self.runner.node, &args, None).await
    }

    async fn run(
        &self,
        routes: &str,
        identity: &str,
        budget: &str,
        script: &str,
    ) -> std::process::Output {
        self.request(
            "exec",
            routes,
            identity,
            self.uid,
            &["--timeout-seconds", budget, "--", "python3", "-c", script],
        )
        .await
    }

    async fn observe(&self, routes: &str, identity: &str, uid: &str) -> std::process::Output {
        self.request("observe", routes, identity, uid, &[]).await
    }

    async fn inventory(&self, uid: &str) -> Value {
        successful(self.observe("valid", "authorized", uid).await)
    }

    async fn exit(&self, budget: &str, script: &str) -> Value {
        successful(self.run("valid", "authorized", budget, script).await)
    }
}

fn successful(output: std::process::Output) -> Value {
    assert!(
        output.status.success(),
        "node route failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn refused(output: std::process::Output, expected: &[&str]) {
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success()
            && output.stdout.is_empty()
            && expected.iter().any(|error| diagnostic.contains(error)),
        "expected {expected:?}, observed {diagnostic}",
    );
}

fn issuer(name: &str) -> (String, Issuer<'static, KeyPair>) {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.distinguished_name.push(DnType::CommonName, name);
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let certificate = params.self_signed(&key).unwrap();
    (certificate.pem(), Issuer::new(params, key))
}

struct Leaf {
    pem: String,
    key: String,
    pin: String,
}

fn leaf(issuer: &Issuer<'_, KeyPair>, name: &str, role: ExtendedKeyUsagePurpose) -> Leaf {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(vec![name.to_owned()]).unwrap();
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.use_authority_key_identifier_extension = true;
    params.extended_key_usages = vec![role];
    let certificate = params.signed_by(&key, issuer).unwrap();
    Leaf {
        pin: hex::encode(Sha256::digest(certificate.der())),
        pem: certificate.pem(),
        key: key.serialize_pem(),
    }
}
