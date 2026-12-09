"""Run the public gVisor contract on an owned kind cluster with PostgreSQL and RustFS."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import time
from types import SimpleNamespace
from uuid import UUID
import xml.etree.ElementTree as ET

from artifact_contract import Contract as S3Fixture, docker
from postgres_metadata_contract import PostgresFixture


PUBLIC = "/run/goldenhoop-gateway-contract"
PROGRAM = "/usr/local/bin/goldenhoopd"
PORT = 38182
TEST = "reservation::tests::real_api_preserves_original_reservation_and_collects_only_owned_uid"
SOURCE = Path(__file__).resolve().parents[1]


class Contract:
    def __init__(self, args):
        self.args = args
        assert re.fullmatch(r"gh-m5-res-pg-[a-z0-9]+", args.cluster)
        assert args.kubeconfig.resolve(strict=True).is_file()
        self.node = args.cluster + "-control-plane"
        self.context = "kind-" + args.cluster
        self.pg = PostgresFixture(node=self.node)
        self.s3 = S3Fixture(SimpleNamespace(remove_image=False))
        self.token = secrets.token_urlsafe(32)
        self.root_created = False
        self.api_requested = False
        self.cases = args.cases
        self.bundle = getattr(args, "bundle", None)
        self.binary_digests = {}
        self.journal_digests = {}
        observed = docker("inspect", "--format",
                          '{{index .Config.Labels "io.x-k8s.kind.cluster"}}', self.node)
        assert observed == args.cluster
        network = docker("network", "inspect", "--format",
                         '{{index .Labels "goldenhoop.check"}}', args.cluster)
        assert network == args.cluster
        assert docker("inspect", "--format", "{{.HostConfig.NetworkMode}}", self.node) == args.cluster
        assert not docker("ps", "-aq", "--filter", f"name=^/{self.pg.name}$")

    def exec(self, *args, data=None):
        result = subprocess.run(["docker", "exec", "-i", self.node, *args],
                                input=None if data is None else data.encode("utf-8"),
                                capture_output=True, timeout=35, check=False)
        if result.returncode:
            raise RuntimeError(f"kind fixture {args[0]} exited {result.returncode}")
        return result.stdout.decode("utf-8")

    def private_file(self, basename, value):
        assert "/" not in basename and basename not in (".", "..")
        self.exec("sh", "-ec", 'umask 077; cat > "$1"', "fixture", f"{PUBLIC}/{basename}",
                  data=value + "\n")

    def redact(self, value):
        for secret in (self.token, self.pg.password, self.s3.access, self.s3.secret):
            value = value.replace(secret, "[redacted]")
        return value

    def install_binary(self, name):
        source = self.bundle.file(f"bin/{name}") if self.bundle else self.args.linux_bin_dir / name
        with source.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        path = f"/usr/local/bin/{name}"
        observed = self.exec("sh", "-ec", 'test ! -f "$1" || sha256sum "$1"', "fixture", path)
        if self.bundle:
            assert not observed, f"packaged service destination is not fresh: {name}"
        if not observed.startswith(digest + " "):
            subprocess.run(["docker", "cp", str(source), f"{self.node}:{path}"],
                           capture_output=True, timeout=120, check=True)
            assert self.exec("sha256sum", path).startswith(digest + " ")
        self.exec("chmod", "0755", path)
        self.binary_digests[name] = digest

    def load_journal(self, name, source):
        path = self.bundle.file(f"sql/{name}") if self.bundle else SOURCE / source
        data = path.read_bytes()
        self.pg.query(data.decode("utf-8"))
        self.journal_digests[name] = hashlib.sha256(data).hexdigest()

    def start(self):
        self.exec("mkdir", "-m", "700", PUBLIC)
        self.root_created = True
        self.pg.start()
        self.check_service = bool(self.bundle and self.cases == "lifecycle")
        self.load_journal("allocation-journal-v1.sql", "crates/kubernetes/src/allocation-journal-v1.sql")
        self.s3.start(network_node=self.node)
        for basename, value in {
            "public-postgres-url": self.pg.url,
            "journal-url": self.pg.url,
            "artifact-bucket": self.s3.bucket,
            "artifact-access": self.s3.access,
            "artifact-secret": self.s3.secret,
            "token": self.token,
        }.items():
            self.private_file(basename, value)
        for name in ("goldenhoopd", "goldenhoop-kube-operator", "goldenhoop-kube-node-route"):
            self.install_binary(name)
        if self.cases == "lifecycle":
            self.install_binary("goldenhoop")
        if self.check_service:
            # The disposable kind image contains kubectl but not python/psql.
            # Add runner dependencies only to this label-verified fixture node.
            for packages in (["update"],["install","--no-install-recommends","python3","postgresql-client"]):
                subprocess.run(["docker","exec","-e","DEBIAN_FRONTEND=noninteractive",self.node,
                                "apt-get","-qy","-o","Acquire::Retries=2",*packages],
                               stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,check=True,timeout=180)
            for filename in ("goldenhoop-cluster.py","goldenhoop-cluster-service.py"):
                self.install_binary(filename)
            # kind's systemd may mount /run inside its own mount namespace;
            # docker cp sees the image root, unlike docker exec and the service.
            self.private_file("service-test.py",(SOURCE/"tests"/"cluster_installer_gateway.py").read_text(encoding="utf-8"))
        if self.cases == "volumes":
            for basename in ("journal-v1.sql", "leases-v1.sql"):
                self.load_journal("volume-" + basename, f"crates/kubernetes/src/volume/{basename}")
        self.api_requested = True
        docker("exec", "-d", self.node, "sh", "-ec",
               'umask 077; cd "$1"; echo "$$" > api.pid; export GOLDENHOOP_API_TOKEN="$(cat token)"; '
               'exec "$2" --postgres-url-file public-postgres-url api --bind "$3" > api.log 2>&1',
               "fixture", PUBLIC, PROGRAM, f"127.0.0.1:{PORT}")
        deadline = time.monotonic() + 30
        log = ""
        while time.monotonic() < deadline:
            log = self.exec("sh", "-ec", 'test ! -f "$1/api.log" || cat "$1/api.log"', "fixture", PUBLIC)
            for line in log.splitlines():
                if not line.startswith("{"):
                    continue
                event = json.loads(line)
                if event.get("event") == "api_started":
                    assert event["address"] == f"127.0.0.1:{PORT}"
                    assert event["metadata_backend"] == "postgres"
                    return str(UUID(event["installation_id"]))
            if "Error:" in log or "panicked at" in log:
                break
            time.sleep(0.25)
        raise RuntimeError(f"PostgreSQL gateway API did not start: {self.redact(log[-2500:])}")

    def verify(self, installation):
        environment = {key: value for key, value in os.environ.items() if not key.startswith("GH_KIND_")}
        environment.update(
            GH_KIND_FIXTURE_KUBECONFIG=str(self.args.kubeconfig.resolve()),
            GH_KIND_FIXTURE_CONTEXT=self.context,
            GH_KIND_LOOPBACK_GUARD_IMAGE=self.args.guard_image,
            GH_KIND_SUPERVISED_AGENT_IMAGE=self.args.agent_image,
            GH_KIND_SUPERVISED_TASK_LIMIT="256",
            GH_KIND_NODE_ROUTE_BINARY="/usr/local/bin/goldenhoop-kube-node-route",
            GH_KIND_EXIT_OPERATOR_BINARY="/usr/local/bin/goldenhoop-kube-operator",
            GH_KIND_GATEWAY_BINARY=PROGRAM,
            GH_KIND_GATEWAY_INSTALLATION=installation,
            GH_KIND_GATEWAY_METADATA="postgres",
        )
        if self.cases == "lifecycle":
            environment.update(GH_KIND_BATCH_CLI="/usr/local/bin/goldenhoop", GH_KIND_WARM_POOL="1")
        if self.cases == "volumes":
            environment["GH_KIND_CSI_MOUNT"] = "1"
        if self.bundle:
            environment["GH_KIND_INSTALLATION_BUNDLE"] = "1"
            if self.cases == "lifecycle":
                environment["GH_KIND_GVISOR_WIZARD"] = str(self.bundle.file("bin/goldenhoop-cluster.py"))
                if getattr(self.args, "installer_menu_driver", None):
                    environment["GH_KIND_GVISOR_MENU_DRIVER"] = str(self.args.installer_menu_driver)
        command = [str(self.args.test_binary.resolve(strict=True))] if self.args.test_binary else [
            "cargo", "test", "--locked", "-p", "goldenhoop-kubernetes", "--features", "postgres", "--lib", "--",
        ]
        result = subprocess.run(
            [*command, TEST, "--ignored", "--exact", "--nocapture"],
            cwd=SOURCE, env=environment,
            capture_output=True, encoding="utf-8", timeout=(1200 if "GH_KIND_GVISOR_MENU_DRIVER" in environment else 750)
            if self.check_service else 500, check=False,
        )
        output = self.redact(result.stdout + result.stderr)
        if result.returncode:
            raise RuntimeError(f"kind PostgreSQL contract failed:\n{output[-10000:]}")
        def receipt(case):
            marker = f"goldenhoop-kubernetes-public-{case}="
            [value] = [json.loads(line.removeprefix(marker)) for line in result.stdout.splitlines()
                       if line.startswith(marker)]
            return value

        if self.cases == "volumes":
            evidence = {"csi": receipt("csi")}
            assert evidence["csi"]["original_csi_backing_reclaimed"] is True
        else:
            evidence = receipt("gateway")
            assert evidence["metadata_backend"] == "postgres" and evidence["postgres_session_loss"] is True
            assert evidence["s3_artifact_recovered_and_collected"] is True
            if self.cases == "lifecycle":
                evidence.update(batch=receipt("batch"), warm_pool=receipt("warm-pool"))
        if self.bundle:
            installation = receipt("installation")
            assert installation["operator_rendered_and_applied"] is True
            if self.cases == "lifecycle":
                assert installation["wizard_sha256"] == self.bundle.file_hashes["bin/goldenhoop-cluster.py"]
                assert installation["combined_menu"] == bool(getattr(self.args, "installer_menu_driver", None))
                service = receipt("installer-service")
                assert service["installation_id"] == installation["installation_id"]
                assert service["namespace_uid"] == installation["namespace_uid"]
                assert service["daemon_sha256"] == self.binary_digests["goldenhoopd"]
                assert service["available_profile"] == "kubernetes-gvisor" and service["command_output_exact"]
                assert service["sandbox_cleanup"] == "complete" and UUID(service["sandbox_id"]).int
                evidence["installer_service"] = service
            assert installation["applied_objects"] > 0 and re.fullmatch(r"[a-f0-9]{64}", installation["manifest_sha256"])
            assert UUID(installation["namespace_uid"]).int
            evidence["installed_bundle"] = {
                **installation, "installed_binaries_sha256": self.binary_digests,
                "applied_journals_sha256": self.journal_digests,
            }
        contents = ET.fromstring(self.s3.admin("GET", query={"list-type": "2"}))
        assert not [item.text for item in contents.iter() if item.tag.split("}")[-1] == "Key"]
        self.s3.admin("DELETE")
        return evidence

    def stop_api(self):
        if not self.root_created:
            return
        if self.api_requested:
            self.exec("sh", "-ec", r"""
cd "$1"
if test -f api.pid; then
    pid=$(cat api.pid)
    if test "$(readlink "/proc/$pid/exe")" = "$2"; then
        kill -INT "$pid"
        i=0; while test -d "/proc/$pid"; do i=$((i+1)); test "$i" -lt 100; sleep 0.1; done
    fi
fi
""", "fixture", PUBLIC, PROGRAM)
        self.exec("rm", "-r", "--", PUBLIC)
        self.exec("test", "!", "-e", PUBLIC)

    def run(self):
        try:
            result = self.verify(self.start())
        finally:
            try:
                self.stop_api()
            finally:
                try:
                    self.s3.cleanup()
                finally:
                    self.pg.clean()
        return {**result, "backend_fixtures_absent": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cluster", required=True)
    parser.add_argument("--kubeconfig", required=True, type=Path)
    parser.add_argument("--linux-bin-dir", required=True, type=Path)
    parser.add_argument("--guard-image", required=True)
    parser.add_argument("--agent-image", required=True)
    parser.add_argument("--cases", choices=("core", "lifecycle", "volumes"), default="core")
    parser.add_argument("--test-binary", type=Path)
    args = parser.parse_args()
    for image in (args.guard_image, args.agent_image):
        assert re.fullmatch(r"[a-z0-9./-]+@sha256:[0-9a-f]{64}", image)
    print(json.dumps(Contract(args).run()))


if __name__ == "__main__":
    main()
