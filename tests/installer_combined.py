"""Exercise the two local runtimes of the same installed API and worker."""
import json
from pathlib import Path
import subprocess
from uuid import UUID


def run(*args, **kw):
    return subprocess.run(args, check=True, **kw)


def check(entry, offline, version):
    cmd = Path("/usr/local/bin/goldenhoop-desktop")
    if cmd.exists() or Path("/etc/goldenhoop-desktop").exists():
        raise ValueError("combined contract requires a fresh runner")
    try:
        run("sudo", "-n", "bash", entry, input=f"4\n{offline}\n3\n2\n1\n0\n", text=True, timeout=1200)
        run("sudo", "-n", cmd, "doctor", timeout=90)
        run("sudo", "-n", cmd, "smoke", timeout=240)
        instance = str(UUID(run("sudo", "-n", "cat", "/etc/goldenhoop-desktop/installation-id",
                                capture_output=True, text=True).stdout.strip()))
        cli = Path("/opt/goldenhoop-desktop") / version / "bin/goldenhoop"
        # Never place the root bootstrap token in argv, the receipt, logs or the caller environment.
        def api(*args):
            return run("sudo", "-n", "bash", "-ec",
                       'export GOLDENHOOP_ENDPOINT=http://127.0.0.1:17892; '
                       'GOLDENHOOP_API_TOKEN=$(cat /etc/goldenhoop-desktop/token); export GOLDENHOOP_API_TOKEN; exec "$@"',
                       "desktop-client", cli, *args, capture_output=True, timeout=180).stdout
        profiles = {p["id"] for p in json.loads(api("profiles")) if p["availability"] == "available"}
        if not {"local-firecracker", "local-gvisor"} <= profiles:
            raise ValueError("both installed runtimes must be available")
        agents = run("docker", "image", "ls", "goldenhoop-host-install-agent:*", "--format", "{{.Repository}}:{{.Tag}}",
                     capture_output=True, text=True).stdout.splitlines()
        if len(agents) != 1:
            raise ValueError("expected one accepted workload image on the empty runner")
        sandbox = str(UUID(json.loads(api("create", "--profile", "local-gvisor", "--image", agents[0],
                                          "--ttl", "300"))["sandbox"]["id"]))
        try:
            owned = run("docker", "ps", "-q", "--filter", "label=dev.goldenhoop.sandbox=" + sandbox,
                        "--filter", "label=dev.goldenhoop.role=sandbox",
                        text=True, capture_output=True).stdout.splitlines()
            if (len(owned) != 1 or run("docker", "inspect", "-f", "{{.HostConfig.Runtime}}", owned[0],
                                       capture_output=True).stdout.strip() != b"runsc"
                    or api("exec", sandbox, "--", "/bin/echo", "both-gvisor-ok") != b"both-gvisor-ok\n"):
                raise ValueError("combined worker failed the actual gVisor workload")
        finally:
            api("delete", sandbox)
        final = json.loads(api("get", sandbox))
        if (final["state"], final["cleanup"]) != ("terminated", "complete"):
            raise ValueError("combined gVisor workload was not collected")
        return {"installation_id":instance, "local_smoke":"passed", "cleanup":"complete",
                "runtime":"runsc", "command":"both-gvisor-ok", "sandbox_id":sandbox}
    finally:
        if cmd.exists():
            run("sudo", "-n", cmd, "uninstall", timeout=180)
