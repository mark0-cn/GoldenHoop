"""Verify that a disposable installation uses the published bundle bytes."""
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import re
import subprocess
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
