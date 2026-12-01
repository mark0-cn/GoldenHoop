"""Exercise promotion boundaries with fixture bytes and a readback test double."""
from copy import deepcopy
from io import BytesIO
import json
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest
import zipfile

import m6_release as release


EVIDENCE = Path(__file__).resolve().parents[1] / "docs/evidence"


def snapshot(path, payload):
    path.write_text(json.dumps(payload), encoding="utf-8")


class GitHubFixture:
    repository = "fixture/goldenhoop"

    def __init__(self, revision, corrupt_upload=False):
        self.revision = revision
        self.run = {
            "id": 71, "path": release.STAGE, "repository": {"full_name": self.repository},
            "head_repository": {"full_name": self.repository}, "event": "workflow_dispatch",
            "head_sha": revision, "status": "completed", "conclusion": "success", "run_attempt": 2,
        }
        self.tag = None
        self.record = None
        self.corrupt_upload = corrupt_upload
        self.writes = []

    def request(self, path, method="GET", data=None, **kwargs):
        if method != "GET":
            self.writes.append(method + " " + path)
        if path == "actions/runs/71":
            return deepcopy(self.run)
        if path == "git/ref/heads/main":
            return {"ref": "refs/heads/main", "object": {"sha": self.revision, "type": "commit"}}
        if path.startswith("git/ref/tags/"):
            return deepcopy(self.tag)
        if path == "git/refs" and method == "POST":
            self.tag = {"ref": data["ref"], "object": {"sha": data["sha"], "type": "commit"}}
            return deepcopy(self.tag)
        if path == "releases?per_page=100":
            return [[deepcopy(self.record)] if self.record else []]
        if path == "releases" and method == "POST":
            self.record = {"id": 113, **data, "assets": [],
                           "html_url": f"https://github.com/{self.repository}/releases/tag/{data['tag_name']}"}
            return deepcopy(self.record)
        if path == "releases/113":
            if method == "PATCH":
                self.record.update(data)
            return deepcopy(self.record)
        raise AssertionError((method, path, kwargs))

    def upload(self, tag, paths):
        self.writes.append("upload")
        if not self.record["draft"] or tag != self.record["tag_name"]:
            raise AssertionError("upload must target the original draft")
        for path in paths:
            digest = "0" * 64 if self.corrupt_upload else release.disk_sha(path)
            self.record["assets"].append({"name": path.name, "state": "uploaded",
                                          "size": path.stat().st_size, "digest": "sha256:" + digest})


class ReleasePromotion(unittest.TestCase):
    def prepare_fixture(self, root):
        repo, incoming = root / "checkout", root / "incoming"
        for folder in (repo, incoming):
            folder.mkdir()
        version = "0.1.0-alpha.1"
        files = {"Cargo.toml": b'[workspace.package]\nversion = "0.1.0-alpha.1"\n',
                 f"docs/releases/{version}.md": b"# Release notes for fixture\n"}
        for assets, _ in release.PACKAGE_SPECS.values():
            files.update({path: (path + "\n").encode() for path in assets.values()})
        for name, contents in files.items():
            path = repo / name
            path.parent.mkdir(exist_ok=True, parents=True)
            path.write_bytes(contents)

        def git(*args):
            return subprocess.check_output(["git", *args], cwd=repo, text=True, timeout=15).strip()

        git("init", "-q")
        git("-c", "core.autocrlf=false", "add", ".")
        git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "-qm", "fixture")
        revision = git("rev-parse", "HEAD")
        index = {"repository": GitHubFixture.repository, "source_commit": revision, "stage_run_id": "71",
                 "stage_run_attempt": 2, "artifacts": {name: {"id": i, "sha256": "1" * 64}
                                                     for i, name in enumerate(sorted(release.ACKNOWLEDGED), 100)}}
        packages = {}
        for name, (assets, binaries) in release.PACKAGE_SPECS.items():
            folder = incoming / (name + "-candidate")
            folder.mkdir()
            archive = folder / (name + ".tar.gz")
            contents = {member: files[path] for member, path in assets.items()}
            contents["SOURCE_REVISION"] = f"{revision}\n".encode()
            contents.update({f"bin/{binary}": b"fixture program bytes\n" for binary in binaries})
            hashes = {member: release.file_sha(value) for member, value in contents.items()}
            contents["SHA256SUMS"] = release.checksum_text({k: {"sha256": v} for k, v in hashes.items()})
            with tarfile.open(archive, "w:gz") as tar:
                for member, body in sorted(contents.items()):
                    entry = tarfile.TarInfo("./" + member)
                    entry.mode = 0o755 if member.startswith("bin/") else 0o644
                    entry.size = len(body)
                    tar.addfile(entry, BytesIO(body))
            digest = release.disk_sha(archive)
            (folder / (archive.name + ".sha256")).write_bytes(f"{digest}  {archive.name}\n".encode())
            packages[name] = {"filename": archive.name, "sha256": digest, "files_sha256": hashes}

        bench = json.loads((EVIDENCE / "m6-installed-gvisor-benchmark-46633913057.json").read_bytes())
        bench.update(source_commit=revision, candidate_files_sha256=packages[release.HOST]["files_sha256"])
        folder = incoming / "single-host-benchmark"
        folder.mkdir()
        benchmark = folder / release.BENCHMARK
        snapshot(benchmark, bench)
        claims = {name: {"sha256": "2" * 64, "verified_source_inputs": 1} for name in release.REPORTS}
        claims["retained"] = {"sha256": "3" * 64, "verified_kubernetes_receipts": len(release.M5_RECEIPTS)}
        claims["host-benchmark"]["sha256"] = release.disk_sha(benchmark)
        receipt = {"source_commit": revision, "release_version": version, "run_id": "71", "run_attempt": "2",
                   "result": "passed", "failures": [], "jobs": dict.fromkeys(release.JOBS, "success"),
                   "archives": packages, "reports": claims}
        path = incoming / "m6-stage-report.zip"
        with zipfile.ZipFile(path, "w") as archive:
            archive.writestr(release.STAGE_REPORT, json.dumps(receipt))
        index["artifacts"]["m6-stage-report"]["sha256"] = release.disk_sha(path)
        return repo, incoming, index

    def test_exact_archive_and_benchmark_are_promoted_after_draft_readback(self):
        with tempfile.TemporaryDirectory(prefix="gh-release-contract-") as folder:
            root = Path(folder)
            repo, incoming, index = self.prepare_fixture(root)
            output = root / "release"
            digest = release.prepare(repo, incoming, index, output)
            manifest, assets = release.load_payload(output, index["source_commit"], index["repository"], digest)
            self.assertEqual(manifest["stage_run_attempt"], 2)
            self.assertEqual(set(assets), release.SEAL_NAMES)
            for name in release.PACKAGE_SPECS:
                source = incoming / (name + "-candidate") / (name + ".tar.gz")
                self.assertEqual((output / source.name).read_bytes(), source.read_bytes())

            api = GitHubFixture(index["source_commit"])
            url = release.publish(api, output, index["source_commit"], digest)
            self.assertTrue(url.endswith("/v0.1.0-alpha.1"))
            self.assertFalse(api.record["draft"])
            self.assertTrue(api.record["prerelease"])
            self.assertEqual(api.writes, ["POST git/refs", "POST releases", "upload", "PATCH releases/113"])
            self.assertEqual(release.publish(api, output, index["source_commit"], digest), url)
            self.assertEqual(len(api.writes), 4)

            crossed = GitHubFixture(index["source_commit"])
            crossed.tag = {"ref": "refs/tags/v0.1.0-alpha.1", "object": {"sha": "7" * 40, "type": "commit"}}
            with self.assertRaisesRegex(ValueError, "does not point to the exact tested commit"):
                release.publish(crossed, output, index["source_commit"], digest)
            self.assertEqual(crossed.writes, [])

            corrupt = GitHubFixture(index["source_commit"], corrupt_upload=True)
            with self.assertRaisesRegex(ValueError, "release attachment differs"):
                release.publish(corrupt, output, index["source_commit"], digest)
            self.assertTrue(corrupt.record["draft"])
            self.assertNotIn("PATCH releases/113", corrupt.writes)

    def test_previous_attempt_and_changed_download_are_refused(self):
        with tempfile.TemporaryDirectory(prefix="gh-release-contract-") as folder:
            root = Path(folder)
            repo, incoming, index = self.prepare_fixture(root)
            earlier = {**index, "stage_run_attempt": 3}
            with self.assertRaisesRegex(ValueError, "M6 report did not pass"):
                release.prepare(repo, incoming, earlier, root / "wrong-attempt")
            self.assertFalse((root / "wrong-attempt").exists())
            benchmark = incoming / "single-host-benchmark" / release.BENCHMARK
            with benchmark.open("ab") as file:
                file.write(b"\n")
            with self.assertRaisesRegex(ValueError, "benchmark differs"):
                release.prepare(repo, incoming, index, root / "wrong-payload")
            self.assertFalse((root / "wrong-payload").exists())


if __name__ == "__main__":
    unittest.main()
