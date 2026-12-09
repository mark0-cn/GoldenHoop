"""Drive the release menu in the real, uniquely named installed gVisor fixture."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
from uuid import UUID


def run(*args, **kwargs):
    return subprocess.run(args, check=True, capture_output=True, text=True, timeout=kwargs.pop("timeout", 90),
                          **kwargs).stdout.strip()


def sudo(*args):
    return run("sudo", "-n", *args)


def compose(*args):
    # .env contains the generated bootstrap secret. Keep it inside the managed project.
    return sudo("bash", "-ec", 'cd /var/lib/goldenhoop-installer/docker; exec docker compose -p goldenhoop-managed '
                '--env-file .env -f compose.yaml "$@"', "project", *args)


def live():
    api = compose("ps", "-q", "api")
    assert re.fullmatch(r"[0-9a-f]{64}", api)
    started = json.loads(run("docker", "inspect", "--format", "{{json .State}}", api))
    assert started["Running"] is True and not started["Restarting"]
    profiles = json.loads(compose("exec", "-T", "api", "goldenhoop", "profiles"))
    assert any(row["id"] == "local-gvisor" and row["availability"] == "available" for row in profiles)
    return {"container_id": api, "started_at": started["StartedAt"]}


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
    keys = [4, archives[0], 3, 5, 1, 1, 1, config, a.context, a.namespace, scope, 1, 0]
    assert all("\n" not in str(k) for k in keys)
    subprocess.run(["sudo", "-n", "bash", str(entry)], input="".join(f"{k}\n" for k in keys),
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
    observation.write_text(json.dumps({"menu":[3, 5, 1, 1, 1], "local_before":original,
        "cluster_installation":receipt["installation_id"], "namespace_uid":receipt["namespace_uid"],
        "plan_sha256":receipt["plan_sha256"]}), encoding="utf-8")


def finish(observation):
    record = json.loads(observation.read_bytes())
    assert record["local_before"] == live(), "local service changed during cluster workloads"
    def api(*args):
        return compose("exec", "-T", "api", "goldenhoop", *args)
    image_id = sudo("jq", "-er", ".workload_image", "/var/lib/goldenhoop-installer/docker/receipt")
    assert re.fullmatch(r"sha256:[0-9a-f]{64}", image_id)
    image = json.loads(run("docker", "image", "inspect", image_id))[0]
    tags = [t for t in image["RepoTags"] if re.fullmatch(r"goldenhoop-host-install-agent:[0-9]+-[0-9]+", t)]
    assert len(tags) == 1 and image["Id"] == image_id
    tag = tags[0]
    # The local runtime must still serve real work after cluster workloads completed.
    sandbox = str(UUID(json.loads(api("create", "--profile", "local-gvisor", "--image", tag, "--ttl", "300"))["sandbox"]["id"]))
    try:
        ids = run("docker", "ps", "-q", "--filter", "label=dev.goldenhoop.sandbox=" + sandbox,
                  "--filter", "label=dev.goldenhoop.role=sandbox").splitlines()
        assert len(ids) == 1 and run("docker", "inspect", "-f", "{{.HostConfig.Runtime}}", ids[0]) == "runsc"
        assert api("exec", sandbox, "--", "/bin/echo", "coexist-ok") == "coexist-ok"
    finally:
        api("delete", sandbox)
    result = json.loads(api("get", sandbox))
    assert (result["state"], result["cleanup"]) == ("terminated", "complete")
    assert not run("docker", "ps", "-aq", "--filter", "label=dev.goldenhoop.sandbox=" + sandbox)
    return {**record, "local_after":live(), "local_sandbox_id":sandbox, "local_command":"coexist-ok",
            "local_cleanup":"complete"}


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    for key in ("scope", "output", "kubeconfig"):
        p.add_argument("--" + key, required=True, type=Path)
    for key in ("context", "namespace"):
        p.add_argument("--" + key, required=True)
    menu(p.parse_args())
