"""Root tests use a private root fd; the real host /opt is never modified."""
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
        os.chown(self.opt, 1001, 123)
        self.opt.chmod(0o2775)
        self.output = StringIO()
        self.check_units = prep.no_units
        self.systemd = self.enterContext(mock.patch.object(prep, "no_units"))

    def run_prepare(self):
        with redirect_stdout(self.output):
            prep.prepare(self.fd)

    def test_production_trust_refuses_before_and_accepts_after(self):
        # Use the actual unmodified production predicate inside a private chroot.
        # The original host, including its /opt, is outside this process root.
        source = Path(__file__).resolve().parents[1] / "packaging/desktop/desktopctl.py"
        spec = importlib.util.spec_from_file_location("desktopctl_under_test", source)
        ctl = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(ctl)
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
                dest = Path("/opt/goldenhoop-desktop")
                with self.assertRaisesRegex(ValueError, "untrusted installation directory /opt"):
                    ctl.trusted_parent(dest)
                self.run_prepare()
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

    def test_self_hosted_and_extra_cli_arguments_refused(self):
        with mock.patch.dict(os.environ, {"GITHUB_ACTIONS": "true", "GH_TEST_RUNNER": "self-hosted"}), \
             mock.patch.object(sys, "argv", ["tool"]), self.assertRaises(RuntimeError):
            prep.runner_only()
        with mock.patch.dict(os.environ, {"GITHUB_ACTIONS": "true", "GH_TEST_RUNNER": "github-hosted"}), \
             mock.patch.object(sys, "argv", ["tool", "--root", "/anywhere"]), self.assertRaises(RuntimeError):
            prep.runner_only()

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
