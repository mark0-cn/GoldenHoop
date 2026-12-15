"""Check the package importer before any APT or service command can run."""

import hashlib
from datetime import datetime, timezone
import importlib.util
import io
import json
import os
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch
from installer_dependency_release import LEGACY_VARIANTS as VARIANTS, label, passes, successful_execution
import m6_release


path = Path(__file__).resolve().parents[1] / "packaging/installer/offline_deps.py"
spec = importlib.util.spec_from_file_location("installer_offline_test", path)
deps = importlib.util.module_from_spec(spec)
spec.loader.exec_module(deps)


class OfflineBundleTest(unittest.TestCase):
    def setUp(self):
        owner = tempfile.TemporaryDirectory()
        self.addCleanup(owner.cleanup)
        self.root = Path(owner.name)
        self.release = "0.1.0-beta.3"
        self.package = "docker.io_1.0_amd64.deb"
        self.files = {"Packages": b"metadata", "gvisor.tar.bz2": b"upstream-bytes",
                      self.package: b"test-package"}

    def bundle(self, *, manifest_update=None, all_files=None, symlink=None):
        archive = self.root / "dependencies.tgz"
        manifest = {"format": 1, "release": self.release, "ubuntu": "22.04", "arch": "amd64",
                    "mode": "docker", "apt_snapshot": "20261209T120000Z", "base_status_sha256": "1" * 64,
                    "files": {name: {"size": len(v), "sha256": hashlib.sha256(v).hexdigest()}
                              for name, v in self.files.items()}}
        manifest.update(manifest_update or {})
        def add(tar, name, value):
            field = tarfile.TarInfo(name)
            if name == symlink:
                field.type, field.linkname = tarfile.SYMTYPE, "../target"
                tar.addfile(field)
                return
            field.size = len(value)
            tar.addfile(field, io.BytesIO(value))

        with tarfile.open(archive, "w:gz") as tar:
            add(tar, "manifest.json", json.dumps(manifest).encode())
            for name, value in self.files.items() if all_files is None else all_files:
                add(tar, name, value)
        dest = self.root / "unpacked"
        dest.mkdir(mode=0o700)
        return archive, dest

    def test_exact_archive_layout_and_platform(self):
        arc, dest = self.bundle()
        result = deps.unpack(arc, deps.sha256(arc), dest, self.release, "22.04")
        self.assertEqual(result["mode"], "docker")
        self.assertEqual({name: (dest / name).read_bytes() for name in self.files}, self.files)

    def test_archive_fallback_must_identify_all_authenticated_suites(self):
        provenance = dict(base="https://archive.ubuntu.com/ubuntu/", requested_snapshot="20261209T120000Z",
                          inrelease_sha256={s: str(i) * 64 for i, s in enumerate(("jammy", "jammy-updates", "jammy-security"))})
        doc = {"format": 2, "release": self.release, "ubuntu": "22.04", "arch": "amd64", "mode": "docker",
               "apt_archive": provenance, "base_status_sha256": "a" * 64,
               "files": {n: {"size": len(v), "sha256": hashlib.sha256(v).hexdigest()} for n, v in self.files.items()}}
        manifest = self.root / "manifest.json"
        manifest.write_text(json.dumps(doc))
        self.assertEqual(deps.read_manifest(manifest, self.release, "22.04"), doc)
        for broken in ({**doc, "apt_snapshot": "20261209T120000Z"},
                       {**doc, "apt_archive": dict(provenance, base="https://other.example/")},
                       {**doc, "apt_archive": dict(provenance, inrelease_sha256={"jammy": "a" * 64})},
                       {**doc, "apt_archive": dict(provenance, requested_snapshot="now")},
                       {**doc, "format": 1}, {**doc, "format": True}):
            manifest.write_text(json.dumps(broken))
            with self.assertRaises(ValueError):
                deps.read_manifest(manifest, self.release, "22.04")

    def test_apt_diagnosis_does_not_print_sensitive_upstream_text(self):
        private = "https://private:password@mirror.invalid/test"
        transient = deps.AptFailure(("update",), 100, "Failed to fetch "+private+" 503 Service Unavailable")
        self.assertTrue(transient.transient)
        self.assertIn("HTTP 503", str(transient))
        self.assertNotIn("password", str(transient))
        for issue in ("NO_PUBKEY", "Hash Sum mismatch", "Certificate verification failed", "Bad signature"):
            self.assertFalse(deps.AptFailure(("update",), 100, issue+" 503 Service Unavailable").transient)
        missing = deps.AptFailure(("-s", "install"), 100, "E: Unable to locate package docker.io")
        self.assertFalse(missing.transient)
        self.assertEqual(missing.phase, "resolve")
        self.assertIn("解析软件包依赖", str(missing))
        self.assertIn("docker.io", str(missing))

    @unittest.skipUnless(os.name == "posix", "Linux-only installer imports")
    def test_retry_only_opted_in_for_transport_failures_and_fresh_lists(self):
        module = Path(__file__).resolve().parents[1] / "scripts/prepare_installer_offline.py"
        loader = importlib.util.spec_from_file_location("prepare_offline_fixture", module)
        builder = importlib.util.module_from_spec(loader)
        loader.loader.exec_module(builder)
        baseline = self.root / "target.status"
        baseline.write_text("Package: jq\nStatus: install ok installed\n")
        source = "20261209T120000Z"
        seen = []

        def fake(env, *args):
            apt_root = Path(env["APT_CONFIG"]).parent
            seen.append((apt_root.name, args))
            self.assertIn('APT::Update::Error-Mode "any"', (apt_root / "apt.conf").read_text())
            conf = (apt_root / "sources.list").read_text()
            self.assertIn("signed-by=", conf)
            if apt_root.name == "apt-snapshot":
                self.assertIn("snapshot.ubuntu.com", conf)
                (apt_root / "cache" / "stale_1.0_all.deb").write_bytes(b"unused")
                raise builder.AptFailure(args, 100, "503 Service Unavailable")
            self.assertIn("https://archive.ubuntu.com/ubuntu/", conf)
            self.assertNotIn("trusted=yes", conf)
            if args == ("update",):
                for pocket in ("jammy", "jammy-updates", "jammy-security"):
                    (apt_root / "lists" / ("mock_dists_"+pocket+"_InRelease")).write_text(pocket)
            if "--download-only" in args:
                self.assertNotIn("jq", args)
                (apt_root / "cache" / self.package).write_bytes(b"verified fixture")
            return ""

        with (patch.object(builder, "KEYRING", baseline), patch.object(builder, "apt", fake),
              patch.object(builder.subprocess, "check_output", return_value="Package: docker.io")):
            strict = self.root/"strict"
            strict.mkdir()
            with self.assertRaises(builder.AptFailure):
                builder.packages(strict, baseline, "jammy", source, "docker")
            self.assertFalse((strict/"apt-archive").exists())
            repo, metadata = builder.packages(self.root, baseline, "jammy", source, "docker", allow_archive=True)
            self.assertEqual(metadata["format"], 2)
            self.assertNotIn("apt_snapshot", metadata)
            self.assertEqual(set(p.name for p in repo.iterdir()), {self.package, "Packages"})
            self.assertEqual(seen[-1][0], "apt-archive")
        with patch.object(builder, "signed_packages", side_effect=builder.AptFailure(("update",), 100, "NO_PUBKEY")) as call:
            with self.assertRaises(builder.AptFailure):
                builder.packages(self.root, baseline, "jammy", source, "docker", allow_archive=True)
            self.assertEqual(call.call_count, 1)

    def test_outer_digest_verified_before_writing(self):
        arc, dest = self.bundle()
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            deps.unpack(arc, "b" * 64, dest, self.release, "22.04")
        self.assertFalse(any(dest.iterdir()))

    def test_extracts_verified_private_copy_even_if_original_changes(self):
        arc, dest = self.bundle()
        checksum = deps.sha256(arc)
        original = tarfile.open

        def replace(*args, **kwargs):
            arc.write_bytes(b"new bytes from an untrusted path")
            return original(*args, **kwargs)

        with patch.object(tarfile, "open", side_effect=replace):
            deps.unpack(arc, checksum, dest, self.release, "22.04")
        self.assertEqual((dest / self.package).read_bytes(), self.files[self.package])

    @unittest.skipUnless(os.name == "posix", "Unix private directory ownership")
    def test_rejects_shared_staging_directory(self):
        arc, dest = self.bundle()
        dest.chmod(0o755)
        with self.assertRaisesRegex(ValueError, "独占"):
            deps.unpack(arc, deps.sha256(arc), dest, self.release, "22.04")

    def test_rejects_wrong_system_selection(self):
        arc, dest = self.bundle()
        with self.assertRaisesRegex(ValueError, "系统"):
            deps.unpack(arc, deps.sha256(arc), dest, self.release, "24.04")

    def test_rejects_file_mismatch_and_traversal(self):
        for case in ("changed", "path", "symlink", "duplicate", "missing"):
            with self.subTest(case=case), tempfile.TemporaryDirectory(dir=self.root) as subdir:
                original, self.root = self.root, Path(subdir)
                try:
                    known = list(self.files.items())
                    cases = {"changed": [*known[:-1], (self.package, b"wrong-length")],
                             "path": [("x/../../target", b"injected"), *known],
                             "duplicate": [*known, known[0]], "missing": known[:-1], "symlink": known}
                    arc, dest = self.bundle(all_files=cases[case], symlink=self.package if case == "symlink" else None)
                    with self.assertRaises(ValueError):
                        deps.unpack(arc, deps.sha256(arc), dest, self.release, "22.04")
                    self.assertFalse((original / "target").exists())
                finally:
                    self.root = original

    def test_apt_simulation_blocks_any_upgrade_and_remove(self):
        for text in ("Remv openssl [3.0]", "Inst docker.io [28] (29 Ubuntu:22.04)"):
            with self.subTest(text=text), self.assertRaises(ValueError):
                deps.check_plan(text)
        deps.check_plan("Inst docker.io (29 Ubuntu:22.04)\nConf docker.io (29 Ubuntu:22.04)")

    def test_promotion_requires_the_installer_and_the_real_docker_probe(self):
        item = {"mode": "docker", "sha256": "a" * 64, "image_sha256": "b" * 64}
        report = {"mode": "docker", "result": "passed", "cold_and_offline": True,
                  "automatic_dependency_selection": True, "archive_sha256": item["sha256"],
                  "vm_image_sha256": item["image_sha256"], "entry_sha256": "c" * 64,
                  "network": "qemu-user-restrict-ipv4", "runtime": "runsc",
                  "write_read_execute": True, "installation_preserved": True,
                  "sandbox": "ad55f916-a99c-4934-87b7-f88f58c37ce3", "cleanup": "complete"}
        passes(item, report, report["entry_sha256"])
        for field, value in (("archive_sha256", "d" * 64), ("entry_sha256", "e" * 64), ("runtime", "runc"),
                             ("automatic_dependency_selection", False), ("write_read_execute", False), ("cleanup", "pending")):
            with self.subTest(field=field), self.assertRaises(ValueError):
                passes(item, {**report, field: value}, report["entry_sha256"])

    def test_retained_job_uses_the_original_execution_and_artifact_window(self):
        first = datetime(2026, 12, 11, 2, 1, tzinfo=timezone.utc)
        second = datetime(2026, 12, 11, 3, 1, tzinfo=timezone.utc)
        title = "Prepare offline dependency pack / docker / 22.04"
        job = {"id": 7, "name": "Affected checks / " + title, "run_id": 2, "head_sha": "a" * 40,
               "run_attempt": 1, "started_at": "2026-12-11T02:03:22Z", "completed_at": "2026-12-11T02:08:24Z",
               "status": "completed", "conclusion": "success"}
        retained = {**job, "run_attempt": 2, "id": 8}
        actual, start, end = successful_execution([retained, job], {1: first, 2: second}, 2, job["head_sha"], title)
        self.assertTrue(start < end < second)
        self.assertEqual(actual["id"], 7)
        with self.assertRaisesRegex(ValueError, "matching execution"):
            successful_execution([retained], {1: first, 2: second}, 2, job["head_sha"], title)

    def test_publication_checks_each_offline_pack_against_the_vm_result(self):
        content, expected = m6_release.required_assets(self.release, 5)
        for name in content:
            (self.root / name).write_text(name)
        files = m6_release.digest_files(self.root, content)
        report = {label(ubuntu, mode): {"job_id": i + 2, "artifact_id": i + 12, "attempt": 1,
                                      "report_sha256": "a" * 64,
                                      "pack_sha256": files[deps.filename(self.release, ubuntu, mode)]["sha256"]}
                  for i, (ubuntu, mode) in enumerate(VARIANTS)}
        manifest = {"format": 5, "source_commit": "a" * 40, "repository": "mark0-cn/GoldenHoop",
                    "version": self.release, "tag": "v" + self.release, "files": files,
                    "offline_acceptance": report}
        path = self.root / m6_release.MANIFEST

        def seal():
            path.write_text(json.dumps(manifest, sort_keys=True))
            (self.root / m6_release.SUMS).write_bytes(m6_release.checksum_text(
                m6_release.digest_files(self.root, expected - {m6_release.SUMS})))
            return deps.sha256(path)

        m6_release.load_payload(self.root, manifest["source_commit"], manifest["repository"], seal())
        report[label(*VARIANTS[0])]["pack_sha256"] = "d" * 64
        with self.assertRaisesRegex(ValueError, "acceptance summary"):
            m6_release.load_payload(self.root, manifest["source_commit"], manifest["repository"], seal())


if __name__ == "__main__":
    unittest.main()
