"""Drive the release menu in the real, uniquely named installed gVisor fixture."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from uuid import UUID


def run(*args, exact=False, **kwargs):
    output = subprocess.run(args, check=True, capture_output=True, text=not exact, timeout=kwargs.pop("timeout", 90),
                            **kwargs).stdout
    return output if exact else output.strip()


def sudo(*args, **kwargs):
    return run("sudo", "-n", *args, **kwargs)


def compose(*args, **kwargs):
    # .env contains the generated bootstrap secret. Keep it inside the managed project.
    return sudo("bash", "-ec", 'cd /var/lib/goldenhoop-installer/docker; exec docker compose -p goldenhoop-managed '
                '--env-file .env -f compose.yaml "$@"', "project", *args, **kwargs)


def live():
    api = compose("ps", "-q", "api")
    assert re.fullmatch(r"[0-9a-f]{64}", api)
    started = json.loads(run("docker", "inspect", "--format", "{{json .State}}", api))
    assert started["Running"] is True and not started["Restarting"]
    profiles = json.loads(compose("exec", "-T", "api", "goldenhoop", "profiles"))
    assert any(row["id"] == "local-gvisor" and row["availability"] == "available" for row in profiles)
    health = json.loads(compose("exec", "-T", "api", "goldenhoop", "doctor", "--limit", "1"))["health"]
    assert health["worker_ready"] is True
    return {"container_id": api, "started_at": started["StartedAt"], "installation_id": str(UUID(health["installation_id"]))}


def menu(a):
    assert re.fullmatch(r"kind-gh-m5-res-pg-[0-9a-f]{12}", a.context)
    config = a.kubeconfig.resolve(strict=True)
    scope = a.scope.resolve(strict=True)
    assert scope.is_relative_to(config.parent) and a.output.parent.resolve(strict=True).is_relative_to(config.parent)
    spec = json.loads(scope.read_bytes())
    assert spec["namespace"] == a.namespace and not a.output.exists()
    entry = Path(os.environ["INSTALLER_ENTRY"]).resolve(strict=True)
    archives = list(entry.parent.glob("goldenhoop-offline-linux-amd64-*.tar.gz"))
    assert len(archives) == 1
    observation = Path(os.environ["INSTALLER_OBSERVATION"])
    assert not observation.exists()
    # Cannot reuse an ambient service or plan. Capture intent before a partially
    # successful install so the job's always-cleanup can dispose of its own project.
    sudo("test", "!", "-e", "/var/lib/goldenhoop-installer/docker")
    assert not run("docker", "ps", "-aq", "--filter", "label=com.docker.compose.project=goldenhoop-managed")
    assert not run("docker", "volume", "ls", "-q", "--filter", "label=com.docker.compose.project=goldenhoop-managed")
    intent = observation.with_suffix(".intent")
    with intent.open("x") as f:
        f.write(a.context)
    line = sudo("bash", "-ec", "shopt -s nullglob; for f in /var/lib/goldenhoop-installer/cluster-plans/plan.????????/cluster/receipt.json; do echo \"$f\"; done")
    before = set(line.splitlines())
    # The overlap fixture exercises the retained, prepared scope path.
    from release_installer import combined_menu_path
    route = combined_menu_path(entry.read_bytes())
    current = entry.read_bytes().splitlines()[1] == b"# installer-menu-contract: 4"
    keys = ["S" if current else 4, archives[0], *route, config, a.context, a.namespace, scope, 1, 0]
    assert all("\n" not in str(k) for k in keys)
    command = ["sudo", "-n", "bash", str(entry)]
    if current:
        command.append("--menu-v4")
    subprocess.run(command, input="".join(f"{k}\n" for k in keys),
                   text=True, check=True, timeout=500)
    after = set(sudo("bash", "-ec", "for f in /var/lib/goldenhoop-installer/cluster-plans/plan.????????/cluster/receipt.json; do test -f \"$f\" && echo \"$f\"; done").splitlines())
    assert len(after - before) == 1
    folder = Path((after - before).pop()).parent
    a.output.mkdir(mode=0o700)
    for name in ("plan.json", "manifest.json", "receipt.json"):
        (a.output / name).write_text(sudo("cat", str(folder / name)), encoding="utf-8")
    receipt = json.loads((a.output / "receipt.json").read_bytes())
    assert receipt["namespace_uid"] == spec["namespaceUid"] and receipt["installation_id"] == spec["installationId"]
    original = live()
    observation.write_text(json.dumps({"menu":route, "local_before":original,
        "cluster_installation":receipt["installation_id"], "namespace_uid":receipt["namespace_uid"],
        "plan_sha256":receipt["plan_sha256"]}), encoding="utf-8")


def local_work(record, checkpoint):
    original = live()
    assert original == record["local_before"] and original["installation_id"] != checkpoint["cluster_installation"]
    assert checkpoint["cluster_installation"] == record["cluster_installation"] and checkpoint["namespace_uid"] == record["namespace_uid"]
    nonce = str(UUID(checkpoint["nonce"]))
    def api(*args):
        return compose("exec", "-T", "api", "goldenhoop", *args)
    image_id = sudo("jq", "-er", ".workload_image", "/var/lib/goldenhoop-installer/docker/receipt")
    assert re.fullmatch(r"sha256:[0-9a-f]{64}", image_id)
    image = json.loads(run("docker", "image", "inspect", image_id))[0]
    tags = [t for t in image["RepoTags"] if re.fullmatch(r"goldenhoop-host-install-agent:[0-9]+-[0-9]+", t)]
    assert len(tags) == 1 and image["Id"] == image_id
    tag = tags[0]
    # The original cluster supervisor issued this nonce after collecting its sandbox and is waiting for our receipt.
    sandbox = str(UUID(json.loads(api("create", "--profile", "local-gvisor", "--image", tag, "--ttl", "300"))["sandbox"]["id"]))
    try:
        ids = run("docker", "ps", "-q", "--filter", "label=dev.goldenhoop.sandbox=" + sandbox,
                  "--filter", "label=dev.goldenhoop.role=sandbox").splitlines()
        assert len(ids) == 1 and run("docker", "inspect", "-f", "{{.HostConfig.Runtime}}", ids[0]) == "runsc"
        output = "coexist-ok " + nonce
        assert compose("exec", "-T", "api", "goldenhoop", "exec", sandbox, "--", "/bin/echo", "coexist-ok", nonce,
                       exact=True) == (output + "\n").encode("ascii")
    finally:
        api("delete", sandbox)
    result = json.loads(api("get", sandbox))
    assert (result["state"], result["cleanup"]) == ("terminated", "complete")
    assert not run("docker", "ps", "-aq", "--filter", "label=dev.goldenhoop.sandbox=" + sandbox)
    assert live() == original
    return {"checkpoint": checkpoint, "local_instance": original, "sandbox_id": sandbox, "runtime": "runsc",
            "output": output, "cleanup": "complete"}


def digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":")).encode("ascii")).hexdigest()


def exchange(proc, record, work):
    """A successful process exit alone cannot certify that both services were available together."""
    checkpoint = json.loads(proc.stdout.readline(4096))
    during = work(record, checkpoint)
    sha = digest(during)
    raw, _ = proc.communicate(json.dumps({"nonce": checkpoint["nonce"], "sha256": sha}) + "\n", timeout=110)
    assert proc.returncode == 0
    receipt = json.loads(raw)
    assert receipt["overlap"] == {"checkpoint": checkpoint, "local_receipt_sha256": sha, "ready_after_local_cleanup": True}
    return during, receipt


def overlap(node):
    context = os.environ["GH_KIND_FIXTURE_CONTEXT"]
    assert re.fullmatch(r"kind-gh-m5-res-pg-[0-9a-f]{12}", context) and node == context[5:] + "-control-plane"
    assert run("docker", "inspect", "--format", '{{index .Config.Labels "io.x-k8s.kind.cluster"}}', node) == context[5:]
    observation = Path(os.environ["INSTALLER_OBSERVATION"])
    record = json.loads(observation.read_bytes())
    with subprocess.Popen(["docker", "exec", "-i", node, "python3", "-I",
                           "/run/goldenhoop-gateway-contract/service-test.py", "--overlap"],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as proc:
        try:
            during, receipt = exchange(proc, record, local_work)
            observation.write_text(json.dumps({**record, "during": during}), encoding="utf-8")
            print(json.dumps(receipt), flush=True)
        finally:
            # Closing stdin on a failed local probe wakes the node so it can stop its own supervisor.
            if proc.stdin and not proc.stdin.closed:
                proc.stdin.close()
            if proc.poll() is None:
                try:
                    proc.wait(timeout=55)
                except subprocess.TimeoutExpired:
                    proc.kill()


def finish(observation):
    record = json.loads(observation.read_bytes())
    final = live()
    during = record["during"]
    assert record["local_before"] == during["local_instance"] == final, "local service changed during cluster workloads"
    return {**record, "local_after": final, "local_sandbox_id": during["sandbox_id"], "local_command": "coexist-ok",
            "local_cleanup": during["cleanup"]}


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--overlap-node":
        overlap(sys.argv[2])
        sys.exit(0)
    p = argparse.ArgumentParser(description=__doc__)
    for key in ("scope", "output", "kubeconfig"):
        p.add_argument("--" + key, required=True, type=Path)
    for key in ("context", "namespace"):
        p.add_argument("--" + key, required=True)
    menu(p.parse_args())
