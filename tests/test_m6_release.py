"""Exercise promotion boundaries with fixture bytes and a readback test double."""
from copy import deepcopy
from io import BytesIO
import json
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile
from uuid import UUID

import nvidia_stage_report as nvidia

import m6_release as release
import release_distribution as distribution


MILESTONE_RECEIPTS = Path(__file__).resolve().parent / "fixtures" / "milestone-receipts"


def snapshot(path, payload):
    path.write_text(json.dumps(payload), encoding="utf-8")


class CompatibilityBaseline(unittest.TestCase):
    def test_withdrawn_baseline_uses_source_until_a_newer_release_exists(self):
        with tempfile.TemporaryDirectory() as stage:
            repo = Path(stage)
            (repo / "packaging").mkdir()
            history = repo / "packaging/releases.json"
            retired = {"version": "0.2.0-alpha.1", "source_commit": "1" * 40}
            published = {"version": "0.2.0-alpha.2", "source_commit": "2" * 40, "manifest_sha256": "3" * 64}
            snapshot(history, {"published": [], "retired": [retired]})
            self.assertEqual(distribution.compatibility_baseline("0.2.0-alpha.2", repo), retired)
            snapshot(history, {"published": [published], "retired": [retired]})
            self.assertEqual(distribution.compatibility_baseline("0.2.0-alpha.3", repo), published)

    def test_candidates_use_the_latest_older_published_release(self):
        with tempfile.TemporaryDirectory() as stage:
            repo = Path(stage)
            (repo / "packaging").mkdir()
            entries = [{"version": "0.2.0-alpha.9", "source_commit": "1" * 40, "manifest_sha256": "2" * 64},
                       {"version": "0.2.0-alpha.10", "source_commit": "3" * 40, "manifest_sha256": "4" * 64},
                       {"version": "0.2.0", "source_commit": "5" * 40, "manifest_sha256": "6" * 64}]
            history = repo / "packaging/releases.json"
            snapshot(history, {"published": entries})
            self.assertEqual(distribution.compatibility_baseline("0.2.0-alpha.10", repo), entries[0])
            self.assertEqual(distribution.compatibility_baseline("0.2.0", repo), entries[1])
            self.assertEqual(distribution.compatibility_baseline("0.2.1-alpha.1", repo), entries[2])
            entries[2].pop("manifest_sha256")
            snapshot(history, {"published": entries})
            with self.assertRaisesRegex(ValueError, "invalid published release identity"):
                distribution.compatibility_baseline("0.2.1-alpha.1", repo)

    def test_a_substituted_published_wheel_is_rejected(self):
        with tempfile.TemporaryDirectory() as stage:
            folder = Path(stage)
            version = "0.1.0-alpha.2"
            revision = "a" * 40
            name = distribution.wheel(version)
            manifest = folder / "manifest.json"
            snapshot(manifest, {"format": 2, "repository": "mark0-cn/GoldenHoop", "version": version,
                                "source_commit": revision, "files": {name: {"sha256": "b" * 64}}})

            def download(*args, **kwargs):
                target = args[args.index("--output") + 1]
                target.write_bytes(manifest.read_bytes() if target.suffix == ".json" else b"different wheel")

            with patch.object(distribution, "run", side_effect=download), \
                 self.assertRaisesRegex(ValueError, "previous SDK package digest changed"):
                distribution.download_previous({"version": version, "source_commit": revision,
                                                "manifest_sha256": release.disk_sha(manifest)}, folder)


class GitHubFixture:
    repository = "fixture/goldenhoop"

    def __init__(self, revision, corrupt_upload=False):
        self.revision = revision
        self.base = revision
        self.branch = ""
        self.main_comparison = None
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
            return {"ref": "refs/heads/main", "object": {"sha": self.base, "type": "commit"}}
        if self.branch and path == "git/ref/heads/" + self.branch:
            return {"ref": "refs/heads/" + self.branch, "object": {"sha": self.revision, "type": "commit"}}
        if path.startswith("compare/") and self.main_comparison:
            return self.main_comparison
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
    def prepare_fixture(self, root, version="0.1.0-alpha.1", ship_sdks=False):
        repo, incoming = root / "checkout", root / "incoming"
        for folder in (repo, incoming):
            folder.mkdir()
        files = {"Cargo.toml": f'[workspace.package]\nversion = "{version}"\n'.encode(),
                 f"docs/releases/{version}.md": b"# Release notes for fixture\n"}
        if ship_sdks:
            files["Cargo.toml"] += b"\n[workspace.metadata.goldenhoop]\ndistribution = 2\n"
        for assets, _ in release.PACKAGE_SPECS.values():
            files.update({path: (path + "\n").encode() for path in assets.values()})
        if nvidia.needs_nvidia(version):
            files.update({path: (path + "\n").encode() for path in nvidia.RUN_SOURCE})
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

        bench = json.loads((MILESTONE_RECEIPTS / "m6-installed-gvisor-benchmark-46633913057.json").read_bytes())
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
        if ship_sdks:
            root = incoming / distribution.ARTIFACT
            root.mkdir()
            assets = distribution.files(version)
            for name in assets:
                item = root / name
                if name.endswith(".spdx.json"):
                    snapshot(item, {"spdxVersion": "SPDX-2.3", "packages": [{"name": "fixture"}]})
                else:
                    item.write_bytes((name + "\n").encode())
            snapshot(root / distribution.RECEIPT, {
                "format": 1, "source_commit": revision, "version": version,
                "run_id": "71", "run_attempt": "2",
                "host_archive_sha256": packages[release.HOST]["sha256"],
                "previous_sdk_source": distribution.compatibility_baseline(version)["source_commit"],
                "profile": "local-runc-dev",
                "cleanup": "complete", "image_id": "sha256:" + "d" * 64,
                "clients": ["python_previous", "python_candidate", "rust_previous", "rust_candidate"],
                "files": {name: release.disk_sha(root / name) for name in assets},
            })
            receipt["distribution_sha256"] = release.disk_sha(root / distribution.RECEIPT)
            index["artifacts"][distribution.ARTIFACT] = {"id": 555, "sha256": "5" * 64}
        path = incoming / release.STAGE_ZIP
        with zipfile.ZipFile(path, "w") as archive:
            archive.writestr(release.STAGE_REPORT, json.dumps(receipt))
        index["artifacts"][release.STAGE_ARTIFACT]["sha256"] = release.disk_sha(path)
        return repo, incoming, index

    def test_distribution_binds_the_exact_cold_install_to_promotion(self):
        with tempfile.TemporaryDirectory(prefix="gh-distribution-contract-") as folder:
            root = Path(folder)
            version = "0.1.0-alpha.2"
            repo, incoming, index = self.prepare_fixture(root, version, ship_sdks=True)
            output = root / "release"
            digest = release.prepare(repo, incoming, index, output)
            manifest, assets = release.load_payload(output, index["source_commit"], index["repository"], digest)
            self.assertEqual(manifest["format"], 2)
            self.assertEqual(set(assets), release.required_assets(version, True)[1])

            bundle = incoming / distribution.ARTIFACT
            changed = bundle / distribution.wheel(version)
            changed.write_bytes(b"new wheel bytes")
            cut = bundle / distribution.RECEIPT
            spoofed = json.loads(cut.read_bytes())
            spoofed["files"][changed.name] = release.disk_sha(changed)
            snapshot(cut, spoofed)
            with self.assertRaisesRegex(ValueError, "differs from the combined stage report"):
                release.prepare(repo, incoming, index, root / "spoofed")
            self.assertFalse((root / "spoofed").exists())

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

    def test_promotion_tags_only_the_verified_candidate_even_after_main_advances(self):
        with tempfile.TemporaryDirectory(prefix="gh-candidate-release-") as folder:
            root = Path(folder)
            repo, incoming, index = self.prepare_fixture(root)
            revision = index["source_commit"]
            base, approval = "a" * 40, "b" * 40
            branch = "release-candidates/v0.1.0-alpha.1/33-1"
            index.update(base_commit=base, candidate_branch=branch, approval_commit=approval)
            output = root / "release"
            digest = release.prepare(repo, incoming, index, output)
            api = GitHubFixture(revision)
            api.branch = branch
            api.base = "c" * 40  # main is newer than both the candidate base and its approval
            api.run.update(path=release.RELEASE, head_branch=branch, display_title="Acceptance: release",
                           actor={"login": "github-actions[bot]"})
            with self.assertRaisesRegex(ValueError, "expected a successful Acceptance"):
                release.stage_identity(api.run, api.repository, revision, str(api.run["id"]))
            for overrides in ({"head_branch": "main"}, {"display_title": "Release v0.1.0-alpha.1"},
                              {"actor": {"login": "someone-else"}}):
                with self.subTest(overrides=overrides), self.assertRaisesRegex(ValueError, "does not belong"):
                    release.stage_identity({**api.run, **overrides}, api.repository, revision, str(api.run["id"]), branch)
            api.main_comparison = {"status": "diverged", "merge_base_commit": {"sha": base}}
            with self.assertRaisesRegex(ValueError, "no longer contains"):
                release.publish(api, output, revision, digest, base=base, branch=branch, approval=approval)
            self.assertEqual(api.writes, [])
            api.main_comparison = {"status": "ahead", "merge_base_commit": {"sha": approval}}
            release.publish(api, output, revision, digest, base=base, branch=branch, approval=approval)
            self.assertEqual(api.tag["object"]["sha"], revision)
            self.assertNotEqual(api.base, revision)

    def test_previous_attempt_and_changed_download_are_refused(self):
        with tempfile.TemporaryDirectory(prefix="gh-release-contract-") as folder:
            root = Path(folder)
            repo, incoming, index = self.prepare_fixture(root)
            earlier = {**index, "stage_run_attempt": 3}
            with self.assertRaisesRegex(ValueError, "acceptance report did not pass"):
                release.prepare(repo, incoming, earlier, root / "wrong-attempt")
            self.assertFalse((root / "wrong-attempt").exists())
            benchmark = incoming / "single-host-benchmark" / release.BENCHMARK
            with benchmark.open("ab") as file:
                file.write(b"\n")
            with self.assertRaisesRegex(ValueError, "benchmark differs"):
                release.prepare(repo, incoming, index, root / "wrong-payload")
            self.assertFalse((root / "wrong-payload").exists())

    def test_stable_promotion_requires_the_signed_exact_hardware_reports(self):
        with tempfile.TemporaryDirectory(prefix="gh-nvidia-release-contract-") as folder:
            root = Path(folder)
            repo, incoming, index = self.prepare_fixture(root, "1.0.0")
            revision = index["source_commit"]
            with self.assertRaisesRegex(ValueError, "require signed physical NVIDIA"):
                release.prepare(repo, incoming, index, root / "no-hardware")
            self.assertFalse((root / "no-hardware").exists())
            with zipfile.ZipFile(incoming / release.STAGE_ZIP) as archive:
                candidate = json.loads(archive.read(release.STAGE_REPORT))["archives"][release.KUBE]
            report = synthetic_nvidia_report(repo, index, candidate)
            lab = signing_key(root / "lab")
            stranger = signing_key(root / "other")
            raw = json.dumps(report).encode()
            signature = sign(root / "report", raw, root / "lab")
            changed = nvidia.pack_evidence(raw + b"\n", signature)
            with self.assertRaisesRegex(ValueError, "signature did not match"):
                release.prepare(repo, incoming, index, root / "changed", changed, lab)
            old = json.dumps({**report, "m6_stage_attempt": 1}).encode()
            packet = nvidia.pack_evidence(old, sign(root / "old", old, root / "lab"))
            with self.assertRaisesRegex(ValueError, "exact source, run attempts or package"):
                release.prepare(repo, incoming, index, root / "old-attempt", packet, lab)
            no_device = json.loads(raw)
            no_device["lifecycle"]["private"]["allocated"]["cuda"]["devices"] = []
            bad = json.dumps(no_device).encode()
            packet = nvidia.pack_evidence(bad, sign(root / "empty-device", bad, root / "lab"))
            with self.assertRaisesRegex(ValueError, "no positive CUDA allocation"):
                release.prepare(repo, incoming, index, root / "no-device", packet, lab)
            wrong_guard = json.loads(raw)
            wrong_guard["admission"]["receipt"]["outcomes"]["gpu_on_guard"] = "accepted"
            bad = json.dumps(wrong_guard).encode()
            packet = nvidia.pack_evidence(bad, sign(root / "wrong-guard", bad, root / "lab"))
            with self.assertRaisesRegex(ValueError, "server admission or original device-binding"):
                release.prepare(repo, incoming, index, root / "unverified-admission", packet, lab)

            output = root / "stable"
            digest = release.prepare(repo, incoming, index, output, nvidia.pack_evidence(raw, signature), lab)
            manifest, assets = release.load_payload(output, revision, index["repository"], digest)
            self.assertEqual(manifest["nvidia_pool"]["devices"], 1)
            self.assertEqual(set(assets), release.SEAL_NAMES | {nvidia.REPORT, nvidia.SIGNATURE})
            self.assertEqual((output / nvidia.REPORT).read_bytes(), raw)
            self.assertEqual((output / nvidia.SIGNATURE).read_bytes(), signature)
            api = GitHubFixture(revision)
            with self.assertRaisesRegex(ValueError, "signature did not match"):
                release.publish(api, output, revision, digest, stranger)
            self.assertEqual(api.writes, [])
            url = release.publish(api, output, revision, digest, lab)
            self.assertTrue(url.endswith("/v1.0.0"))
            self.assertFalse(api.record["prerelease"])
            self.assertEqual(api.writes, ["POST git/refs", "POST releases", "upload", "PATCH releases/113"])


def signing_key(path):
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(path)],
                   check=True, capture_output=True, timeout=15)
    return " ".join(path.with_suffix(".pub").read_text(encoding="ascii").split()[:2])


def sign(path, raw, key):
    path.write_bytes(raw)
    subprocess.run(["ssh-keygen", "-Y", "sign", "-f", str(key), "-n", nvidia.NAMESPACE, str(path)],
                   check=True, capture_output=True, timeout=15)
    return path.with_suffix(".sig").read_bytes()


def synthetic_nvidia_report(repo, index, candidate):
    """Software shapes for testing promotion, deliberately no hardware attestation."""
    number = iter(range(1, 250))
    def identity():
        return str(UUID(int=next(number)))
    installation, namespace, runtime_class, device = (identity() for _ in range(4))
    node, image, date = "fixture-gpu", "example.invalid/goldenhoop@sha256:" + "f" * 64, "2026-12-02T00:00:00Z"

    def work(count, sandbox):
        challenge = identity()
        seed = UUID(challenge).int
        output = (seed * 1664525 + 1013904223) & ((1 << 32) - 1)
        execution = {"id": identity(), "sandbox_id": sandbox, "state": "succeeded", "exit_code": 0,
                     "cleanup": "complete", "output_truncated": False, "started_at": date, "finished_at": date}
        return {"execution": execution, "cuda": {"protocol": 1, "challenge": challenge,
                "devices": [{"id": device, "result": output}] if count else []}}

    def trial(count, public):
        sandbox = identity()
        alloc = {"installationId": installation, "namespaceUid": namespace,
                 "allocationUid": identity(), "submissionId": identity()}
        native = {"nodeName": node, "podUid": identity(), "containerId": f"{next(number):064x}",
                  "runtimeId": f"{next(number):064x}", "certificateSha256": "1" * 64}
        exit_receipt = {"podUid": native["podUid"], "exit": {"nodeName": node,
                        "containerId": native["containerId"], "finishedAt": date}}
        observed = {"sandboxId": sandbox, "allocation": alloc, "native": native, "podTermination": exit_receipt}
        if not public:
            return {**observed, **work(count, str(UUID(int=0)))}
        observed["gpuCount"] = count or None
        return {"original": {**observed, "podTermination": None}, "collected": observed,
                "createOperation": identity(), "terminationOperation": identity(), "delayedCreateKeptOriginal": True,
                **work(count, sandbox)}

    def private():
        return {"protocol": 1, "finishedAt": date, "image": image, "node": node, "installationId": installation,
                "namespace": "gpu-fixture", "namespaceUid": namespace, "runtimeClass": "fixture-runsc",
                "runtimeClassUid": runtime_class, "zero": trial(0, False), "allocated": trial(1, False),
                "reallocated": trial(1, False)}

    revision = index["source_commit"]
    sources = release.git_hashes(repo, revision, nvidia.RUN_SOURCE)
    binding = {"result": "passed", "source_commit": revision, "candidate_archive_sha256": candidate["sha256"],
               "checker_sha256": candidate["files_sha256"][nvidia.CHECKER]}
    ctl = candidate["files_sha256"][nvidia.CONTROL]
    def processes(pid):
        return {"api": {"pid": 10, "start_ticks": 100, "sha256": ctl},
                "worker": {"pid": pid, "start_ticks": 100 + pid, "sha256": ctl}}
    lifecycle = {**binding, "contract": "kubernetes-nvidia-public-lifecycle",
                 "source_files_sha256": {path: sources[path] for path in nvidia.BASE_SOURCE},
                 "private": private(), "processes": processes(11),
                 "profile": {"id": "kubernetes-gvisor", "placement": "kubernetes", "isolation": "gvisor",
                             "availability": "available", "capabilities": ["commands", "gpu"]},
                 "invalid_counts_refused": [0, 17], "gpu_denied_by_feature_ceiling": True,
                 "zero": trial(0, True), "allocated": trial(1, True), "reallocated": trial(1, True)}
    holder = trial(1, True)
    allocation = holder["original"]["sandboxId"]
    before, after = work(1, allocation), work(1, allocation)
    recovery = {**binding, "contract": "kubernetes-nvidia-recovery",
                "source_files_sha256": {path: sources[path] for path in nvidia.RECOVERY_SOURCE},
                "private": private(), "initial": processes(12), "recovered": processes(13), "after_drain": processes(14),
                "exhaustion": {"scheduler": {"runtimeClass": "fixture-runsc", "gpuRequest": 1, "phase": "Pending",
                               "condition": "Unschedulable", "shortage": "nvidia.com/gpu",
                               "allocationUid": identity(), "podUid": identity()},
                               "pod_and_allocation_absent": True, "sandbox_id": identity(),
                               "create_operation": identity(), "termination_operation": identity()},
                "holder": holder, "fresh_after_drain": trial(1, True), "worker_crash_exit_status": -9,
                "original_execution": before["execution"], "original_cuda": before["cuda"],
                "recovered_execution": after["execution"], "recovered_cuda": after["cuda"],
                "new_gpu_disabled_on_recovery": True}
    verified_scope = lifecycle["private"]
    admission = {key: verified_scope[key] for key in (
        "installationId", "namespace", "namespaceUid", "runtimeClass", "runtimeClassUid", "image",
    )}
    admission.update(protocol=1, maxDevices=1, kubernetesVersion="v1.36.4",
                     outcomes={"original_gpu_pod": "accepted_with_gate", "cpu_only_pod": "accepted_without_devices",
                               "allocation_above_limit": "admission_denied", "pod_above_limit": "admission_denied",
                               "gpu_on_guard": "admission_denied", "missing_gpu_binding": "denied_before_scheduling",
                               "dry_run_objects_absent": "confirmed"})
    return {**binding, "contract": "goldenhoop-nvidia-stage", "repository": index["repository"],
            "source_files_sha256": sources, "m6_stage_run": "71", "m6_stage_attempt": 2, "image": image,
            "admission": {"operator_sha256": candidate["files_sha256"][nvidia.OPERATOR], "receipt": admission},
            "lifecycle": lifecycle, "recovery": recovery}


if __name__ == "__main__":
    unittest.main()
