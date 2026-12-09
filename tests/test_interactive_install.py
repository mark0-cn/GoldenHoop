"""Exercise the release entry itself without installing services on a developer machine."""
import hashlib
import io
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest

from release_installer import create_offline, render, sums, verify_offline


REPO = Path(__file__).resolve().parents[1]
ENTRY = (REPO / "packaging/installer/goldenhoop-install.sh").read_bytes().replace(b"\r\n", b"\n")
BASH = shutil.which("bash") if sys.platform != "win32" else next(
    (str(p) for p in (Path("E:/Git/bin/bash.exe"), Path("C:/Program Files/Git/bin/bash.exe")) if p.is_file()), None)


class InstallerEntry(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.name = "goldenhoop-compose.yaml"
        self.content = b"name: goldenhoop\n"
        self.pins = {self.name: hashlib.sha256(self.content).hexdigest()}
        self.archive = self.root / "offline.tar.gz"
        self.dest = self.root / "inputs"
        self.dest.mkdir()
        (self.dest / "pins").write_bytes(sums(self.pins))
        self.entry = self.root / "goldenhoop-install.sh"
        self.entry.write_bytes(render(ENTRY, "0.1.0-beta.3", self.pins))

    def consume(self, *names):
        # Run the exact embedded stdlib consumer from the rendered entry, also on Windows.
        source = self.entry.read_bytes().split(b"<<'PY'\n", 1)[1].split(b"\nPY\n", 1)[0]
        return subprocess.run([sys.executable, "-I", "-", self.archive, self.dest, *names],
                              input=source, capture_output=True, timeout=15)

    def test_offline_producer_roundtrip(self):
        data = self.root / self.name
        data.write_bytes(self.content)
        create_offline(self.archive, {self.name: data}, self.pins)
        verify_offline(self.archive, self.pins)
        result = self.consume(self.name)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.dest / self.name).read_bytes(), self.content)

    def test_broken_or_hostile_archives_stop_before_use(self):
        for reason, entries in [
            ("different", [(self.name, b"substituted")]), ("missing", []),
            ("duplicate", [(self.name, self.content)] * 2),
            ("unexpected path", [("../outside", b"x"), (self.name, self.content)]),
            ("symlink", [(self.name, None)])]:
            with self.subTest(reason=reason):
                with tarfile.open(self.archive, "w:gz") as archive:
                    for name, content in entries:
                        info = tarfile.TarInfo(name)
                        if content is None:
                            info.type, info.linkname = tarfile.SYMTYPE, "../outside"
                            archive.addfile(info)
                        else:
                            info.size = len(content)
                            archive.addfile(info, io.BytesIO(content))
                self.assertNotEqual(self.consume(self.name).returncode, 0)
                self.assertFalse((self.root / "outside").exists())

    @unittest.skipUnless(BASH, "requires Bash")
    def test_cancel_mixed_install_before_fetch_or_platform_check(self):
        command = [BASH, str(self.entry)]
        result = subprocess.run(command, input=b"3\n5\n0\n0\n", capture_output=True, timeout=15)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("同时部署".encode(), result.stderr)
        self.assertIn(b"0.1.0-beta.3", result.stdout)
        self.assertNotIn(b"@", self.entry.read_bytes().split(b"readonly version=", 1)[1].splitlines()[0])

    @unittest.skipUnless(BASH, "requires Bash")
    def test_unsupported_combination_is_not_substituted(self):
        result = subprocess.run([BASH, str(self.entry)], input=b"3\n5\n9\n",
                                capture_output=True, timeout=15)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("未知本机组合".encode(), result.stderr)

    def routed(self, keys):
        """Drive the rendered menu, replacing host dependencies with recording doubles."""
        rendered = self.entry.read_text(encoding="utf-8")
        functions, main = rendered.split("\ncase $# in\n", 1)
        # The plan must stay in the test directory even when running tests as root.
        self.assertEqual(functions.count("prefix=/var/lib/goldenhoop-installer\n"), 1)
        functions = functions.replace("prefix=/var/lib/goldenhoop-installer\n", 'prefix="$PWD/plans"\n')
        fixture = r'''
scratch="$PWD/inputs"
linux_host() { :; }
require_kvm() { :; }
need() { echo "NEED:$1"; }
docker_check() { :; }
fetch_assets() { echo "FETCH:$*"; }
stat() { [[ $3 == -- && $4 == "$PWD/plans"* ]] || exit 79; echo 0:700; }
tar() { :; }
python3() {
    if [[ $2 == -c ]]; then printf '%064d\n' 1
    elif [[ $2 == "$scratch/kube/bin/goldenhoop-cluster.py" ]]; then echo "CLUSTER:${*:3}"
    else exit 80; fi
}
bash() {
    case $1 in
      "$scratch/desktop/goldenhoop-desktop/install.sh") shift; echo "INSTALL:desktop $*";;
      "$scratch/goldenhoop-docker.sh") shift
        case $1 in load-accepted-agent) printf 'sha256:%064d\n' 1;;
          install-accepted) echo "INSTALL:docker ${!#}";; *) exit 81;; esac;;
      *) exit 82;;
    esac
}
# Prompt reads still come from stdin. Put the fixture's real, absolute kubeconfig
# path in the same format on Git Bash and Linux, without touching any user's file.
ask() { echo "ASK:$1" >&2; IFS= read -r REPLY || exit 0; [[ $REPLY != TEST_CONFIG ]] || REPLY="$PWD/config"; }
'''
        driver = self.root / "menu-test.sh"
        driver.write_bytes((functions + "\n" + fixture + "\ncase $# in\n" + main).encode())
        (self.root / "config").touch()
        # Preserve Unix menu newlines on Windows instead of feeding CR to read.
        run = subprocess.run([BASH, str(driver)], cwd=self.root, input="".join(f"{k}\n" for k in keys).encode(),
                             capture_output=True, timeout=15)
        return subprocess.CompletedProcess(run.args, run.returncode, run.stdout.decode(), run.stderr.decode())

    @unittest.skipUnless(BASH, "requires Bash")
    def test_combined_choices_dispatch_to_the_selected_installer_after_one_confirmation(self):
        standalone = self.routed([3, 6, 1, 0])
        self.assertEqual(standalone.returncode, 0, standalone.stderr)
        expected_commands = "INSTALL:desktop --commands-only"
        self.assertIn(expected_commands, standalone.stdout.splitlines())
        for choice, expected in [(1, "INSTALL:docker isolated"), (2, "INSTALL:desktop "),
                                 (3, "INSTALL:desktop --both sha256:" + "0" * 63 + "1"),
                                 (4, expected_commands)]:
            with self.subTest(choice=choice):
                inputs = [3, 5, choice, 1, 1, "TEST_CONFIG", "context", "namespace", ""]
                run = self.routed([*inputs, 1, 0])
                self.assertEqual(run.returncode, 0, run.stderr)
                self.assertEqual(run.stderr.count("确认执行以上计划"), 1)
                effects = [line for line in run.stdout.splitlines() if line.startswith(("CLUSTER:", "INSTALL:"))]
                self.assertEqual(len(effects), 3, effects)
                self.assertIn("--plan-only", effects[0])
                self.assertEqual(effects[1], expected)
                self.assertIn("--confirm-plan", effects[2])
                if choice == 4:
                    cancelled = self.routed([*inputs, 0, 0])
                    self.assertEqual(cancelled.returncode, 0, cancelled.stderr)
                    self.assertNotIn("INSTALL:", cancelled.stdout)
                    self.assertNotIn("--confirm-plan", cancelled.stdout)

    @unittest.skipUnless(BASH, "requires Bash")
    def test_cluster_roles_do_not_offer_or_accept_a_firecracker_pod_operator(self):
        for backend, roles in [(1, (2,)), (2, (2,)), (3, (1, 2, 3, 4))]:
            for role in roles:
                with self.subTest(backend=backend, role=role):
                    # Stop at the first credential prompt if the selection is valid.
                    run = self.routed([3, 3, backend, role])
                    [prompt] = [line for line in run.stderr.splitlines() if line.startswith("ASK:集群组件")]
                    self.assertEqual("Operator" in prompt, backend != 3)
                    denied = (backend, role) == (3, 2)
                    self.assertEqual(run.returncode != 0, denied, run.stderr)
                    self.assertEqual("NEED:kubectl" in run.stdout, not denied)
                    self.assertEqual("ASK:受信任 kubeconfig" in run.stderr, not denied)
                    self.assertNotIn("FETCH:", run.stdout)
                    if denied:
                        self.assertIn("不支持 Pod Operator", run.stderr)


if __name__ == "__main__":
    unittest.main()
