"""Verify the offline wizard in a disposable Ubuntu VM with a private default route."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import ipaddress
import json
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import tempfile
from threading import Barrier
import time
from uuid import UUID, uuid4

from installer_bootstrap_contract import (K3S, NODE_SOCKET, ROOT, cluster_workload, compose, docker_cli, install_keys, k, output,
                                          run, selected_state, stop_cluster, verify_cni, wait_for_cri_collection, workload)


def offline_host():
    assert os.geteuid() == 0
    assert output("systemd-detect-virt", "--vm") in {"kvm", "qemu"}
    assert not ROOT.exists() and not Path(NODE_SOCKET).exists()
    assert not shutil.which("docker") and not shutil.which("runsc") and not shutil.which("k3s")
    default = json.loads(output("ip", "-j", "route", "show", "default"))
    assert len(default) == 1 and ipaddress.ip_address(default[0]["gateway"]).is_private
    for endpoint in [("1.1.1.1", 443), ("8.8.8.8", 443)]:
        try:
            with socket.create_connection(endpoint, timeout=1):
                raise ValueError("offline fixture has Internet routing")
        except OSError:
            pass
    return default[0]["gateway"]


def install(args, route):
    keys = ["S", args.release, *install_keys(route)]
    assert all("\n" not in str(key) for key in keys)
    assert args.dependencies.is_file() and args.release.parent == args.dependencies.parent
    result = subprocess.run(["bash", args.assets / "goldenhoop-install.sh", "--menu-v4", "--lang", "en"],
                            input="".join(f"{key}\n" for key in keys), text=True, timeout=1500)
    assert result.returncode == 0, "offline installation did not finish"


def docker_live(sandbox):
    label = "dev.goldenhoop.sandbox=" + sandbox
    containers = output("docker", "ps", "-q", "--filter", "label=" + label,
                        "--filter", "label=dev.goldenhoop.role=sandbox").splitlines()
    native, = containers
    assert output("docker", "inspect", "-f", "{{.HostConfig.Runtime}}", native) == "runsc"
    return native


def docker_image():
    receipt = json.loads((ROOT / "docker/receipt").read_bytes())
    tags = json.loads(output("docker", "image", "inspect", receipt["workload_image"]))[0]["RepoTags"]
    result, = [tag for tag in tags if re.fullmatch(r"goldenhoop-host-install-agent:[0-9]+-[0-9]+", tag)]
    return result


def prove_docker(args):
    # Invoke the exact release CLI on both supported Ubuntu versions before
    # Docker exists. The menu must work without an ambient token or a network.
    probe = subprocess.run(["bash", args.assets / "goldenhoop-install.sh", "--menu-v4"],
                           input=f"S\n{args.release}\n5\n6\n1\n\n0\n", text=True,
                           capture_output=True, timeout=180, check=True)
    config, = [json.loads(line) for line in probe.stdout.splitlines() if line.startswith('{"mcpServers"')]
    assert config["mcpServers"]["goldenhoop"] == {
        "command":"goldenhoop","args":["--endpoint","http://127.0.0.1:17892","mcp"]}
    route = [1, 1, 0]
    install(args, route)
    instance = json.loads(docker_cli("doctor", "--limit", "1"))["health"]["installation_id"]
    env = hashlib.sha256((ROOT / "docker/.env").read_bytes()).digest()
    def restart():
        install(args, route)
        assert hashlib.sha256((ROOT / "docker/.env").read_bytes()).digest() == env
        assert json.loads(docker_cli("doctor", "--limit", "1"))["health"]["installation_id"] == instance
    sandbox, container = workload(docker_cli, docker_live, restart, "local-gvisor", docker_image(), pids=128)
    assert not output("docker", "ps", "-aq", "--filter", "label=dev.goldenhoop.sandbox=" + sandbox)
    return {"installation": instance, "sandbox": sandbox, "container": container, "runtime": "runsc",
            "write_read_execute": True, "installation_preserved": True, "cleanup": "complete"}


def prove_kube(args, first, second):
    new = [3, 1, first, 1, 0]
    install(args, new)
    invoke = lambda _assets, route: install(args, route)
    managed = cluster_workload(args.assets, first, new, invoke_menu=invoke)
    _, receipt = selected_state(first)
    cni = verify_cni(receipt["cluster"]["cluster_uid"], receipt["agent"])
    config = K3S / "installation-kubeconfig.json"
    existing = [3, 3, config, "default", receipt["node"], receipt["runtime_class"], NODE_SOCKET, 1, "local-path", second, 1, 0]
    install(args, existing)
    joined = cluster_workload(args.assets, second, existing, invoke_menu=invoke)
    assert managed["installation"] != joined["installation"]
    return {"new_k3s": managed, "existing_cluster": joined, "network_policy": cni}


def cluster_session(namespace):
    state, receipt = selected_state(namespace)
    env = {key: value for key, value in os.environ.items() if not key.startswith("GOLDENHOOP_")}
    env["GOLDENHOOP_API_TOKEN"] = Path(receipt["token_file"]).read_text().strip()

    def cli(*args):
        return run(state / "bundle/bin/goldenhoop", "--endpoint", receipt["endpoint"], *args,
                   env=env, timeout=180).stdout

    def live(sandbox):
        pods = json.loads(k("get", "pods", "-n", namespace, "-l", "goldenhoop.io/sandbox=" + sandbox, "-o", "json"))["items"]
        pod, = pods
        assert pod["spec"]["runtimeClassName"] == receipt["runtime_class"]
        uid = pod["metadata"]["uid"]
        rows = json.loads(output(K3S / "crictl", "pods", "--namespace", namespace, "-o", "json"))["items"]
        physical, = [row["id"] for row in rows if row["metadata"]["uid"] == uid]
        facts = json.loads(output(K3S / "crictl", "inspectp", physical))
        assert facts["info"]["runtimeType"] == "io.containerd.runsc.v1"
        return uid

    pid_limit = json.loads((state / "worker.json").read_bytes())["podPidLimit"]
    return cli, live, receipt, pid_limit


def simultaneous(args, namespace):
    install(args, [4, 1, 1, namespace, 1, 0])
    cluster_cli, cluster_live, cluster, pid_limit = cluster_session(namespace)
    local = json.loads(docker_cli("doctor", "--limit", "1"))["health"]["installation_id"]
    assert local != cluster["installation_id"]
    nonce = uuid4().hex
    gate = Barrier(2, timeout=90)

    def talk(cli, live, profile, image, pids):
        sandbox = None
        data = (nonce + ":" + profile + "\n").encode()
        try:
            sandbox = str(UUID(json.loads(cli("create", "--profile", profile, "--image", image,
                              "--ttl", "300", "--pids", str(pids), "--memory-bytes", str(384 * 1024**2),
                              "--cpu-millis", "250", "--idempotency-key", str(uuid4())))["sandbox"]["id"]))
            identity = live(sandbox)
            with tempfile.TemporaryDirectory(prefix="gh-online-pair-") as temp:
                sent, received = Path(temp) / "sent", Path(temp) / "received"
                sent.write_bytes(data)
                cli("file-put", sandbox, str(sent), "proof.txt")
                start = time.monotonic_ns()
                gate.wait()
                assert cli("exec", sandbox, "--", "/bin/cat", "/workspace/proof.txt") == data
                cli("file-get", sandbox, "proof.txt", str(received))
                assert received.read_bytes() == data
                gate.wait()
                end = time.monotonic_ns()
        except BaseException:
            gate.abort()
            raise
        finally:
            if sandbox:
                cli("delete", sandbox)
        record = json.loads(cli("get", sandbox))
        assert (record["id"], record["state"], record["cleanup"]) == (sandbox, "terminated", "complete")
        return {"sandbox": sandbox, "native": identity, "runtime": profile, "start_ns": start, "end_ns": end,
                "workload": "passed", "cleanup": "complete"}

    with ThreadPoolExecutor(max_workers=2) as pool:
        host = pool.submit(talk, docker_cli, docker_live, "local-gvisor", docker_image(), 128)
        kube = pool.submit(talk, cluster_cli, cluster_live, "kubernetes-gvisor", cluster["agent"], pid_limit)
        a, b = host.result(), kube.result()
    assert max(a["start_ns"], b["start_ns"]) < min(a["end_ns"], b["end_ns"])
    assert not output("docker", "ps", "-aq", "--filter", "label=dev.goldenhoop.sandbox=" + a["sandbox"])
    assert not json.loads(k("get", "pods", "-n", namespace, "-l", "goldenhoop.io/sandbox=" + b["sandbox"], "-o", "json"))["items"]
    wait_for_cri_collection(namespace, b["native"])
    return {"local_installation": local, "cluster_installation": cluster["installation_id"],
            "local": a, "cluster": b, "verified_overlap": True}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("mode", choices=("docker", "k3s", "both"))
    p.add_argument("assets", type=Path)
    p.add_argument("release", type=Path)
    p.add_argument("dependencies", type=Path)
    p.add_argument("sha256")
    args = p.parse_args()
    suffix = uuid4().hex[:8]
    namespaces = ["gh-offline-" + suffix, "gh-attached-" + suffix] if args.mode != "docker" else []
    report = {"mode": args.mode, "result": "failed", "archive_sha256": args.sha256,
              "automatic_dependency_selection": True}
    try:
        report["private_gateway"] = offline_host()
        report["cold_and_offline"] = True
        if args.mode == "docker":
            report.update(prove_docker(args))
        elif args.mode == "k3s":
            report.update(prove_kube(args, *namespaces))
        else:
            report.update(simultaneous(args, namespaces[0]))
        report["result"] = "passed"
    except Exception as error:
        report["failure_type"] = type(error).__name__
        if isinstance(error, subprocess.CalledProcessError) and error.stderr:
            err = error.stderr.decode(errors="replace") if isinstance(error.stderr, bytes) else error.stderr
            hidden = ("password", "token", "credential", "secret", "authorization", "postgres://", "postgresql://")
            print("Guest command output:", [x[:375] for x in err.splitlines()[-10:]
                                            if not any(k in x.lower() for k in hidden)], flush=True)
        raise
    finally:
        try:
            if (ROOT / "docker/receipt").is_file():
                compose("down", "--volumes")
            if namespaces:
                stop_cluster(namespaces)
        except Exception as cleanup_error:
            report["result"] = "failed"
            report["fixture_cleanup_failure"] = type(cleanup_error).__name__
            raise
        finally:
            result = json.dumps(report, separators=(",", ":"))
            Path("/var/log/goldenhoop-offline-fixture.json").write_text(result + "\n", encoding="utf-8")
            print("GOLDENHOOP_OFFLINE_RESULT " + result, flush=True)


if __name__ == "__main__":
    main()
