"""Linux hardware fixture for the Rust Firecracker worker and Kubernetes scheduler."""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
from uuid import uuid4

from firecracker_manager_fixture import Manager
from kubernetes_cri import inspect_pin
from postgres_metadata_contract import PostgresFixture

NODE_IMAGE = "kindest/node:v1.36.4@sha256:099e049362a1526b2db71494e1947aae99bd16290d7c895f2b7ea312e3cbfaed"
TEST = "node_vm::native::tests::real_kind_firecracker_node_boot"
POSTGRES_TEST = "node_vm::native::tests::real_postgres_serializes_create_and_stop"


def run(argv, *, timeout=20, env=None):
    proc = subprocess.run(argv, timeout=timeout, env=env, capture_output=True, text=True)
    if proc.returncode:
        raise RuntimeError(f"{argv[0]} failed ({proc.returncode}): {proc.stdout[-3600:]}\n{proc.stderr[-3000:]}")
    return proc.stdout.strip()


def private_file(path, value):
    fd = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as out:
        out.write(value)


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def suite(binary, boot, fixture, kind, test_binary, source, public=None, bundle=None):
    assert run(["git", "rev-parse", "HEAD"]) == source
    cluster = "gh-m5-vm-" + uuid4().hex[:12]
    label = f"dev.goldenhoop.fixture={cluster}"
    env = {**os.environ, "KIND_EXPERIMENTAL_DOCKER_NETWORK": cluster}
    kubeconfig = fixture / "node-worker.kubeconfig"
    kind_config = fixture / "kind.yaml"
    config = fixture / "node-worker.json"
    credential = fixture / "node-worker-postgres"
    cfg = {"installation_id": str(uuid4()), "data_root": str(fixture / "n"),
           "artifacts": boot, "image": "sha256:" + boot["rootfs"]["sha256"],
           "supervisor": {"path": str(binary), "sha256": digest(binary), "size": binary.stat().st_size},
           "max_resources": {"cpu_millis": 1000, "memory_bytes": 384 * 1024**2, "pids": 128},
           "capacity": {"cpu_millis": 2000, "memory_bytes": 2 * 1024**3, "max_vms": 2},
           "max_ttl_seconds": 480 if public else 240}
    private_file(kind_config, "kind: Cluster\napiVersion: kind.x-k8s.io/v1alpha4\nnodes:\n"
                              "- role: control-plane\n- role: worker\n")
    manager = None
    pg = PostgresFixture()
    gateway = None
    record = {"sourceCommit": source, "result": "failed", "cleanup": "unknown", "cluster": cluster,
              "nodeImage": NODE_IMAGE}
    if public:
        control_binary, node_binary = public
        record.update(apiBinarySha256=digest(control_binary), nodeBinarySha256=digest(node_binary))
    else:
        record["testBinarySha256"] = digest(test_binary)
    owned_network = None
    create_attempted = False
    volumes = set()

    def nodes():
        return run(["docker", "ps", "-aq", "--filter", f"label=io.x-k8s.kind.cluster={cluster}"]).splitlines()

    def remember_volumes():
        members = nodes()
        if members:
            inspected = json.loads(run(["docker", "inspect", *members]))
            assert all(item["Config"]["Labels"]["io.x-k8s.kind.cluster"] == cluster for item in inspected)
            volumes.update(mount["Name"] for node in inspected for mount in node["Mounts"]
                           if mount["Type"] == "volume")

    def verified_holder(node):
        command = ["docker", "exec", node]
        images = json.loads(run([*command, "crictl", "images", "-o", "json"]))["images"]
        (tag,) = [tag for image in images for tag in image.get("repoTags", [])
                  if re.fullmatch(r"registry\.k8s\.io/pause:[0-9.]+", tag)]
        ctr = [*command, "ctr", "--namespace", "k8s.io", "images"]
        (target,) = [fields[2] for line in run([*ctr, "list"]).splitlines()
                     if (fields := line.split()) and fields[0] == tag]
        assert re.fullmatch(r"sha256:[0-9a-f]{64}", target)
        pin = "registry.k8s.io/pause@" + target
        assert run([*ctr, "tag", tag, pin]) == pin
        observed = inspect_pin(lambda *args: run([*command, *args]), pin)
        expected = json.loads(run([*command, "crictl", "inspecti", tag]))["status"]
        assert observed["id"] == expected["id"], (observed["id"], expected["id"])
        return pin

    def redact(message):
        secrets = [pg.password, pg.admin]
        if gateway:
            secrets.append(gateway.token)
            if gateway.artifact_fixture:
                secrets.extend([gateway.artifact_fixture.access, gateway.artifact_fixture.secret])
        for secret in secrets:
            message = message.replace(secret, "[redacted]")
        return message

    try:
        assert not nodes()
        owned_network = run(["docker", "network", "create", "--label", label, cluster])
        assert re.fullmatch(r"[0-9a-f]{64}", owned_network)
        create_attempted = True
        run([str(kind), "create", "cluster", "--name", cluster, "--image", NODE_IMAGE,
             "--config", str(kind_config), "--kubeconfig", str(kubeconfig), "--wait", "95s"],
            timeout=180, env=env)
        assert len(nodes()) == 2
        remember_volumes()
        node = cluster + "-worker"
        holder = verified_holder(node)
        record["holderImage"] = holder
        if public:
            from kubernetes_firecracker_gateway import FirecrackerGateway
            gateway = FirecrackerGateway(control_binary, fixture, bundle=bundle)
            pg = gateway.pg
            gateway.prepare()
            cfg["installation_id"] = gateway.installation
        else:
            pg.start()
            pg.query("CREATE DATABASE goldenhoop_fixture OWNER gh_control", "postgres", "postgres")
            private_file(credential, pg.url.replace("/gh_control?", "/goldenhoop_fixture?"))
            test_env = {**env, "GH_VM_FIXTURE_CONTEXT": "kind-" + cluster,
                        "GH_VM_FIXTURE_KUBECONFIG": str(kubeconfig), "GH_VM_FIXTURE_HOLDER_IMAGE": holder,
                        "GH_VM_FIXTURE_NATIVE_CONFIG": str(config), "GH_VM_FIXTURE_DATABASE_FILE": str(credential)}
            postgres_out = run([str(test_binary), "--exact", POSTGRES_TEST, "--ignored", "--nocapture"],
                               timeout=40, env=test_env)
            (serialized,) = [json.loads(line.removeprefix("FIRECRACKER_POSTGRES_EVIDENCE "))
                             for line in postgres_out.splitlines() if line.startswith("FIRECRACKER_POSTGRES_EVIDENCE ")]
            record["postgresJournal"] = serialized
        private_file(config, json.dumps(cfg))
        manager = Manager(binary, config, cfg)
        manager.start()
        if gateway:
            context = "kind-" + cluster
            def k(*argv):
                return run(["kubectl", "--kubeconfig", str(kubeconfig), "--context", context, *argv])
            gateway.connect_node(k, run, node, node_binary, config, cfg, holder, kubeconfig, context)
            if bundle:
                assert gateway.applied_journal_sha256 == bundle.file_hashes["sql/node-vm-journal-v1.sql"]
                assert record["apiBinarySha256"] == bundle.file_hashes["bin/goldenhoopd"]
                assert record["nodeBinarySha256"] == bundle.file_hashes["bin/goldenhoop-kube-firecracker-node"]
                record["bundleInstallation"] = gateway.bundle_installation
                record["appliedJournalSha256"] = gateway.applied_journal_sha256
            record["gateway"] = gateway.verify(k, run, node, cfg, manager)
        else:
            out = run([str(test_binary), "--exact", TEST, "--ignored", "--nocapture"], timeout=420, env=test_env)
            (data,) = [json.loads(line.removeprefix("FIRECRACKER_NODE_EVIDENCE ")) for line in out.splitlines()
                       if line.startswith("FIRECRACKER_NODE_EVIDENCE ")]
            record["node"] = data
        record["result"] = "passed"
    except Exception as error:
        import traceback
        record["error"] = redact(traceback.format_exc(limit=6)[-4600:]) if public else redact(str(error))
        if gateway:
            record["gatewayLogs"] = {path.name: redact(path.read_text(encoding="utf-8", errors="replace")[-4000:])
                                     for path in gateway.root.glob("*.log")}
    finally:
        cleanup_errors = []
        if gateway:
            for child in ("worker", "api", "node"):
                try:
                    gateway.stop(child)
                except Exception as error:
                    cleanup_errors.append(redact(str(error)))
        try:
            native = Path(cfg["data_root"])
            def current_records():
                return [json.loads(path.read_bytes()) for path in (native / "records").glob("*.json")]
            original = current_records()
            stop_warning = manager.close() if manager else None
            if stop_warning:
                record["nativeManagerStopWarning"] = redact(stop_warning)
            if native.exists():
                assert manager is not None
                assert not list((native / "vm").iterdir())
                current = current_records()
                assert all(item["phase"] == "collected" for item in current)
                for item in [*original, *current]:
                    observation = manager.observe(item)
                    assert not any(observation["paths"].values()), observation
                    assert all(not actor.get("identity_start_matches", actor["present"])
                               for actor in observation["processes"].values()), observation
            record["native_manager_collected"] = True
        except Exception as error:
            cleanup_errors.append(redact(str(error)))
            if manager:
                record["manager"] = manager.diagnostics()
        try:
            if gateway:
                gateway.close_backends()
                record["artifactBackendAbsent"] = True
            else:
                pg.clean()
            assert not run(["docker", "ps", "-aq", "--filter", f"name=^/{pg.name}$"])
            record["postgresAbsent"] = True
        except Exception as error:
            cleanup_errors.append(redact(str(error)))
        if create_attempted:
            try:
                remember_volumes()
                run([str(kind), "delete", "cluster", "--name", cluster, "--kubeconfig", str(kubeconfig)],
                    timeout=90, env=env)
                assert not nodes()
                live = set(run(["docker", "volume", "ls", "-q"]).splitlines())
                assert not volumes.intersection(live)
                record.update(nodeContainersAbsent=True, nodeVolumesAbsent=True)
            except Exception as error:
                cleanup_errors.append(redact(str(error)))
        if owned_network:
            try:
                actual = json.loads(run(["docker", "network", "inspect", owned_network]))[0]
                assert actual["Name"] == cluster and actual["Labels"]["dev.goldenhoop.fixture"] == cluster
                run(["docker", "network", "rm", owned_network])
                assert not run(["docker", "network", "ls", "-q", "--filter", f"id={owned_network}"])
                record["networkAbsent"] = True
            except Exception as error:
                cleanup_errors.append(redact(str(error)))
        if cleanup_errors:
            record.update(result="failed", cleanup_errors=cleanup_errors)
        else:
            record["cleanup"] = "complete"
    return record
