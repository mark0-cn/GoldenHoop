"""Exercise the shipped Compose file against a Linux Docker Engine on this host."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import socket
import subprocess
import time
from urllib.error import HTTPError
from urllib.request import build_opener, ProxyHandler, Request
from uuid import UUID


ROOT = Path(__file__).resolve().parents[1]
COMPOSE = ROOT / "packaging/docker/compose.yaml"
RESOLVER = ROOT / "packaging/docker/goldenhoop-docker.sh"
WORKLOAD = "debian:bookworm-slim"
INSTALL = "dev.goldenhoop.installation"
ROLE = "dev.goldenhoop.role"


def run(*args, env=None, data=None, timeout=120):
    result = subprocess.run(args, env=env, input=data, capture_output=True, timeout=timeout)
    if result.returncode:
        raise RuntimeError(f"{args[0]} failed ({result.returncode}): {result.stderr.decode(errors='replace')[-1500:]}")
    return result.stdout


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def inspect(kind, resource):
    return json.loads(run("docker", kind, "inspect", resource))[0]


def host_health(port, token, server_id):
    if os.name == "nt":
        # A Windows Desktop client is outside the Engine VM's loopback. Probe
        # from a separate, read-only client in that host network, without any
        # mounts, socket or service environment. Release runners use urllib.
        def get(auth):
            header = f"Authorization: Bearer {auth}\r\n" if auth else ""
            request = f"GET /healthz HTTP/1.0\r\nHost: 127.0.0.1\r\n{header}Connection: close\r\n\r\n"
            raw = run("docker", "run", "--rm", "-i", "--network", "host", "--read-only", "--cap-drop", "ALL",
                      "--entrypoint", "bash", server_id, "-ec", 'exec 3<>/dev/tcp/127.0.0.1/"$1"; cat >&3; cat <&3',
                      "http-probe", str(port), data=request.encode(), timeout=20)
            status, body = raw.split(b"\r\n\r\n", 1)
            return int(status.split()[1]), body
        require(get(None)[0] == 401, "expected 401 without a token")
        status, body = get(token)
        require(status == 200, f"Engine host endpoint returned HTTP {status}")
        return json.loads(body)
    http = build_opener(ProxyHandler({}))
    url = f"http://127.0.0.1:{port}/healthz"
    try:
        with http.open(url, timeout=10):
            raise RuntimeError("public service unexpectedly accepted a missing bearer token")
    except HTTPError as error:
        require(error.code == 401, "expected 401 without a token")
        error.close()
    with http.open(Request(url, headers={"Authorization": "Bearer " + token}), timeout=10) as response:
        return json.load(response)


def owned(kind, label, extra=None):
    args = ["docker", kind, "ls", "-q", "--filter", "label=" + label]
    if kind == "container":
        args.append("-a")
    if extra:
        args.extend(["--filter", "label=" + extra])
    return run(*args).decode().split()


def exercise(server, agent, require_gvisor):
    inspected = inspect("image", server)
    config = inspected["Config"]
    server_id = inspected["Id"]
    require(re.fullmatch("sha256:[0-9a-f]{64}", server_id), "server has no local image ID")
    labels = config["Labels"]
    expected = labels["dev.goldenhoop.agent-config-id"]
    require(re.fullmatch("sha256:[0-9a-f]{64}", expected), "invalid agent binding")
    require("GOLDENHOOP_AGENT_IMAGE=" + expected in config["Env"], "agent default differs from its label")
    require(labels["dev.goldenhoop.compose-sha256"] == hashlib.sha256(COMPOSE.read_bytes()).hexdigest(),
            "Compose and server image are from different builds")
    local_id = run(shutil.which("bash") or "bash", RESOLVER.as_posix(), "resolve-agent", agent, expected,
                   timeout=240).decode().strip()
    require(re.fullmatch("sha256:[0-9a-f]{64}", local_id), "resolver did not return an immutable ID")
    # Use the Engine host's socket group, including when invoking via a Docker context.
    gid = run("docker", "run", "--rm", "--network", "none", "--read-only", "--cap-drop", "ALL",
              "--mount", "type=bind,source=/var/run/docker.sock,target=/var/run/docker.sock,readonly",
              "--entrypoint", "stat", server, "-c", "%g", "/var/run/docker.sock").decode().strip()
    require(gid.isdigit(), "Docker socket did not have a numeric group owner")
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    token = secrets.token_hex(32)
    project = "gh-server-" + secrets.token_hex(8)
    env = {**os.environ, "GOLDENHOOP_PORT": str(port), "GOLDENHOOP_API_TOKEN": token,
           "GOLDENHOOP_VERSION": "v" + labels["org.opencontainers.image.version"], "GOLDENHOOP_SERVER_IMAGE": server_id,
           "GOLDENHOOP_DOCKER_GID": gid, "GOLDENHOOP_ALLOW_RUNC_DEVELOPMENT": "1",
           "GOLDENHOOP_AGENT_LOCAL_ID": local_id, "COMPOSE_PROFILES": ""}

    def compose(*args, **kwargs):
        return run("docker", "compose", "--project-name", project, "-f", str(COMPOSE), *args, env=env, **kwargs)

    def cli(*args):
        return compose("exec", "-T", "api", "goldenhoop", *args)

    def wait_available(profile):
        deadline = time.monotonic() + 120
        profiles = []
        while time.monotonic() < deadline:
            try:
                profiles = json.loads(cli("profiles"))
            except RuntimeError:
                profiles = []
            # After recreation the old worker can still have a recent heartbeat.
            # Require the startup record of this new container as well.
            if any(p["id"] == profile and p["availability"] == "available" for p in profiles) and (
                    b'"event":"worker_started"' in compose("logs", "--no-color", "--tail", "100", "worker")):
                return profiles
            time.sleep(1)
        raise RuntimeError(f"{profile} did not become available: {profiles}")

    if subprocess.run(["docker", "image", "inspect", WORKLOAD], capture_output=True).returncode:
        run("docker", "pull", "--platform", "linux/amd64", WORKLOAD, timeout=240)

    installation = sid = None
    project_label = "com.docker.compose.project=" + project
    try:
        compose("up", "-d", "--pull", "never", timeout=180)
        api = inspect("container", compose("ps", "-q", "api").decode().strip())
        worker = inspect("container", compose("ps", "-q", "worker").decode().strip())
        for container in (api, worker):
            require(container["Config"]["User"] == "65532:65532" and not container["HostConfig"]["Privileged"],
                    "both server roles must run unprivileged")
        require(not any(m["Type"] == "bind" for m in api["Mounts"]), "API unexpectedly sees a host path")
        require([m["Destination"] for m in worker["Mounts"] if m["Type"] == "bind"] == ["/var/run/docker.sock"],
                "worker must have only its Docker socket bind")
        require(not any(token in value for value in worker["Config"]["Env"]), "worker received API credential")
        # Prove the user's host endpoint, independently of the in-container CLI.
        installation = str(UUID(host_health(port, token, server_id)["installation_id"]))
        wait_available("local-runc-dev")

        created = json.loads(cli("create", "--profile", "local-runc-dev", "--image", WORKLOAD, "--ttl", "300"))
        sid = str(UUID(created["sandbox"]["id"]))
        providers = owned("container", INSTALL + "=" + installation, "dev.goldenhoop.sandbox=" + sid)
        require(len(providers) == 1, "expected a single actual workload")
        workload = inspect("container", providers[0])
        require(not workload["HostConfig"]["Privileged"] and workload["HostConfig"]["NetworkMode"] == "none"
                and not any(m["Type"] == "bind" for m in workload["Mounts"])
                and not any(token in v for v in workload["Config"].get("Env") or []),
                "workload inherited a host mount, credential, privilege or network")
        message = b"GoldenHoop server image smoke\n"
        compose("exec", "-T", "api", "sh", "-ec", "cat >/tmp/smoke-input", data=message)
        cli("file-put", sid, "/tmp/smoke-input", "hello.txt")
        result = json.loads(cli("exec", sid, "--json", "--", "/bin/cat", "/workspace/hello.txt"))
        require(result["execution"]["state"] == "succeeded"
                and base64.b64decode(result["stdout_base64"], validate=True) == message, "sandbox execution failed")
        cli("file-get", sid, "hello.txt", "/tmp/smoke-output")
        require(compose("exec", "-T", "api", "cat", "/tmp/smoke-output") == message, "file roundtrip differed")
        cli("delete", sid)
        final = json.loads(cli("get", sid))
        require(final["state"] == "terminated" and final["cleanup"] == "complete", "sandbox cleanup incomplete")
        require(not owned("container", INSTALL + "=" + installation, "dev.goldenhoop.sandbox=" + sid),
                "deleted sandbox still present in Docker")
        recovered_id, sid = sid, None
        # Recreate both service containers without deleting their volumes:
        # the installation and the completed record must survive an update.
        compose("down", timeout=180)
        if require_gvisor:
            env.pop("GOLDENHOOP_ALLOW_RUNC_DEVELOPMENT")
        compose("up", "-d", "--pull", "never", timeout=180)
        profiles = wait_available("local-gvisor" if require_gvisor else "local-runc-dev")
        recovered = json.loads(cli("get", recovered_id))
        require(recovered["state"] == "terminated" and recovered["cleanup"] == "complete"
                and json.loads(cli("doctor", "--limit", "1"))["health"]["installation_id"] == installation,
                "recreating the service lost or replaced its SQLite state")
        if require_gvisor:
            require(not any(p["id"] == "local-runc-dev" and p["availability"] == "available" for p in profiles),
                    "default service enabled the development runtime")
            created = json.loads(cli("create", "--profile", "local-gvisor", "--image", WORKLOAD, "--ttl", "300"))
            sid = str(UUID(created["sandbox"]["id"]))
            providers = owned("container", INSTALL + "=" + installation, "dev.goldenhoop.sandbox=" + sid)
            require(len(providers) == 1 and inspect("container", providers[0])["HostConfig"]["Runtime"] == "runsc",
                    "local-gvisor did not use runsc")
            require(cli("exec", sid, "--", "/bin/echo", "gvisor") == b"gvisor\n", "gVisor command did not succeed")
            cli("delete", sid)
            final = json.loads(cli("get", sid))
            require(final["state"] == "terminated" and final["cleanup"] == "complete"
                    and not owned("container", INSTALL + "=" + installation, "dev.goldenhoop.sandbox=" + sid),
                    "gVisor sandbox not collected")
            sid = None
    except Exception as error:
        log = compose("logs", "--no-color", "--tail", "15", "api", "worker").decode(errors="replace")
        raise RuntimeError(f"service verification failed: {error}\n{log.replace(token, '[redacted]')}") from error
    finally:
        try:
            if sid:
                cli("delete", sid)
        finally:
            # Recover ownership even if up failed after starting the API. The
            # uniquely named project never reuses any other installation's DB.
            if not installation:
                try:
                    installation = str(UUID(json.loads(cli("doctor", "--limit", "1"))["health"]["installation_id"]))
                except (RuntimeError, KeyError, ValueError):
                    pass
            compose("down", "--volumes", timeout=180)
            if installation:
                label = INSTALL + "=" + installation
                remaining = owned("container", label)
                for container in remaining:
                    require(inspect("container", container)["Config"]["Labels"].get(INSTALL) == installation,
                            "container ownership changed during cleanup")
                    run("docker", "rm", "-f", container)
                for volume in owned("volume", label, ROLE + "=agent-bundle"):
                    receipt = inspect("volume", volume)["Labels"]
                    require(receipt.get(INSTALL) == installation and receipt.get(ROLE) == "agent-bundle",
                            "agent volume ownership changed during cleanup")
                    run("docker", "volume", "rm", volume)
                require(not remaining and not owned("container", label) and not owned("volume", label),
                        "worker failed to collect all test resources before shutdown")
            require(not owned("container", project_label) and not owned("volume", project_label),
                    "Compose project left resources behind")
    print("Docker service: authenticated host API, profile available, file and execution verified, cleanup complete.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server-image", required=True, help="local candidate service image")
    parser.add_argument("--agent-image", required=True, help="local, loaded candidate agent tag")
    parser.add_argument("--require-gvisor", action="store_true", help="also exercise the default runsc-backed service")
    args = parser.parse_args()
    exercise(args.server_image, args.agent_image, args.require_gvisor)
