"""Root tests operate on a synthetic installation tree, never the runner's actual directories."""
from contextlib import redirect_stdout
import importlib.util
from io import StringIO
import json
import os
from pathlib import Path
import stat
import sys
import tempfile
import unittest
from unittest import mock

import installer_ci_parent as prep


@unittest.skipUnless(sys.platform == "linux" and os.geteuid() == 0, "requires an isolated Linux root")
class ParentPreparation(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for path in ("opt", "etc/systemd/system", "usr/local/bin", "var/lib"):
            (self.root / path).mkdir(parents=True)
        self.fd = os.open(self.root, os.O_RDONLY | os.O_DIRECTORY)
        self.addCleanup(os.close, self.fd)
        self.opt = self.root / "opt"
        self.bin = self.root / "usr/local/bin"
        os.chown(self.opt, 1001, 123)
        self.opt.chmod(0o2775)
        self.output = StringIO()
        self.check_units = prep.no_units
        self.systemd = self.enterContext(mock.patch.object(prep, "no_units"))

    def run_prepare(self, *, check_only=False):
        with redirect_stdout(self.output):
            prep.prepare(self.fd, check_only=check_only)

    def before_records(self):
        rows = [json.loads(line) for line in self.output.getvalue().splitlines()]
        return {r["path"]: r for r in rows if r["phase"] == "before"}

    def test_observed_runner_with_two_world_writable_directories(self):
        for path in (self.opt, self.bin):
            os.chown(path, 0, 0)
            path.chmod(0o777)
        child = self.bin / "runner-tool"
        child.touch()
        child.chmod(0o775)
        with mock.patch.object(os, "fchown", side_effect=AssertionError), \
             mock.patch.object(os, "fchmod", wraps=os.fchmod) as change:
            self.run_prepare()
            self.assertEqual(change.call_count, 2)
        before = self.before_records()
        self.assertEqual(set(before), {str(p) for p in (*prep.PARENTS, *prep.TARGETS)})
        for path in prep.HOSTED_DIRS:
            row = before[str(path)]
            self.assertEqual((row["uid"], row["gid"], row["mode"]), (0, 0, "0777"))
            final = (self.root/path.relative_to("/")).stat()
            self.assertEqual((final.st_ino, stat.S_IMODE(final.st_mode)), (row["ino"], 0o755))
        self.assertEqual(stat.S_IMODE(child.stat().st_mode), 0o775)
        with mock.patch.object(os, "fchown", side_effect=AssertionError), \
             mock.patch.object(os, "fchmod", side_effect=AssertionError):
            self.run_prepare(check_only=True)
            self.run_prepare()  # already trusted

    def test_check_rejects_mode_drift_without_repair(self):
        self.run_prepare()
        self.bin.chmod(0o775)
        with mock.patch.object(os, "fchown", side_effect=AssertionError), \
             mock.patch.object(os, "fchmod", side_effect=AssertionError), \
             self.assertRaisesRegex(RuntimeError, "untrusted installation parent: /usr/local/bin"):
            self.run_prepare(check_only=True)
        self.assertEqual(stat.S_IMODE(self.bin.stat().st_mode), 0o775)

    def test_complete_inventory_on_unknown_bad_parents_before_any_repair(self):
        self.bin.chmod(0o777)
        (self.root / "usr").chmod(0o775)
        (self.root / "etc/systemd").rename(self.root / "systemd-elsewhere")
        (self.root / "etc/systemd").symlink_to(self.root / "systemd-elsewhere")
        (self.root / "var/lib/goldenhoop-installer").mkdir()
        with mock.patch.object(os, "fchown", side_effect=AssertionError), \
             mock.patch.object(os, "fchmod", side_effect=AssertionError), self.assertRaises(RuntimeError) as errors:
            self.run_prepare()
        for phrase in ("untrusted installation parent: /usr", "non-directory parent: /etc/systemd",
                       "pre-existing installation path: /var/lib/goldenhoop-installer"):
            self.assertIn(phrase, str(errors.exception))
        rows = self.before_records()
        self.assertEqual(set(rows), {str(p) for p in (*prep.PARENTS, *prep.TARGETS)})
        self.assertEqual(rows["/etc/systemd"]["type"], "l")
        self.assertEqual(rows["/etc/systemd/system"]["type"], "unavailable")
        self.assertEqual(rows["/usr/local/bin"]["mode"], "0777")
        self.assertEqual(self.opt.stat().st_uid, 1001)
        self.assertEqual(stat.S_IMODE(self.bin.stat().st_mode), 0o777)

    def test_production_trust_refuses_before_and_accepts_after(self):
        # Use the actual unmodified production predicate inside a private chroot.
        # The original host, including its /opt, is outside this process root.
        source = Path(__file__).resolve().parents[1] / "packaging/desktop/desktopctl.py"
        spec = importlib.util.spec_from_file_location("desktopctl_under_test", source)
        ctl = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(ctl)
        self.bin.chmod(0o777)
        sdk = self.opt / "hostedtoolcache"
        sdk.mkdir()
        os.chown(sdk, 1111, 2222)
        sdk.chmod(0o775)
        (sdk / "sentinel").write_bytes(b"cache")
        (self.opt / "cache-link").symlink_to(sdk)
        old = sdk.stat()
        pid = os.fork()
        if pid == 0:
            try:
                os.chroot(self.root)
                os.chdir("/")
                for dest in (ctl.OPT, ctl.COMMAND):
                    with self.assertRaisesRegex(ValueError, f"untrusted installation directory {dest.parent}"):
                        ctl.trusted_parent(dest)
                self.run_prepare()
                for dest in (ctl.OPT, ctl.COMMAND):
                    ctl.trusted_parent(dest)
            except BaseException:
                import traceback
                traceback.print_exc()
                os._exit(1)
            os._exit(0)
        self.assertEqual(os.waitpid(pid, 0)[1], 0)
        after = self.opt.stat()
        self.assertEqual((after.st_uid, after.st_gid, stat.S_IMODE(after.st_mode)), (0, 123, 0o2755))
        current = sdk.stat()
        self.assertEqual((current.st_ino, current.st_mode, current.st_uid, current.st_gid),
                         (old.st_ino, old.st_mode, old.st_uid, old.st_gid))
        self.assertEqual((sdk / "sentinel").read_bytes(), b"cache")
        self.assertTrue((self.opt / "cache-link").is_symlink())
        with mock.patch.object(os, "fchown", side_effect=AssertionError), mock.patch.object(
                os, "fchmod", side_effect=AssertionError):
            self.run_prepare()
        rows = [json.loads(line) for line in self.output.getvalue().splitlines()]
        self.assertTrue({"/", "/opt", "/opt/goldenhoop-desktop", "/etc/systemd/system",
                         "/var/lib/private", "/usr/local/bin"}.issubset({r["path"] for r in rows}))

    def test_existing_paths_and_dangling_link_refused_before_mutation(self):
        for path in prep.TARGETS:
            with self.subTest(path=path):
                name = self.root / path.relative_to("/")
                name.parent.mkdir(exist_ok=True, parents=True)
                name.symlink_to("absent")
                with self.assertRaisesRegex(RuntimeError, "pre-existing installation path"):
                    self.run_prepare()
                name.unlink()
                self.assertEqual(self.opt.stat().st_uid, 1001)

    def test_parent_link_or_regular_file_refused_before_mutation(self):
        self.opt.rename(self.root / "original")
        for form in ("link", "regular"):
            with self.subTest(form=form):
                if form == "link":
                    self.opt.symlink_to("original")
                else:
                    self.opt.touch()
                with self.assertRaisesRegex(RuntimeError, "non-directory parent: /opt"):
                    self.run_prepare()
                self.opt.unlink()
                self.assertEqual((self.root / "original").stat().st_uid, 1001)

    def test_unit_discovered_or_parent_replaced_while_waiting(self):
        self.systemd.side_effect = RuntimeError("unit still loaded")
        with self.assertRaisesRegex(RuntimeError, "unit still loaded"):
            self.run_prepare()
        self.assertEqual(self.opt.stat().st_uid, 1001)

        def swap():
            self.opt.rename(self.root / "old")
            self.opt.symlink_to("old")

        self.systemd.side_effect = swap
        with self.assertRaisesRegex(RuntimeError, "parent replaced: /opt"):
            self.run_prepare()
        self.assertEqual((self.root / "old").stat().st_uid, 1001)

    def test_only_prepare_and_check_on_disposable_runner(self):
        hosted = {"GITHUB_ACTIONS": "true", "GH_TEST_RUNNER": "github-hosted"}
        with mock.patch.object(prep.platform, "freedesktop_os_release", return_value={"ID": "ubuntu"}):
            for args, check_only in (([], False), (["--check"], True)):
                with mock.patch.dict(os.environ, hosted), mock.patch.object(sys, "argv", ["tool", *args]):
                    self.assertIs(prep.runner_only(), check_only)
                with mock.patch.dict(os.environ, dict(hosted, GH_TEST_RUNNER="self-hosted")), \
                     mock.patch.object(sys, "argv", ["tool", *args]), self.assertRaises(RuntimeError):
                    prep.runner_only()
            for args in (["--root", "/anywhere"], ["--check", "--check"]):
                with mock.patch.dict(os.environ, hosted), mock.patch.object(sys, "argv", ["tool", *args]), \
                     self.assertRaises(RuntimeError):
                    prep.runner_only()

    def test_unknown_parent_became_writable_after_inventory(self):
        self.systemd.side_effect = lambda: (self.root / "var/lib").chmod(0o777)
        with mock.patch.object(os, "fchown", side_effect=AssertionError), \
             mock.patch.object(os, "fchmod", side_effect=AssertionError), \
             self.assertRaisesRegex(RuntimeError, "untrusted installation parent: /var/lib"):
            self.run_prepare()

    def test_systemd_requires_both_units_absent_and_inactive(self):
        empty = mock.Mock(returncode=4, stdout="ActiveState=inactive\nLoadState=not-found\n")
        with mock.patch.object(prep.subprocess, "run", return_value=empty) as systemctl:
            self.check_units()
            self.assertEqual([call.args[0][-1] for call in systemctl.call_args_list], list(prep.UNITS))
        for code, output in ((0, "ActiveState=active\nLoadState=loaded\n"),
                             (0, "ActiveState=inactive\nLoadState=masked\n"), (1, empty.stdout)):
            with self.subTest(code=code, output=output), mock.patch.object(
                    prep.subprocess, "run", side_effect=[empty, mock.Mock(returncode=code, stdout=output)]):
                with self.assertRaisesRegex(RuntimeError, prep.UNITS[1]):
                    self.check_units()


if __name__ == "__main__":
    unittest.main()
