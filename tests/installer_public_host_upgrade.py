"""Recover real data and upgrade from the signed public beta.3 host bundle."""

import argparse
import json
import os
from pathlib import Path
import stat
import tempfile
import traceback

from installer_external_recovery_fixture import observe_outage, private_port
from installer_upgrade_inputs import BASELINE, binary_version, read_projection, read_published, write_json
from single_host_install_contract import API, ARTIFACTS, CLI, UNITS, WORKER, absent, digest, record_file
from single_host_version_upgrade_contract import DAEMON, VersionUpgrade, replace, sidecars_absent


class PublicHostUpgrade(VersionUpgrade):
    baseline_schema = 33
    legacy_startup = False

    def directory_layout(self):
        self.bundle_root = self.stage_package()
        sysusers = "sysusers.d/goldenhoop.conf"
        assert self.report["published"]["files"][sysusers] == self.report["candidate_files_sha256"][sysusers]

    def set_services(self, *, legacy):
        if self.started:
            assert sidecars_absent() and all(
                self.status(name, "MainPID") == "0" and self.status(name, "ActiveState") == "inactive"
                for name in UNITS)
        root = self.args.published / "bundle" if legacy else self.bundle_root
        expected = self.report["published"]["files"] if legacy else self.report["candidate_files_sha256"]
        for relative, path in (("bin/goldenhoopd", DAEMON), ("bin/goldenhoop", CLI)):
            assert digest(root / relative) == expected[relative]
            self.owned[path] = replace(path, self.owned[path], root / relative)
            assert digest(path) == expected[relative]
        for name, path in UNITS.items():
            native = root / "systemd" / name
            assert digest(native) == expected[f"systemd/{name}"]
            assert b"\nType=notify\nNotifyAccess=main\n" in native.read_bytes()
            self.units[name] = replace(path, self.units[name], native)
            assert digest(path) == expected[f"systemd/{name}"]

    def begin(self, *, legacy):
        expected = BASELINE if legacy else self.report["projection"]["test_version"]
        version = binary_version(DAEMON, "goldenhoopd", expected)
        binary_version(CLI, "goldenhoop", expected)
        result = super().begin(legacy=legacy)
        assert all(self.status(unit, "Type") == "notify" for unit in (API, WORKER))
        return {**result, "binary_version": version, "cli_sha256": digest(CLI), "systemd_type": "notify"}

    def check_schema_compatibility(self, output, scratch):
        # beta.3 already uses schema 33. The old version is restored from the
        # pre-admission backup, never tested against state written by the candidate.
        self.report["database_schema_changed"] = self.baseline_schema != self.candidate_schema

    def backup_artifact(self, blob, scratch):
        assert sidecars_absent() and all(self.status(unit, "MainPID") == "0" for unit in UNITS)
        assert blob.resolve(strict=True).is_relative_to(ARTIFACTS.resolve(strict=True))
        original = blob.lstat()
        assert stat.S_ISREG(original.st_mode) and original.st_nlink == 1 and 0 < original.st_size < 1024**2
        backup = scratch / "retained-artifact.backup"
        record_file(backup, blob.read_bytes(), 0o600)
        assert digest(backup) == digest(blob)
        self.report["pre_admission_api_stopped"] = observe_outage(private_port(self.address, "http"))
        self.report["local_artifact_backup_sha256"] = digest(backup)
        return original

    def restore_artifact(self, blob, original, scratch):
        assert sidecars_absent() and all(self.status(unit, "MainPID") == "0" for unit in UNITS)
        backup = scratch / "retained-artifact.backup"
        expected = self.report["local_artifact_backup_sha256"]
        with blob.open("rb") as prior:
            current = os.fstat(prior.fileno())
            assert (current.st_dev, current.st_ino, current.st_nlink) == (original.st_dev, original.st_ino, 1)
            assert digest(blob) == digest(backup) == expected
            blob.unlink()
            assert absent(blob), "the old blob must be absent before restoring"
            record_file(blob, backup.read_bytes(), stat.S_IMODE(original.st_mode))
            os.chown(blob, original.st_uid, original.st_gid)
            restored = blob.lstat()
            assert restored.st_ino != original.st_ino and digest(blob) == expected
        self.report["local_artifact_restored_from_backup"] = True
        return restored

    def remove_baseline_helper(self):
        # The published bundle is installed with its native systemd units.
        pass


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for path in ("bundle", "published", "projection", "scratch", "output"):
        parser.add_argument("--" + path, type=Path, required=True)
    for key in ("source-commit", "image", "owner"):
        parser.add_argument("--" + key, required=True)
    args = parser.parse_args()
    run, attempt = (os.environ[name] for name in ("GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"))
    assert __debug__ and os.geteuid() == 0 and os.environ.get("GITHUB_ACTIONS") == "true"
    assert os.environ.get("GH_TEST_RUNNER") == "github-hosted" and run.isdecimal() and attempt.isdecimal()
    assert args.owner == f"{run}-{attempt}"
    report = {"result": "failed", "cleanup": "unknown", "phase": "verification",
              "run_id": int(run), "run_attempt": int(attempt), "source_commit": args.source_commit,
              "scope": "published host to newer test candidate; actual systemd and Docker gVisor"}
    install = PublicHostUpgrade(args, report)
    try:
        report["published"] = read_published(args.published, "host")
        report["projection"] = read_projection(args.projection, args.source_commit)
        binary_version(args.published / "bundle/bin/goldenhoopd", "goldenhoopd", BASELINE)
        binary_version(args.bundle / "bin/goldenhoopd", "goldenhoopd", report["projection"]["test_version"])
        with tempfile.TemporaryDirectory(prefix="published-host-upgrade-", dir=args.scratch.resolve(strict=True)) as temp:
            install.exercise_upgrade(Path(temp))
        assert absent(Path(temp))
        report["result"] = "passed"
    except Exception as error:
        report["error"] = f"{type(error).__name__}: {error}".replace(install.token, "[redacted]")
        report["failure_site"] = [{"file": Path(f.filename).name, "line": f.lineno, "function": f.name}
                                  for f in traceback.extract_tb(error.__traceback__)[-5:]]
    finally:
        try:
            install.cleanup()
            report["cleanup"] = "complete"
        except Exception as error:
            report.update(result="failed", cleanup_error=str(error).replace(install.token, "[redacted]"))
    write_json(args.output, report)
    print(json.dumps(report, sort_keys=True))
    return int(report["result"] != "passed" or report["cleanup"] != "complete")


if __name__ == "__main__":
    raise SystemExit(main())
