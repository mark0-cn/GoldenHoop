"""Verify that a disposable installation uses the published bundle bytes."""
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory
import tarfile
from uuid import UUID


ARCHIVE = "goldenhoop-kubernetes-linux-amd64.tar.gz"


def file_sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


@dataclass(frozen=True)
class Bundle:
    root: Path
    revision: str
    archive_sha256: str
    file_hashes: dict[str, str]

    @classmethod
    def verify(cls, archive, root, revision):
        assert archive.name == ARCHIVE and re.fullmatch(r"[a-f0-9]{40}", revision)
        root = root.resolve(strict=True)
        digest = file_sha(archive)
        checksum = archive.with_name(ARCHIVE + ".sha256").read_text(encoding="ascii")
        assert checksum.splitlines() == [f"{digest}  {ARCHIVE}"], "candidate archive digest differs"
        manifest = (root / "SHA256SUMS").read_bytes()
        files = {}
        for line in manifest.decode("ascii").splitlines():
            match = re.fullmatch(r"([a-f0-9]{64})  (LICENSE|SOURCE_REVISION|(?:bin|config|docs|sql)/[a-z0-9_.-]+)", line)
            assert match, "unexpected candidate checksum path"
            value, name = match.groups()
            assert name not in files and name.rsplit("/", 1)[-1] not in (".", "..")
            files[name] = value
        with tarfile.open(archive, "r:gz") as source:
            members = {}
            for item in source.getmembers():
                name = item.name.removeprefix("./")
                if item.isdir():
                    assert name in (".", "", "bin", "config", "docs", "sql"), "unexpected candidate directory"
                else:
                    assert item.isfile() and name not in members, "unexpected candidate archive entry"
                    members[name] = item
            assert set(members) == {"SHA256SUMS", *files}, "candidate file list differs"
            assert source.extractfile(members["SHA256SUMS"]).read() == manifest
            for name, expected in files.items():
                with source.extractfile(members[name]) as stream:
                    assert hashlib.file_digest(stream, "sha256").hexdigest() == expected, name
        bundle = cls(root, revision, digest, files)
        for name in files:
            bundle.file(name)
        assert bundle.file("SOURCE_REVISION").read_text(encoding="ascii") == revision + "\n"
        return bundle

    def file(self, name):
        path = self.root / name
        assert path.is_file() and path.resolve(strict=True) == path, name
        assert file_sha(path) == self.file_hashes[name], name
        return path

    def require_paths(self, **paths):
        for program, path in paths.items():
            assert path is not None, program
            name = f"bin/{program.replace('_', '-')}"
            assert self.file(name) == path.resolve(strict=True), name

    def receipt(self):
        return {"source_revision": self.revision, "archive_sha256": self.archive_sha256,
                "verified_files_sha256": self.file_hashes}

    def apply_scope(self, profile, scope, kubeconfig, context):
        """Use the unpacked operator and apply to the exact owned fixture context."""
        assert profile in ("pod", "firecracker")
        assert re.fullmatch(r"kind-gh-(?:kata-[a-f0-9]{16}|m5-vm-[a-f0-9]{12})", context)
        kubeconfig = kubeconfig.resolve(strict=True)
        scope = scope.resolve(strict=True)
        assert scope.is_relative_to(kubeconfig.parent)

        def invoke(argv, data=None):
            result = subprocess.run(argv, input=data, capture_output=True, timeout=65)
            if result.returncode:
                error = result.stderr.decode(errors="replace")[-2500:]
                raise RuntimeError(f"packaged {profile} installation failed in {Path(argv[0]).name}: {error}")
            return result.stdout

        operator = self.file("bin/goldenhoop-kube-operator")
        spec = json.loads(scope.read_bytes())
        # The negative reservation case deliberately mixes unsupervised classes. The
        # public installer must reject such input; retain its separate operator-only test.
        if profile == "firecracker" or ("kataDetached" in spec and "gvisorLoopback" not in spec
                                        and "agent" in spec["kataDetached"]):
            backend = "firecracker" if profile == "firecracker" else "kata"
            script = self.file("bin/goldenhoop-cluster.py")
            receipt = run_wizard(script, backend, scope, kubeconfig, context)
            return {"operator_rendered_and_applied": True, "profile": profile, **receipt,
                    "wizard_sha256": self.file_hashes["bin/goldenhoop-cluster.py"],
                    "operator_sha256": self.file_hashes["bin/goldenhoop-kube-operator"]}
        manifest = invoke([str(operator), "installation-manifests", "--profile", profile, "--scope", str(scope),
                           "--kubeconfig", str(kubeconfig), "--context", context])
        value = json.loads(manifest)
        assert value["apiVersion"] == "v1" and value["kind"] == "List"
        expected = {(item["kind"], item["metadata"].get("namespace"), item["metadata"]["name"])
                    for item in value["items"]}
        assert expected and len(expected) == len(value["items"]) and all(kind != "Secret" for kind, _, _ in expected)
        kubectl = ["kubectl", "--kubeconfig", str(kubeconfig), "--context", context]
        invoke([*kubectl, "apply", "--server-side", "--field-manager=goldenhoop-package-fixture",
                "-f", "-"], manifest)
        receipt = json.loads(invoke([*kubectl, "get", "-f", "-", "-o", "json"], manifest))
        observed = {(item["kind"], item["metadata"].get("namespace"), item["metadata"]["name"]): item["metadata"]["uid"]
                    for item in receipt["items"]}
        assert set(observed) == expected and all(UUID(uid).int for uid in observed.values())
        return {"operator_rendered_and_applied": True, "profile": profile,
                "operator_sha256": self.file_hashes["bin/goldenhoop-kube-operator"],
                "manifest_sha256": hashlib.sha256(manifest).hexdigest(),
                "objects": {f"{kind}/{name}": uid for (kind, _, name), uid in observed.items()}}

def run_wizard(script, backend, scope, kubeconfig, context, *, role="scope", node=None, menu_driver=None, inspect_install=None):
    """Run the packaged end-user plan and confirmation path on the owned cluster only."""
    assert re.fullmatch(r"kind-gh-(?:kata-[a-f0-9]{16}|m5-(?:vm|res-pg)-[a-f0-9]{12})", context)
    assert scope.resolve(strict=True).is_relative_to(kubeconfig.resolve(strict=True).parent)
    spec = json.loads(scope.read_bytes())
    with TemporaryDirectory(prefix="wizard-test-", dir=kubeconfig.parent) as tmp:
        out = Path(tmp) / "review"
        argv = [sys.executable, "-B", str(script), "--backend", backend, "--scope", str(scope),
                "--namespace", spec["namespace"], "--kubeconfig", str(kubeconfig), "--context", context,
                "--output", str(out), "--role", role]
        if node:
            argv += ["--node", node]
        def run(flag):
            return json.loads(subprocess.check_output([*argv, *flag], stdin=subprocess.DEVNULL, timeout=150))
        if menu_driver:
            assert backend == "gvisor" and role == "scope" and not node
            subprocess.run([sys.executable, "-B", str(menu_driver), "--scope", str(scope), "--kubeconfig", str(kubeconfig),
                            "--context", context, "--namespace", spec["namespace"], "--output", str(out)],
                           check=True, stdin=subprocess.DEVNULL, stdout=sys.stderr, timeout=600)
            stored = json.loads((out / "plan.json").read_bytes())
            planned = {"plan":stored, "plan_sha256":hashlib.sha256(json.dumps(stored, sort_keys=True, separators=(",",":")).encode()).hexdigest()}
        else:
            planned = run(["--plan-only"])
        assert planned["plan"] == json.loads((out / "plan.json").read_bytes())
        assert planned["plan"]["namespace_uid"] == spec["namespaceUid"]
        manifest = json.loads((out / "manifest.json").read_bytes())
        assert manifest["items"]
        if menu_driver:
            applied = json.loads((out / "receipt.json").read_bytes())
        else:
            assert not (out / "receipt.json").exists()
            applied = run(["--confirm-plan", planned["plan_sha256"]])
        assert applied == json.loads((out / "receipt.json").read_bytes())
        assert applied["plan_sha256"] == planned["plan_sha256"] and applied["scope_verified"]
        assert set(applied["objects"]) == {a["object"] for a in planned["plan"]["actions"]}
        assert all(UUID(x).int for x in applied["objects"].values())
        if inspect_install:
            inspect_install(out, applied)
        return {**applied, "manifest_sha256": planned["plan"]["manifest_sha256"],
                "objects": {kind + "/" + name: x for path, x in applied["objects"].items()
                            for kind, _, name in [path.split("/")]}}

def gvisor_wizard(script):
    kubeconfig = Path(os.environ["GH_KIND_FIXTURE_KUBECONFIG"]).resolve(strict=True)
    context = os.environ["GH_KIND_FIXTURE_CONTEXT"]
    assert re.fullmatch(r"kind-gh-m5-res-pg-[a-f0-9]{12}", context)
    with TemporaryDirectory(dir=kubeconfig.parent) as work:
        scope = Path(work) / "scope.json"
        value = json.load(sys.stdin)
        assert value["installationId"] == os.environ["GH_KIND_GATEWAY_INSTALLATION"]
        scope.write_text(json.dumps(value), encoding="utf-8")
        driver = os.environ.get("GH_KIND_GVISOR_MENU_DRIVER")
        r = run_wizard(script, "gvisor", scope, kubeconfig, context, menu_driver=driver)
        assert r["scope_verified"] and r["installation_id"] == value["installationId"]
        print(json.dumps({**r, "operator_rendered_and_applied":True, "applied_objects":len(r["objects"]),
                          "wizard_sha256":file_sha(script), "combined_menu":bool(driver)}))


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser()
    parser.add_argument("--gvisor-wizard", type=Path, required=True)
    gvisor_wizard(parser.parse_args().gvisor_wizard.resolve(strict=True))
