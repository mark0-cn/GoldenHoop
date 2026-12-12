"""Exercise the actual user-facing up command without contacting Docker or a release server."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
LAUNCHER = ROOT / "packaging/docker/goldenhoop-docker.sh"
COMPOSE = ROOT / "packaging/docker/compose.yaml"
TAG = "v1.2.3-beta.1"
SERVER = "sha256:" + "1" * 64
AGENT = "sha256:" + "2" * 64


@unittest.skipUnless(os.name == "posix" and shutil.which("bash"), "Linux Docker launcher")
class Install(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.install = self.root / "installation"
        self.install.mkdir()
        tools = self.root / "bin"
        tools.mkdir()
        self.log = self.root / "calls"
        self.log.touch()
        shims = {
            "stat": """[[ "$*" == "-Lc %F:%g /var/run/docker.sock" ]]; echo "${SOCKET_INFO:-socket:998}" """,
            "curl": """
                [[ "$*" == *" https://github.com/mark0-cn/GoldenHoop/releases/download/$TAG/goldenhoop-compose.yaml -o "* ]]
                if [[ -n ${MISSING_RELEASE:-} ]]; then exit 22; fi
                cp "$COMPOSE_ASSET" "${!#}"
            """,
            "docker": r"""
                case "$*" in
                  'context show') echo fixture ;;
                  'context inspect --format {{.Endpoints.docker.Host}} fixture') echo "${ENDPOINT:-unix:///var/run/docker.sock}" ;;
                  'ps -aq --filter label=com.docker.compose.project=goldenhoop') printf '%s' "${EXISTING_CONTAINER:-}" ;;
                  'volume ls -q --filter label=com.docker.compose.project=goldenhoop') printf '%s' "${EXISTING_VOLUME:-}" ;;
                  'compose version') : ;;
                  "pull --platform linux/amd64 hlmark0/goldenhoop:server-$TAG"|"pull --platform linux/amd64 hlmark0/goldenhoop:$TAG"|'pull --platform linux/amd64 debian:bookworm-slim') : ;;
                  "image inspect --format {{.Id}} hlmark0/goldenhoop:server-$TAG") echo "$SERVER" ;;
                  "image inspect --format {{.Id}} hlmark0/goldenhoop:$TAG") echo "$AGENT" ;;
                  "image inspect --format {{.Os}}/{{.Architecture}} $AGENT") echo linux/amd64 ;;
                  "image inspect --format {{index .Config.Labels \"org.opencontainers.image.version\"}} $SERVER") echo "${IMAGE_VERSION:-${TAG#v}}" ;;
                  "image inspect --format {{index .Config.Labels \"dev.goldenhoop.compose-sha256\"}} $SERVER") echo "$COMPOSE_DIGEST" ;;
                  "image inspect --format {{index .Config.Labels \"dev.goldenhoop.agent-config-id\"}} $SERVER") echo "$AGENT" ;;
                  'compose --env-file .env -f compose.yaml up --pull never -d')
                    [[ -z ${GOLDENHOOP_API_TOKEN+x} && -z ${GOLDENHOOP_ALLOW_RUNC_DEVELOPMENT+x} ]]
                    [[ -f .env && -f compose.yaml ]] ;;
                  *) echo "unexpected Docker call" >&2; exit 86 ;;
                esac
            """,
        }
        for name, body in shims.items():
            shim = tools / name
            shim.write_text('#!/usr/bin/env bash\nset -euo pipefail\nprintf "%s %s\\n" "${0##*/}" "$*" >> "$CALLS"\n' + body)
            shim.chmod(0o755)
        self.env = {**os.environ, "PATH": str(tools) + os.pathsep + os.environ["PATH"],
                    "CALLS": str(self.log), "TAG": TAG, "SERVER": SERVER, "AGENT": AGENT,
                    "COMPOSE_ASSET": str(COMPOSE), "COMPOSE_DIGEST": hashlib.sha256(COMPOSE.read_bytes()).hexdigest(),
                    "DOCKER_CONTEXT": "", "DOCKER_HOST": "", "GOLDENHOOP_API_TOKEN": "parent-fixture-token",
                    "GOLDENHOOP_ALLOW_RUNC_DEVELOPMENT": "1"}

    def invoke(self, *args, **env):
        return subprocess.run(["bash", str(LAUNCHER), "up", *args], cwd=self.install, env={**self.env, **env},
                              capture_output=True, text=True, timeout=10)

    def check_install(self, *flags):
        run = self.invoke(TAG, *flags)
        self.assertEqual(run.returncode, 0, run.stderr)
        path = self.install / ".env"
        self.assertEqual(path.stat().st_mode & 0o777, 0o600)
        values = dict(row.split("=", 1) for row in path.read_text().splitlines())
        token = values.pop("GOLDENHOOP_API_TOKEN")
        self.assertRegex(token, "^[0-9a-f]{64}$")
        self.assertEqual(values, {"GOLDENHOOP_VERSION": TAG, "GOLDENHOOP_SERVER_IMAGE": SERVER,
                                  "GOLDENHOOP_AGENT_LOCAL_ID": AGENT, "GOLDENHOOP_DOCKER_GID": "998",
                                  "GOLDENHOOP_ALLOW_RUNC_DEVELOPMENT": "1" if flags else "0"})
        self.assertEqual((self.install / "compose.yaml").read_bytes(), COMPOSE.read_bytes())
        calls = self.log.read_text()
        self.assertIn("compose --env-file .env -f compose.yaml up --pull never -d", calls)
        self.assertIn("docker pull --platform linux/amd64 debian:bookworm-slim", calls)
        self.assertNotIn(token, run.stdout + run.stderr + calls)
        self.assertNotIn("parent-fixture-token", run.stdout + run.stderr + calls)
        return path.read_bytes()

    def test_default_protected_install_and_repeat(self):
        before = self.check_install()
        self.log.write_text("")
        self.assertNotEqual(self.invoke(TAG, "--trusted-local").returncode, 0)
        self.assertEqual((self.install / ".env").read_bytes(), before)
        self.assertNotIn("docker pull", self.log.read_text())

    def test_explicit_trusted_install(self):
        self.check_install("--trusted-local")

    def test_invalid_requests_do_not_create_an_installation(self):
        for args, env, reason in (
            (("latest",), {}, "exact release tag"), ((TAG, "--privileged"), {}, "Unknown option"),
            ((TAG,), {"ENDPOINT": "ssh://other-host"}, "Select the local Linux Docker Engine"),
            ((TAG,), {"SOCKET_INFO": "regular file:998"}, "socket is required"),
            ((TAG,), {"EXISTING_VOLUME": "retained"}, "Compose project already exists"),
            ((TAG,), {"EXISTING_CONTAINER": "running"}, "Compose project already exists"),
            ((TAG,), {"MISSING_RELEASE": "1"}, None),
            ((TAG,), {"COMPOSE_DIGEST": "0" * 64}, "Compose file differs"),
            ((TAG,), {"IMAGE_VERSION": "2.0.0"}, "Server version differs"),
        ):
            with self.subTest(args=args, env=env):
                self.log.write_text("")
                run = self.invoke(*args, **env)
                if reason:
                    self.assertNotEqual(run.returncode, 0)
                    self.assertIn(reason, run.stderr)
                else:
                    self.assertEqual(run.returncode, 22, run.stderr)
                    self.assertNotIn("docker pull", self.log.read_text())
                self.assertEqual(list(self.install.iterdir()), [])
                self.assertNotIn("up --pull never", self.log.read_text())


@unittest.skipUnless(os.name == "posix" and shutil.which("bash") and shutil.which("jq")
                     and shutil.which("flock"), "requires Bash, jq and flock")
class ManagementPlan(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.base = self.root / "installer"
        self.base.mkdir(mode=0o700)
        self.install = self.base / "docker"
        self.install.mkdir(mode=0o700)
        self.plans = self.root / "plans"
        self.plans.mkdir(mode=0o700)
        self.plan = self.plans / "plan.json"
        self.calls = self.root / "calls"
        compose = b"services: {}\n"
        (self.install / "compose.yaml").write_bytes(compose)
        (self.install / ".env").write_text("SECRET=never-export-this\n")
        receipt = {"kind": "goldenhoop-managed-docker", "version": "1.2.3",
                   "profile": "local-gvisor", "compose_sha256": hashlib.sha256(compose).hexdigest(),
                   "workload_image": "sha256:" + "2" * 64}
        (self.install / "receipt").write_text(json.dumps(receipt))
        for name in ("compose.yaml", ".env", "receipt"):
            (self.install / name).chmod(0o600)
        source = LAUNCHER.read_text().split("\ncase ${1:-} in\n", 1)[0]
        source = source.replace("/var/lib/goldenhoop-installer", str(self.base))
        source = source.replace("0:700", f"{os.getuid()}:700").replace("0:600", f"{os.getuid()}:600")
        self.driver = self.root / "driver.sh"
        self.driver.write_text(source + '''
managed_env() { :; }
compose_managed() { printf '%s\\n' "$*" >> "$CALLS"; }
managed_ready() { :; }
managed_action "$@"
''')

    def invoke(self, action, plan=None):
        return subprocess.run(["bash", str(self.driver), str(self.install), "1.2.3", action,
                               str(plan or self.plan)], env={**os.environ, "CALLS": str(self.calls)},
                              capture_output=True, text=True, timeout=10, check=False)

    def test_export_check_and_reapply_preserve_existing_secrets_and_volumes(self):
        original = (self.install / ".env").read_bytes()
        result = self.invoke("export-plan")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.plan.stat().st_mode & 0o777, 0o600)
        self.assertNotIn("never-export-this", self.plan.read_text())
        self.assertEqual(json.loads(self.plan.read_text())["format"], 1)
        self.assertNotEqual(self.invoke("export-plan").returncode, 0)
        self.assertEqual(self.invoke("check-plan").returncode, 0)
        for _ in range(2):
            result = self.invoke("reapply-plan")
            self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.calls.read_text().splitlines(), ["up --pull never -d"] * 2)
        self.assertEqual((self.install / ".env").read_bytes(), original)

    def test_invalid_plan_or_changed_compose_is_refused_before_reapply(self):
        self.assertEqual(self.invoke("export-plan").returncode, 0)
        plan = json.loads(self.plan.read_text())
        plan["profile"] = "local-runc-dev"
        self.plan.write_text(json.dumps(plan))
        self.assertNotEqual(self.invoke("reapply-plan").returncode, 0)
        self.assertFalse(self.calls.exists())

    def test_plan_must_be_private_regular_file_with_only_known_fields(self):
        self.assertEqual(self.invoke("export-plan").returncode, 0)
        self.plan.chmod(0o644)
        self.assertNotEqual(self.invoke("check-plan").returncode, 0)
        self.plan.chmod(0o600)
        alias = self.plans / "alias.json"
        alias.symlink_to(self.plan)
        self.assertNotEqual(self.invoke("check-plan", alias).returncode, 0)
        data = json.loads(self.plan.read_text())
        data["unexpected"] = "never-export-this"
        self.plan.write_text(json.dumps(data))
        result = self.invoke("reapply-plan")
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn("never-export-this", result.stdout + result.stderr)
        self.assertFalse(self.calls.exists())
        self.plan.unlink()
        self.assertEqual(self.invoke("export-plan").returncode, 0)
        (self.install / "compose.yaml").write_text("changed\n")
        self.assertNotEqual(self.invoke("reapply-plan").returncode, 0)
        self.assertFalse(self.calls.exists())


if __name__ == "__main__":
    unittest.main()
