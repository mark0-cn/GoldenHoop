"""Exercise the release entry itself without installing services on a developer machine."""
import hashlib
import base64
from contextlib import nullcontext, redirect_stderr, redirect_stdout
from datetime import datetime, timedelta, timezone
import importlib.util
import io
import itertools
import os
import json
from pathlib import Path
import re
import shutil
import socket
import subprocess
import sys
import tarfile
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
from uuid import UUID

import installer_offline_vm
import release_installer
from release_installer import create_offline, render, sums, verify_offline


REPO = Path(__file__).resolve().parents[1]
ENTRY = (REPO / "packaging/installer/goldenhoop-install.sh").read_bytes().replace(b"\r\n", b"\n")
BASH = shutil.which("bash") if sys.platform != "win32" else next(
    (str(p) for p in (Path("E:/Git/bin/bash.exe"), Path("C:/Program Files/Git/bin/bash.exe")) if p.is_file()), None)


@unittest.skipUnless(sys.platform == "linux", "Linux cluster bootstrap helper")
class K3sReadiness(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        spec = importlib.util.spec_from_file_location(
            "installer_k3s_check", REPO / "packaging/installer/cluster_bootstrap.py")
        cls.bootstrap = importlib.util.module_from_spec(spec)
        with patch.object(sys, "path", sys.path[:]):
            spec.loader.exec_module(cls.bootstrap)

    def setUp(self):
        self.now = 0

    def wait(self, replies, seconds):
        def sleep(delay):
            self.now += delay

        boot = self.bootstrap
        kube = boot.Kube("kubectl", "test-kubeconfig", "default", request_timeout=4)
        clock = SimpleNamespace(monotonic=lambda: self.now, sleep=sleep)
        with patch.object(boot, "time", clock), patch.object(boot, "run", side_effect=replies) as probe:
            self.probe = probe
            boot.wait_for_k3s_node(kube, "test-node", seconds=seconds)

    def node(self, ready, name="test-node"):
        data = {"kind": "Node", "metadata": {"name": name},
                "status": {"conditions": [{"type": "Ready", "status": ready}]}}
        return subprocess.CompletedProcess([], 0, json.dumps(data).encode(), b"")

    def test_managed_server_and_worker_resize_flags_and_release(self):
        boot = self.bootstrap
        self.assertEqual(boot.K3S_RELEASE, "v1.37.3+k3s1")
        self.assertTrue(boot.K3S_DOWNLOAD.endswith("/v1.37.3%2Bk3s1/"))
        gate = "feature-gates=InPlacePodVerticalScalingMemoryBackedVolumes=true"
        server = boot.resize_args(server=True)
        worker = boot.resize_args(server=False)
        self.assertEqual(worker, {"kubelet-arg": ["pod-max-pids=256", gate]})
        self.assertEqual(server["kubelet-arg"], worker["kubelet-arg"])
        for role in ("apiserver", "controller-manager", "scheduler"):
            self.assertEqual(server["kube-" + role + "-arg"], [gate])
        self.assertEqual(len(set((boot.K3S_IMAGES_SHA256, boot.K3S_SHA256, boot.K3S_PAYLOAD_SHA256))), 3)

    def test_completed_cluster_or_different_target_cannot_be_migrated(self):
        c = self.bootstrap
        with tempfile.TemporaryDirectory() as directory:
            state = Path(directory)
            old = {"mode": "k3s", "namespace": "sample", "offline_storage": False, "version": "0.1.0-beta.4"}
            target = dict(old, version="0.1.0-beta.5")
            row = {"identity": old}
            for alternate, key in ((target, None), (dict(target, namespace="other"), state.name),
                                   (dict(target, mode="existing"), state.name)):
                with self.assertRaises(c.Refused):
                    c.recovery.review(c, state, row, alternate, key)
            (state / "installed.json").touch()
            with self.assertRaises(c.Refused):
                c.recovery.review(c, state, row, target, state.name)

    def test_waits_for_registration_and_ready_after_early_api_failures(self):
        self.wait([None, subprocess.CompletedProcess([], 1, b"", b"not serving yet"),
                   subprocess.CompletedProcess([], 0, b"", b""), self.node("False"), self.node("True")], 8)
        self.assertEqual(self.probe.call_count, 5)
        self.assertEqual(self.now, 4)

    def test_not_ready_never_succeeds_and_reads_fit_the_remaining_budget(self):
        with self.assertRaisesRegex(self.bootstrap.Refused, "未在规定时间内"):
            self.wait(itertools.repeat(self.node("Unknown")), 2.5)
        self.assertEqual(self.now, 2.5)
        self.assertEqual([c.kwargs["timeout"] for c in self.probe.call_args_list], [2.5, 1.5, 0.5])

    def test_ready_does_not_accept_another_node(self):
        with self.assertRaisesRegex(self.bootstrap.Refused, "与安装计划不符"):
            self.wait([self.node("True", name="other")], 5)
        self.assertEqual(self.probe.call_count, 1)


@unittest.skipUnless(sys.platform == "linux", "Linux dependency provisioning")
class PackageProvisioning(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        spec = importlib.util.spec_from_file_location(
            "installer_apt_check", REPO / "packaging/installer/bootstrap.py")
        cls.bootstrap = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cls.bootstrap)

    def test_apt_exit_100_identifies_the_stage_without_printing_private_apt_output(self):
        boot = self.bootstrap
        success = subprocess.CompletedProcess([], 0, b"", b"")
        secret = b"https://account:example-credential@apt.example.internal"
        cases = (
            (0, b"Failed to fetch " + secret + b" 503  Service Unavailable",
             "更新软件源索引失败（100）：软件源限流或返回服务错误"),
            (1, b"E: Unable to correct problems, you have held broken packages.",
             "模拟依赖安装失败（100）：软件包依赖冲突"),
            (2, b"E: Sub-process /usr/bin/dpkg returned an error code (1)\n" + secret,
             "安装依赖失败（100）：dpkg 执行失败"),
        )
        for i, stderr, message in cases:
            failure = subprocess.CompletedProcess([], 100, b"", stderr)
            with (self.subTest(i=i), patch.object(boot, "tested_ubuntu", return_value=True),
                  patch.object(boot.shutil, "which", return_value="/usr/bin/apt-get"),
                  patch.object(boot, "run", side_effect=[success] * i + [failure]) as apt):
                with self.assertRaisesRegex(boot.Refused, re.escape(message)) as error:
                    boot.install_packages(["docker.io", "docker-compose-v2"])
                self.assertNotIn("example-credential", str(error.exception))
                self.assertNotIn("apt.example.internal", str(error.exception))
                self.assertEqual(apt.call_count, i + 1, "do not continue provisioning after an APT failure")

    def test_apt_simulation_still_refuses_package_removal(self):
        boot = self.bootstrap
        responses = [subprocess.CompletedProcess([], 0, b"", b""),
                     subprocess.CompletedProcess([], 0, b"Remv some-existing-package [1.0]\n", b"")]
        with (patch.object(boot, "tested_ubuntu", return_value=True),
              patch.object(boot.shutil, "which", return_value="/usr/bin/apt-get"),
              patch.object(boot, "run", side_effect=responses) as apt):
            with self.assertRaisesRegex(boot.Refused, "会替换已安装"):
                boot.install_packages(["docker.io"])
            self.assertEqual(apt.call_count, 2, "never execute a rejected APT plan")


@unittest.skipUnless(sys.platform == "linux", "Linux K3s token helper")
class K3sJoinTokens(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        spec = importlib.util.spec_from_file_location(
            "installer_k3s_tokens", REPO / "packaging/installer/cluster_bootstrap.py")
        cls.boot = importlib.util.module_from_spec(spec)
        with patch.object(sys, "path", sys.path[:]):
            spec.loader.exec_module(cls.boot)

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.request = UUID("11111111-1111-4111-8111-111111111111")
        self.description = "goldenhoop-join-" + self.request.hex
        self.expiry = (datetime.now(timezone.utc) + timedelta(minutes=9)).isoformat().replace("+00:00", "Z")
        self.secret = "abcdef.0123456789abcdef"
        self.token = "K10" + "a" * 64 + "::" + self.secret
        self.admin = (self.root / "k3s", self.root / "admin.yaml", object(), "cluster-uid")
        self.patches = [patch.object(self.boot, "K3S_HOME", self.root),
                        patch.object(self.boot, "private_root", lambda _path: None),
                        patch.object(self.boot, "protected", lambda path, **_kwargs: path.lstat()),
                        patch.object(self.boot, "lock", lambda _name: nullcontext()),
                        patch.object(self.boot, "uuid4", return_value=self.request),
                        patch.object(self.boot, "managed_k3s_admin", return_value=self.admin)]
        for item in self.patches:
            item.start()
            self.addCleanup(item.stop)

    def test_create_and_revoke_do_not_put_secret_in_commands(self):
        reply = subprocess.CompletedProcess([], 0, (self.token + "\n").encode(), b"")
        with patch.object(self.boot, "run", return_value=reply) as command, \
             patch.object(self.boot, "join_secret_records", side_effect=[[("abcdef", self.expiry)],
                                                                           [("abcdef", self.expiry)], []]):
            journal, token_file, data = self.boot.create_join_token()
            self.assertEqual(token_file.stat().st_mode & 0o777, 0o600)
            self.assertEqual(token_file.read_text().strip(), self.token)
            self.assertNotIn(self.secret, journal.read_text())
            self.assertEqual(data["token_id"], "abcdef")
            self.assertEqual(data["expires"], self.expiry)
            self.boot.finish_join_token(self.request.hex)
            self.assertFalse(token_file.exists())
            self.assertEqual(json.loads(journal.read_text())["status"], "revoked")
            self.assertNotIn(self.secret, repr(command.call_args_list))
            self.assertIn("abcdef", command.call_args_list[-1].args[0])

    def test_failed_create_revokes_token_by_pre_recorded_description(self):
        reply = subprocess.CompletedProcess([], 0, (self.token + "\n").encode(), b"")
        with patch.object(self.boot, "run", return_value=reply) as command, \
             patch.object(self.boot, "join_secret_records", side_effect=[[], [("abcdef", self.expiry)], []]):
            with self.assertRaises(self.boot.Refused):
                self.boot.create_join_token()
            journal = self.root / "join-tokens" / (self.request.hex + ".json")
            self.assertEqual(json.loads(journal.read_text())["status"], "revoked")
            self.assertFalse(journal.with_suffix(".token").exists())
            self.assertNotIn(self.secret, repr(command.call_args_list))

    def test_actual_subprocess_captures_secret_without_logging_or_argv(self):
        binary = self.root / "k3s"
        args = self.root / "arguments"
        binary.write_text("#!/bin/sh\nprintf '%s\\n' \"$@\" > '" + str(args) + "'\n"
                          + "printf '%s\\n' '" + self.token + "'\n")
        binary.chmod(0o700)
        stdout, stderr = io.StringIO(), io.StringIO()
        with patch.object(self.boot, "join_secret_records", return_value=[("abcdef", self.expiry)]), \
             redirect_stdout(stdout), redirect_stderr(stderr):
            journal, token_file, _data = self.boot.create_join_token()
        self.assertEqual(token_file.read_text().strip(), self.token)
        self.assertNotIn(self.secret, args.read_text())
        self.assertNotIn(self.secret, stdout.getvalue() + stderr.getvalue() + journal.read_text())
        with patch.object(self.boot, "join_secret_records", return_value=[]):
            with self.assertRaisesRegex(self.boot.Refused, "保留记录"):
                self.boot.finish_join_token(self.request.hex)
        self.assertEqual(json.loads(journal.read_text())["status"], "active")
        self.assertTrue(token_file.exists())

    def test_uncertain_revoke_keeps_nonsecret_journal(self):
        with patch.object(self.boot, "run", side_effect=self.boot.Refused("test failure")), \
             patch.object(self.boot, "join_secret_records", side_effect=self.boot.Refused("offline")):
            with self.assertRaisesRegex(self.boot.Refused, "无法确认撤销"):
                self.boot.create_join_token()
        journal = self.root / "join-tokens" / (self.request.hex + ".json")
        self.assertEqual(json.loads(journal.read_text())["status"], "cleanup_uncertain")
        with patch.object(self.boot, "join_secret_records", return_value=[]):
            with self.assertRaisesRegex(self.boot.Refused, "仍可能延迟出现"):
                self.boot.finish_join_token(self.request.hex)
        self.assertEqual(json.loads(journal.read_text())["status"], "cleanup_uncertain")
        self.assertNotIn(self.secret, journal.read_text())
        self.assertEqual(self.boot.list_join_token_records(), [(self.request.hex, "cleanup_uncertain")])

    def test_lost_create_response_does_not_treat_an_empty_first_listing_as_proof(self):
        with patch.object(self.boot, "run", side_effect=self.boot.Refused("lost response")), \
             patch.object(self.boot, "join_secret_records", return_value=[]):
            with self.assertRaisesRegex(self.boot.Refused, "结果不确定"):
                self.boot.create_join_token()
        journal = self.root / "join-tokens" / (self.request.hex + ".json")
        self.assertEqual(json.loads(journal.read_text())["status"], "cleanup_uncertain")

    def test_token_listing_fails_closed_on_malformed_metadata(self):
        encoded = lambda value: base64.b64encode(value.encode()).decode()
        kube = SimpleNamespace(cmd=lambda *_args: f"bootstrap-token-abcdef {encoded(self.description)} {encoded(self.expiry)}")
        self.assertEqual(self.boot.join_secret_records(kube, self.description), [("abcdef", self.expiry)])
        kube.cmd = lambda *_args: "bootstrap-token-abcdef broken"
        with self.assertRaises(self.boot.Refused):
            self.boot.join_secret_records(kube, self.description)

    def test_target_binding_and_ready_confirmation_keep_token_private(self):
        reply = subprocess.CompletedProcess([], 0, (self.token + "\n").encode(), b"")
        target = {"metadata": {"name": "worker-1", "uid": "22222222-2222-4222-8222-222222222222",
                               "labels": {"kubernetes.io/os": "linux", "kubernetes.io/arch": "amd64",
                                          "kubernetes.io/hostname": "worker-1"}},
                  "status": {"nodeInfo": {"machineID": "b" * 32},
                             "addresses": [{"type": "InternalIP", "address": "10.8.0.3"}],
                             "conditions": [{"type": "Ready", "status": "True"}]}}
        kube = SimpleNamespace(get=lambda *_args, **_kwargs: None)
        admin = (*self.admin[:2], kube, self.admin[3])
        with patch.object(self.boot, "managed_k3s_admin", return_value=admin), \
             patch.object(self.boot, "run", return_value=reply) as command, \
             patch.object(self.boot, "join_secret_records", side_effect=[[("abcdef", self.expiry)],
                                                                           [("abcdef", self.expiry)],
                                                                           [("abcdef", self.expiry)], []]), \
             patch.object(self.boot, "k3s_preflight", return_value={"address": "10.8.0.2", "node": "server"}):
            journal, token_file, _data = self.boot.create_join_token()
            bundle = self.boot.bind_join_target(self.request.hex, "worker-1", "b" * 32, "10.8.0.3")
            self.assertEqual(bundle.stat().st_mode & 0o777, 0o600)
            content = json.loads(bundle.read_text())
            self.assertEqual((content["server"], content["cluster_uid"], content["token"]),
                             ("https://10.8.0.2:6443", "cluster-uid", self.token))
            self.assertNotIn(self.secret, journal.read_text())
            self.assertEqual(self.boot.list_join_token_records(), [(self.request.hex, "active")])
            kube.get = lambda kind, *_args, **_kwargs: {"items": [target]} if kind == "nodes" else target
            uid = self.boot.confirm_join_target(self.request.hex)
            self.assertEqual(uid, target["metadata"]["uid"])
            self.assertFalse(token_file.exists())
            self.assertFalse(bundle.exists())
            self.assertEqual(json.loads(journal.read_text())["node_uid"], uid)
            self.assertNotIn(self.secret, repr(command.call_args_list))

    def test_confirmation_rejects_wrong_identity_before_revocation(self):
        reply = subprocess.CompletedProcess([], 0, (self.token + "\n").encode(), b"")
        kube = SimpleNamespace(get=lambda *_args, **_kwargs: None)
        admin = (*self.admin[:2], kube, self.admin[3])
        with patch.object(self.boot, "managed_k3s_admin", return_value=admin), \
             patch.object(self.boot, "run", return_value=reply) as command, \
             patch.object(self.boot, "join_secret_records", return_value=[("abcdef", self.expiry)]), \
             patch.object(self.boot, "k3s_preflight", return_value={"address": "10.8.0.2", "node": "server"}):
            journal, _token_file, _data = self.boot.create_join_token()
            self.boot.bind_join_target(self.request.hex, "worker-1", "b" * 32, "10.8.0.3")
            kube.get = lambda *_args, **_kwargs: {
                "metadata": {"name": "worker-1", "uid": "22222222-2222-4222-8222-222222222222"},
                "status": {"nodeInfo": {"machineID": "c" * 32}, "addresses": [], "conditions": []}}
            with self.assertRaises(self.boot.Refused):
                self.boot.confirm_join_target(self.request.hex)
            self.assertEqual(command.call_count, 1)
            self.assertEqual(json.loads(journal.read_text())["status"], "active")

    def test_binding_does_not_delete_preexisting_private_files(self):
        reply = subprocess.CompletedProcess([], 0, (self.token + "\n").encode(), b"")
        kube = SimpleNamespace(get=lambda *_args, **_kwargs: None)
        admin = (*self.admin[:2], kube, self.admin[3])
        with patch.object(self.boot, "managed_k3s_admin", return_value=admin), \
             patch.object(self.boot, "run", return_value=reply), \
             patch.object(self.boot, "join_secret_records", return_value=[("abcdef", self.expiry)]), \
             patch.object(self.boot, "k3s_preflight", return_value={"address": "10.8.0.2", "node": "server"}):
            self.boot.create_join_token()
            path = self.root / "join-tokens" / (self.request.hex + ".management-key")
            path.write_text("preexisting")
            with self.assertRaises(FileExistsError):
                self.boot.bind_join_target(self.request.hex, "worker-1", "b" * 32, "10.8.0.3")
            self.assertEqual(path.read_text(), "preexisting")
            path.unlink()
            bundle = self.root / "join-tokens" / (self.request.hex + ".join.json")
            bundle.write_text("preexisting-bundle")
            with self.assertRaises(FileExistsError):
                self.boot.bind_join_target(self.request.hex, "worker-1", "b" * 32, "10.8.0.3")
            self.assertEqual(bundle.read_text(), "preexisting-bundle")
            self.assertFalse(path.exists())

    def test_agent_stages_checked_assets_and_keeps_token_out_of_arguments(self):
        machine = Path("/etc/machine-id").read_text().strip()
        source, images, bundle = self.root / "source-k3s", self.root / "images", self.root / "join.json"
        source.write_bytes(b"test-k3s-binary")
        images.write_bytes(b"test-k3s-images")
        bundle.write_text(json.dumps({"format": 1, "release": self.boot.K3S_RELEASE,
                                     "server": "https://10.8.0.2:6443",
                                     "cluster_uid": "33333333-3333-4333-8333-333333333333",
                                     "request": self.request.hex, "node": "worker-1", "machine_id": machine,
                                     "node_ip": "10.8.0.3", "expires": self.expiry, "token": self.token,
                                     "management_key": "c" * 64}))
        bundle.chmod(0o600)
        home = self.root / "agent"
        with patch.object(self.boot, "K3S_AGENT_HOME", home), \
             patch.object(self.boot, "GVISOR_DIR", self.root), \
             patch.object(self.boot, "K3S_SHA256", hashlib.sha256(source.read_bytes()).hexdigest()), \
             patch.object(self.boot, "K3S_IMAGES_SHA256", hashlib.sha256(images.read_bytes()).hexdigest()), \
             patch.object(self.boot, "agent_host_preflight", return_value={"node": "worker-1", "address": "10.8.0.3", "interface": "ghnet0"}), \
             patch.object(self.boot, "systemd_start") as start, \
             patch.object(self.boot, "agent_unit_fingerprint", return_value="d" * 64), \
             patch.object(self.boot, "agent_cri_ready", return_value=True), \
             patch.object(self.boot, "wait", side_effect=lambda predicate, *_args: predicate()):
            self.boot.join_k3s_agent(bundle, source, images)
        self.assertEqual((home / "bootstrap-token").read_text().strip(), self.token)
        self.assertEqual((home / "bootstrap-token").stat().st_mode & 0o777, 0o600)
        self.assertNotIn(self.secret, (home / "config.json").read_text())
        self.assertEqual(json.loads((home / "config.json").read_text())["flannel-iface"], "ghnet0")
        self.assertNotIn(self.secret, (home / "owner.json").read_text())
        self.assertEqual((home / "management-key").stat().st_mode & 0o777, 0o600)
        self.assertNotIn("c" * 64, (home / "owner.json").read_text())
        self.assertNotIn(self.secret, repr(start.call_args_list))
        self.assertEqual((home / "k3s").read_bytes(), source.read_bytes())
        self.assertEqual((home / "data/agent/images/k3s-airgap-images-amd64.tar.zst").read_bytes(), images.read_bytes())

    def test_offline_agent_prepares_only_digest_verified_gvisor(self):
        machine = Path("/etc/machine-id").read_text().strip()
        source, images, bundle = self.root / "k3s", self.root / "images", self.root / "join.json"
        archive, runtime = self.root / "gvisor.tar.bz2", self.root / "runtime"
        source.write_bytes(b"k3s")
        images.write_bytes(b"images")
        archive.write_bytes(b"gvisor")
        bundle.write_text(json.dumps({"format": 1, "release": self.boot.K3S_RELEASE,
                                     "server": "https://10.8.0.2:6443",
                                     "cluster_uid": "33333333-3333-4333-8333-333333333333",
                                     "request": self.request.hex, "node": "worker-1", "machine_id": machine,
                                     "node_ip": "10.8.0.3", "expires": self.expiry, "token": self.token,
                                     "management_key": "c" * 64}))
        bundle.chmod(0o600)
        home = self.root / "agent"
        with patch.object(self.boot, "K3S_AGENT_HOME", home), patch.object(self.boot, "GVISOR_DIR", runtime), \
             patch.object(self.boot, "K3S_SHA256", hashlib.sha256(source.read_bytes()).hexdigest()), \
             patch.object(self.boot, "K3S_IMAGES_SHA256", hashlib.sha256(images.read_bytes()).hexdigest()), \
             patch.object(self.boot, "GVISOR_SHA512", hashlib.sha512(archive.read_bytes()).hexdigest()), \
             patch.object(self.boot, "agent_host_preflight", return_value={"node": "worker-1", "address": "10.8.0.3", "interface": "ghnet0"}), \
             patch.object(self.boot, "install_gvisor", side_effect=lambda _directory: runtime.mkdir()) as install, \
             patch.object(self.boot, "systemd_start"), patch.object(self.boot, "agent_unit_fingerprint", return_value="d" * 64), \
             patch.object(self.boot, "agent_cri_ready", return_value=True), \
             patch.object(self.boot, "wait", side_effect=lambda predicate, *_args: predicate()):
            self.boot.join_k3s_agent(bundle, source, images, dependency_dir=self.root)
        install.assert_called_once_with(self.root)
        self.assertTrue(runtime.is_dir())
        self.assertNotIn(self.secret, repr(install.call_args_list))

    def test_online_agent_uses_only_pinned_urls_and_removes_staging(self):
        staged = []
        def download(url, target, expected):
            staged.append((url, target, expected))
            target.write_bytes(b"fixture")
        with patch.object(self.boot, "agent_host_preflight"), patch.object(self.boot, "download", side_effect=download), \
             patch.object(self.boot, "join_k3s_agent") as join:
            self.boot.join_k3s_agent_online("/private/join.json")
        self.assertEqual([item[0] for item in staged], [self.boot.K3S_DOWNLOAD + "k3s",
                                                        self.boot.K3S_DOWNLOAD + "k3s-airgap-images-amd64.tar.zst"])
        self.assertEqual([item[2] for item in staged], [self.boot.K3S_SHA256, self.boot.K3S_IMAGES_SHA256])
        self.assertTrue(join.call_args.kwargs["allow_download"])
        self.assertTrue(all(not path.exists() for _url, path, _digest in staged))

    def test_bound_token_failure_revokes_without_deleting_unowned_files(self):
        journal = self.root / (self.request.hex + ".json")
        args = ["helper", "--join-token-create-bound", "worker-1", "b" * 32, "10.8.0.3"]
        with patch.object(sys, "argv", args), \
             patch.object(self.boot, "create_join_token", return_value=(journal, self.root / "token", {})), \
             patch.object(self.boot, "bind_join_target", side_effect=self.boot.Refused("existing node")), \
             patch.object(self.boot, "finish_join_token") as finish:
            with self.assertRaisesRegex(self.boot.Refused, "existing node"):
                self.boot.main()
        finish.assert_called_once_with(self.request.hex, remove_bound_files=False)

    def test_agent_refuses_wrong_host_before_creating_state(self):
        machine = Path("/etc/machine-id").read_text().strip()
        source, images, bundle = self.root / "source-k3s", self.root / "images", self.root / "join.json"
        source.write_bytes(b"binary")
        images.write_bytes(b"images")
        bundle.write_text(json.dumps({"format": 1, "release": self.boot.K3S_RELEASE,
                                     "server": "https://10.8.0.2:6443",
                                     "cluster_uid": "33333333-3333-4333-8333-333333333333",
                                     "request": self.request.hex, "node": "wrong-node", "machine_id": machine,
                                     "node_ip": "10.8.0.3", "expires": self.expiry, "token": self.token,
                                     "management_key": "c" * 64}))
        bundle.chmod(0o600)
        home = self.root / "agent"
        with patch.object(self.boot, "K3S_AGENT_HOME", home), \
             patch.object(self.boot, "agent_host_preflight", return_value={"node": "worker-1", "address": "10.8.0.3"}), \
             patch.object(self.boot, "systemd_start") as start:
            with self.assertRaises(self.boot.Refused):
                self.boot.join_k3s_agent(bundle, source, images)
        self.assertFalse(home.exists())
        start.assert_not_called()

    def test_agent_refuses_unverified_binary_before_creating_state(self):
        machine = Path("/etc/machine-id").read_text().strip()
        source, images, bundle = self.root / "source-k3s", self.root / "images", self.root / "join.json"
        source.write_bytes(b"wrong-binary")
        images.write_bytes(b"images")
        bundle.write_text(json.dumps({"format": 1, "release": self.boot.K3S_RELEASE,
                                     "server": "https://10.8.0.2:6443",
                                     "cluster_uid": "33333333-3333-4333-8333-333333333333",
                                     "request": self.request.hex, "node": "worker-1", "machine_id": machine,
                                     "node_ip": "10.8.0.3", "expires": self.expiry, "token": self.token,
                                     "management_key": "c" * 64}))
        bundle.chmod(0o600)
        home = self.root / "agent"
        with patch.object(self.boot, "K3S_AGENT_HOME", home), \
             patch.object(self.boot, "agent_host_preflight", return_value={"node": "worker-1", "address": "10.8.0.3", "interface": "ghnet0"}), \
             patch.object(self.boot, "systemd_start") as start:
            with self.assertRaisesRegex(self.boot.Refused, "摘要不符"):
                self.boot.join_k3s_agent(bundle, source, images)
        self.assertFalse(home.exists())
        start.assert_not_called()

    def test_agent_cri_check_uses_only_private_data_directory_and_no_token(self):
        payload = {"config": {"containerd": {"runtimes": {"runsc-loopback": {
            "runtimeType": "io.containerd.runsc.v1"}}}}}
        reply = subprocess.CompletedProcess([], 0, json.dumps(payload).encode(), b"")
        with patch.object(self.boot, "K3S_AGENT_HOME", self.root / "agent"), \
             patch.object(self.boot, "run", return_value=reply) as command:
            self.assertTrue(self.boot.agent_cri_ready(self.root / "k3s"))
        self.assertEqual(command.call_args.kwargs["env"]["K3S_DATA_DIR"], str(self.root / "agent/data"))
        self.assertNotIn(self.secret, repr(command.call_args))

    def test_failed_revocation_keeps_observed_uid_as_incomplete(self):
        reply = subprocess.CompletedProcess([], 0, (self.token + "\n").encode(), b"")
        target = {"metadata": {"name": "worker-1", "uid": "22222222-2222-4222-8222-222222222222",
                               "labels": {"kubernetes.io/os": "linux", "kubernetes.io/arch": "amd64",
                                          "kubernetes.io/hostname": "worker-1"}},
                  "status": {"nodeInfo": {"machineID": "b" * 32},
                             "addresses": [{"type": "InternalIP", "address": "10.8.0.3"}],
                             "conditions": [{"type": "Ready", "status": "True"}]}}
        kube = SimpleNamespace(get=lambda *_args, **_kwargs: None)
        admin = (*self.admin[:2], kube, self.admin[3])
        with patch.object(self.boot, "managed_k3s_admin", return_value=admin), \
             patch.object(self.boot, "run", return_value=reply), \
             patch.object(self.boot, "join_secret_records", return_value=[("abcdef", self.expiry)]), \
             patch.object(self.boot, "revoke_join_token", side_effect=self.boot.Refused("failed")), \
             patch.object(self.boot, "k3s_preflight", return_value={"address": "10.8.0.2", "node": "server"}):
            journal, token_file, _data = self.boot.create_join_token()
            bundle = self.boot.bind_join_target(self.request.hex, "worker-1", "b" * 32, "10.8.0.3")
            kube.get = lambda kind, *_args, **_kwargs: {"items": [target]} if kind == "nodes" else target
            with self.assertRaises(self.boot.Refused):
                self.boot.confirm_join_target(self.request.hex)
            data = json.loads(journal.read_text())
            self.assertEqual((data["status"], data["node_uid"]), ("finalizing", target["metadata"]["uid"]))
            self.assertTrue(token_file.exists() and bundle.exists())

    def maintenance_fixture(self):
        directory = self.root / "join-tokens"
        directory.mkdir(mode=0o700)
        uid, pod_uid = "22222222-2222-4222-8222-222222222222", "44444444-4444-4444-8444-444444444444"
        data = {"format": 1, "cluster_uid": "cluster-uid", "description": self.description,
                "status": "joined", "node_uid": uid,
                "target": {"node": "worker-1", "machine_id": "b" * 32, "node_ip": "10.8.0.3"}}
        journal = directory / (self.request.hex + ".json")
        self.boot.record(journal, data)
        (directory / (self.request.hex + ".management-key")).write_text("c" * 64 + "\n")
        (directory / (self.request.hex + ".management-key")).chmod(0o600)
        node = {"metadata": {"name": "worker-1", "uid": uid, "resourceVersion": "1",
                             "labels": {"kubernetes.io/os": "linux", "kubernetes.io/arch": "amd64"}},
                "spec": {}, "status": {"nodeInfo": {"machineID": "b" * 32},
                                       "addresses": [{"type": "InternalIP", "address": "10.8.0.3"}]}}
        pod = {"metadata": {"name": "work-1", "namespace": "work", "uid": pod_uid,
                            "ownerReferences": [{"kind": "ReplicaSet", "name": "work-set",
                                                 "uid": "66666666-6666-4666-8666-666666666666", "controller": True}]},
               "spec": {"nodeName": "worker-1", "volumes": [{"name": "config", "configMap": {}}]}}

        class FakeKube:
            def __init__(self):
                self.node, self.pods, self.calls, self.block_eviction, self.deleted = node, [pod], [], False, False

            def get(self, kind, *_args, **_kwargs):
                if kind == "node":
                    value = None if self.deleted else self.node
                elif kind == "pods":
                    value = {"items": self.pods}
                else:
                    value = {"metadata": {"uid": "66666666-6666-4666-8666-666666666666"}}
                return json.loads(json.dumps(value))

            def cmd(self, *args, **kwargs):
                self.calls.append((args, kwargs))
                if args[0] == "patch":
                    patch_ops = json.loads(args[-1])
                    assert patch_ops[0]["value"] == self.node["metadata"]["uid"]
                    assert patch_ops[1]["value"] == self.node["metadata"]["resourceVersion"]
                    for op in patch_ops[2:]:
                        if op["path"] == "/metadata/annotations":
                            self.node["metadata"]["annotations"] = op["value"]
                        elif op["path"] == "/metadata/annotations/goldenhoop.io~1maintenance-id":
                            if op["op"] == "add":
                                self.node["metadata"].setdefault("annotations", {})["goldenhoop.io/maintenance-id"] = op["value"]
                            elif op["op"] == "remove":
                                self.node["metadata"]["annotations"].pop("goldenhoop.io/maintenance-id")
                        elif op["path"] == "/spec/unschedulable":
                            self.node["spec"]["unschedulable"] = op["value"]
                    self.node["metadata"]["resourceVersion"] = str(int(self.node["metadata"]["resourceVersion"]) + 1)
                elif args[0] == "create":
                    if self.block_eviction:
                        raise self_outer.boot.Refused("PDB refused eviction")
                    eviction = json.loads(kwargs["data"])
                    assert eviction["deleteOptions"]["preconditions"]["uid"] == pod_uid
                    self.pods = []
                elif args[0] == "delete":
                    options = json.loads(kwargs["data"])
                    assert options["preconditions"]["uid"] == uid
                    self.deleted = True
                else:
                    raise AssertionError("unexpected operation")
        self_outer = self
        return journal, FakeKube(), pod_uid

    def test_managed_node_cordon_evict_and_resume_are_uid_bound(self):
        journal, kube, pod_uid = self.maintenance_fixture()
        admin = (*self.admin[:2], kube, self.admin[3])
        with patch.object(self.boot, "managed_k3s_admin", return_value=admin), \
             patch.object(self.boot, "k3s_preflight", return_value={"node": "server"}), \
             patch.object(self.boot.time, "sleep", return_value=None):
            self.boot.cordon_managed_agent(self.request.hex)
            self.assertEqual(json.loads(journal.read_text())["maintenance"]["state"], "cordoned")
            self.boot.drain_managed_agent(self.request.hex)
            self.assertEqual(json.loads(journal.read_text())["maintenance"]["state"], "drained")
            self.boot.resume_managed_agent(self.request.hex)
        self.assertEqual(json.loads(journal.read_text())["maintenance"]["state"], "resumed")
        self.assertFalse(kube.node["spec"]["unschedulable"])
        evictions = [(args, kw) for args, kw in kube.calls if args[0] == "create"]
        self.assertEqual(len(evictions), 1)
        self.assertIn("/eviction", evictions[0][0][2])
        self.assertEqual(json.loads(evictions[0][1]["data"])["deleteOptions"]["preconditions"]["uid"], pod_uid)
        self.assertFalse(any("--force" in args for args, _kw in kube.calls))

    def test_pdb_refusal_and_local_data_leave_node_cordoned(self):
        journal, kube, _pod_uid = self.maintenance_fixture()
        admin = (*self.admin[:2], kube, self.admin[3])
        with patch.object(self.boot, "managed_k3s_admin", return_value=admin), \
             patch.object(self.boot, "k3s_preflight", return_value={"node": "server"}):
            self.boot.cordon_managed_agent(self.request.hex)
            kube.pods[0]["spec"]["volumes"].append({"name": "local", "emptyDir": {}})
            with self.assertRaisesRegex(self.boot.Refused, "本地数据"):
                self.boot.drain_managed_agent(self.request.hex)
            self.assertFalse(any(args[0] == "create" for args, _kw in kube.calls))
            kube.pods[0]["spec"]["volumes"].pop()
            kube.block_eviction = True
            with self.assertRaisesRegex(self.boot.Refused, "PDB"):
                self.boot.drain_managed_agent(self.request.hex)
        self.assertEqual(json.loads(journal.read_text())["maintenance"]["state"], "drain_incomplete")
        self.assertTrue(kube.node["spec"]["unschedulable"])

    def test_resume_does_not_evict_or_discard_a_pod_with_local_data(self):
        _journal, kube, _pod_uid = self.maintenance_fixture()
        admin = (*self.admin[:2], kube, self.admin[3])
        kube.pods[0]["spec"]["volumes"].append({"name": "local", "emptyDir": {}})
        with patch.object(self.boot, "managed_k3s_admin", return_value=admin), \
             patch.object(self.boot, "k3s_preflight", return_value={"node": "server"}):
            self.boot.cordon_managed_agent(self.request.hex)
            self.boot.resume_managed_agent(self.request.hex)
        self.assertFalse(kube.node["spec"]["unschedulable"])
        self.assertEqual(len(kube.pods), 1)
        self.assertFalse(any(args[0] == "create" for args, _kw in kube.calls))

    def test_drain_rejects_a_pod_whose_controller_uid_was_replaced(self):
        _journal, kube, _pod_uid = self.maintenance_fixture()
        admin = (*self.admin[:2], kube, self.admin[3])
        kube.pods[0]["metadata"]["ownerReferences"][0]["uid"] = "77777777-7777-4777-8777-777777777777"
        with patch.object(self.boot, "managed_k3s_admin", return_value=admin), \
             patch.object(self.boot, "k3s_preflight", return_value={"node": "server"}):
            self.boot.cordon_managed_agent(self.request.hex)
            with self.assertRaisesRegex(self.boot.Refused, "控制器不存在或身份已变化"):
                self.boot.drain_managed_agent(self.request.hex)
        self.assertFalse(any(args[0] == "create" for args, _kw in kube.calls))

    def test_changed_uid_control_plane_and_foreign_cordon_are_refused(self):
        _journal, kube, _pod_uid = self.maintenance_fixture()
        admin = (*self.admin[:2], kube, self.admin[3])
        with patch.object(self.boot, "managed_k3s_admin", return_value=admin), \
             patch.object(self.boot, "k3s_preflight", return_value={"node": "server"}):
            kube.node["metadata"]["uid"] = "55555555-5555-4555-8555-555555555555"
            with self.assertRaises(self.boot.Refused):
                self.boot.cordon_managed_agent(self.request.hex)
            kube.node["metadata"]["uid"] = "22222222-2222-4222-8222-222222222222"
            kube.node["metadata"]["labels"]["node-role.kubernetes.io/control-plane"] = ""
            with self.assertRaises(self.boot.Refused):
                self.boot.cordon_managed_agent(self.request.hex)
            del kube.node["metadata"]["labels"]["node-role.kubernetes.io/control-plane"]
            kube.node["spec"]["unschedulable"] = True
            with self.assertRaises(self.boot.Refused):
                self.boot.cordon_managed_agent(self.request.hex)
        self.assertEqual(kube.calls, [])

    def test_retirement_requires_authenticated_stopped_receipt_and_uid_precondition(self):
        journal, kube, _pod_uid = self.maintenance_fixture()
        admin = (*self.admin[:2], kube, self.admin[3])
        with patch.object(self.boot, "managed_k3s_admin", return_value=admin), \
             patch.object(self.boot, "k3s_preflight", return_value={"node": "server"}), \
             patch.object(self.boot.time, "sleep", return_value=None), \
             patch.object(self.boot, "private_transfer_file", side_effect=Path):
            self.boot.cordon_managed_agent(self.request.hex)
            self.boot.drain_managed_agent(self.request.hex)
            challenge_file = self.boot.retirement_challenge(self.request.hex)
            challenge = self.boot.checked_retirement_challenge(json.loads(challenge_file.read_text()), bytes.fromhex("c" * 64))
            payload = {"format": 1, "challenge": challenge, "state": "stopped"}
            receipt_file = self.root / "receipt.json"
            forged = {**payload, "mac": "0" * 64}
            receipt_file.write_text(json.dumps(forged))
            receipt_file.chmod(0o600)
            with self.assertRaises(self.boot.Refused):
                self.boot.retire_confirm(self.request.hex, receipt_file)
            self.assertFalse(kube.deleted)
            forged["mac"] = self.boot.signed_management(payload, bytes.fromhex("c" * 64))
            receipt_file.write_text(json.dumps(forged))
            self.boot.retire_confirm(self.request.hex, receipt_file)
            with self.assertRaises(self.boot.Refused):
                self.boot.retire_confirm(self.request.hex, receipt_file)
        self.assertEqual(json.loads(journal.read_text())["status"], "retired")
        deletes = [(args, kw) for args, kw in kube.calls if args[0] == "delete"]
        self.assertEqual(len(deletes), 1)
        self.assertEqual(json.loads(deletes[0][1]["data"])["preconditions"]["uid"],
                         "22222222-2222-4222-8222-222222222222")
        self.assertIn("--raw", deletes[0][0])
        self.assertFalse(any("--force" in args for args, _kw in kube.calls))

    def test_local_retirement_refuses_active_sandboxes_before_stopping(self):
        home = self.root / "agent"
        home.mkdir(mode=0o700)
        owner = {"request": self.request.hex, "cluster_uid": "cluster-uid", "node": "worker-1",
                 "machine_id": Path("/etc/machine-id").read_text().strip(), "node_ip": "10.8.0.3"}
        self.boot.record(home / "owner.json", owner)
        self.boot.record(home / "agent-ready.json", {"unit_sha256": "d" * 64})
        (home / "management-key").write_text("c" * 64 + "\n")
        (home / "management-key").chmod(0o600)
        (home / "k3s").write_bytes(b"binary")
        challenge = {"format": 1, **owner, "node_uid": "22222222-2222-4222-8222-222222222222",
                     "nonce": "e" * 64, "expires": self.expiry}
        challenge["mac"] = self.boot.signed_management(challenge, bytes.fromhex("c" * 64))
        path, dest = self.root / "challenge.json", self.root / "receipt.json"
        self.boot.record(path, challenge)
        details = {"LoadState": "loaded", "ActiveState": "active", "MainPID": "123", "ControlGroup": "/system.slice/test"}
        with patch.object(self.boot, "K3S_AGENT_HOME", home), \
             patch.object(self.boot.os, "geteuid", return_value=0), \
             patch.object(self.boot, "private_transfer_file", side_effect=Path), \
             patch.object(self.boot, "agent_unit_fingerprint", return_value="d" * 64), \
             patch.object(self.boot, "digest_file", return_value=self.boot.K3S_SHA256), \
             patch.object(self.boot, "agent_service_details", return_value=details), \
             patch.object(Path, "samefile", return_value=True), \
             patch.object(self.boot, "agent_cri_empty", return_value=False), \
             patch.object(self.boot, "run") as command:
            with self.assertRaisesRegex(self.boot.Refused, "仍有沙箱"):
                self.boot.retire_local_agent(path, dest)
            command.assert_not_called()
        self.assertFalse(dest.exists())
        self.assertFalse((home / "retire-checkpoint.json").exists())

    def test_local_retirement_produces_signed_receipt_only_after_stop_and_disable(self):
        home = self.root / "agent"
        home.mkdir(mode=0o700)
        owner = {"request": self.request.hex, "cluster_uid": "cluster-uid", "node": "worker-1",
                 "machine_id": Path("/etc/machine-id").read_text().strip(), "node_ip": "10.8.0.3"}
        self.boot.record(home / "owner.json", owner)
        self.boot.record(home / "agent-ready.json", {"unit_sha256": "d" * 64})
        (home / "management-key").write_text("c" * 64 + "\n")
        (home / "management-key").chmod(0o600)
        (home / "k3s").write_bytes(b"binary")
        challenge = {"format": 1, **owner, "node_uid": "22222222-2222-4222-8222-222222222222",
                     "nonce": "e" * 64, "expires": self.expiry}
        challenge["mac"] = self.boot.signed_management(challenge, bytes.fromhex("c" * 64))
        path, dest = self.root / "challenge.json", self.root / "receipt.json"
        self.boot.record(path, challenge)
        active = {"LoadState": "loaded", "ActiveState": "active", "MainPID": "123",
                  "ControlGroup": "/system.slice/goldenhoop-k3s-agent.service"}
        inactive = {**active, "ActiveState": "inactive", "MainPID": "0"}
        def service_command(args, **_kwargs):
            output = b"disabled\n" if args[1] == "is-enabled" else b""
            return subprocess.CompletedProcess(args, 1 if args[1] == "is-enabled" else 0, output, b"")
        with patch.object(self.boot, "K3S_AGENT_HOME", home), \
             patch.object(self.boot.os, "geteuid", return_value=0), \
             patch.object(self.boot, "private_transfer_file", side_effect=Path), \
             patch.object(self.boot, "agent_unit_fingerprint", return_value="d" * 64), \
             patch.object(self.boot, "digest_file", return_value=self.boot.K3S_SHA256), \
             patch.object(self.boot, "agent_service_details", side_effect=[active, inactive]), \
             patch.object(self.boot, "agent_service_stopped") as stopped, \
             patch.object(self.boot, "install_agent_retirement_fence") as fence, \
             patch.object(Path, "samefile", return_value=True), \
             patch.object(self.boot, "cri_socket_identity", return_value=[1, 2, 3]), \
             patch.object(self.boot, "agent_cri_empty", return_value=True), \
             patch.object(self.boot, "run", side_effect=service_command) as command:
            self.boot.retire_local_agent(path, dest)
        fence.assert_called_once()
        stopped.assert_called_once()
        self.assertEqual([call.args[0][1] for call in command.call_args_list], ["stop", "disable", "is-enabled"])
        receipt = json.loads(dest.read_text())
        mac = receipt.pop("mac")
        self.assertEqual(mac, self.boot.signed_management(receipt, bytes.fromhex("c" * 64)))
        self.assertEqual(receipt["state"], "stopped")
        self.assertNotIn("c" * 64, dest.read_text() + repr(command.call_args_list))
        self.assertEqual(dest.stat().st_mode & 0o777, 0o600)

    def test_retirement_fence_is_idempotent_and_refuses_foreign_dropins(self):
        home, systemd = self.root / "agent", self.root / "systemd"
        home.mkdir(mode=0o700)
        systemd.mkdir(mode=0o700)
        with patch.object(self.boot, "K3S_AGENT_HOME", home), \
             patch.object(self.boot, "SYSTEMD_UNIT_DIR", systemd), \
             patch.object(self.boot, "run") as command, \
             patch.object(self.boot, "agent_service_details") as inspect:
            self.boot.install_agent_retirement_fence("a" * 64)
            self.boot.install_agent_retirement_fence("a" * 64)
            fence = home / "retired.fence"
            dropin = systemd / (self.boot.K3S_AGENT_UNIT + ".d") / "90-goldenhoop-retired.conf"
            self.assertEqual(fence.read_text().strip(), "a" * 64)
            self.assertIn("ConditionPathExists=!" + str(fence), dropin.read_text())
            self.assertEqual(fence.stat().st_mode & 0o777, 0o600)
            self.assertEqual(dropin.stat().st_mode & 0o777, 0o644)
            self.assertEqual(command.call_count, 2)
            self.assertEqual(inspect.call_count, 2)
            (dropin.parent / "foreign.conf").write_text("foreign")
            with self.assertRaisesRegex(self.boot.Refused, "其他覆盖文件"):
                self.boot.install_agent_retirement_fence("a" * 64)

    def test_retirement_checks_the_extracted_k3s_agent_by_inode_and_digest(self):
        launcher = self.root / "k3s"
        launcher.write_bytes(b"launcher")
        data = self.root / "data/data"
        payload = data / ("a" * 64) / "bin/k3s"
        payload.parent.mkdir(parents=True)
        payload.write_bytes(b"extracted")
        (payload.parent / "k3s-agent").symlink_to("k3s")
        (data / "current").symlink_to(payload.parent.parent)
        other = self.root / "another-k3s"
        other.write_bytes(payload.read_bytes())
        with patch.object(self.boot, "K3S_AGENT_HOME", self.root), \
             patch.object(self.boot, "K3S_PAYLOAD_SHA256", hashlib.sha256(b"extracted").hexdigest()):
            self.boot.require_agent_executable(payload, launcher)
            with self.assertRaises(self.boot.Refused):
                self.boot.require_agent_executable(other, launcher)
            payload.write_bytes(b"changed")
            with self.assertRaises(self.boot.Refused):
                self.boot.require_agent_executable(payload, launcher)

    @unittest.skipUnless(sys.platform == "linux" and os.geteuid() == 0, "root-owned Linux CRI socket")
    def test_stopped_cri_requires_the_original_unbound_socket(self):
        endpoint = self.root / "runtime.sock"
        with patch.object(self.boot, "K3S_SOCKET", str(endpoint)):
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
                listener.bind(str(endpoint))
                listener.listen()
                previous = self.boot.cri_socket_identity()
                with self.assertRaises(self.boot.Refused):
                    self.boot.require_cri_stopped(previous)
            self.boot.require_cri_stopped(previous)
            endpoint.rename(self.root / "old.sock")
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as other:
                other.bind(str(endpoint))
            with self.assertRaises(self.boot.Refused):
                self.boot.require_cri_stopped(previous)
            self.assertTrue(endpoint.is_socket())

    def test_retirement_refuses_nonempty_or_wrong_cgroup(self):
        group = self.root / "cgroup/system.slice/goldenhoop-k3s-agent.service"
        group.mkdir(parents=True)
        procs = group / "cgroup.procs"
        procs.write_text("123\n")
        details = {"ActiveState": "inactive", "MainPID": "0"}
        with patch.object(self.boot, "CGROUP_ROOT", self.root / "cgroup"), \
             patch.object(self.boot, "K3S_SOCKET", str(self.root / "absent.sock")):
            with self.assertRaisesRegex(self.boot.Refused, "仍有进程"):
                self.boot.agent_service_stopped(details, 999999999, "/system.slice/goldenhoop-k3s-agent.service")
            procs.write_text("")
            self.boot.agent_service_stopped(details, 999999999, "/system.slice/goldenhoop-k3s-agent.service")
            with self.assertRaisesRegex(self.boot.Refused, "cgroup 身份"):
                self.boot.agent_service_stopped(details, 999999999, "/system.slice/other.service")


class InstallerAssembly(unittest.TestCase):
    @unittest.skipUnless(BASH, "requires Bash")
    def test_switch_language_and_keep_menu_and_source_settings(self):
        rendered = render(ENTRY, "0.1.0-beta.5", {"fixture.tar.gz": "1"*64})
        with tempfile.TemporaryDirectory() as folder:
            entry = Path(folder) / "install.sh"
            entry.write_bytes(rendered.replace(b"/var/lib/goldenhoop-installer", b"empty-host"))
            def start(*args, keys=b""):
                return subprocess.run([BASH, entry, *args], input=keys, cwd=folder, timeout=25,
                                      capture_output=True, check=True)

            english = start("--lang", "en", "--menu-v4", keys=b"3\n0\n5\n0\n0\n")
            self.assertIn("3 Kubernetes cluster", english.stdout.decode())
            self.assertIn("1 Install K3s and GoldenHoop", english.stdout.decode())
            self.assertNotRegex((english.stdout + english.stderr).decode(), "[一-鿿]")
            switched = start("--menu-v4", "--lang", "zh-CN", keys=b"L\n1\nL\n2\n0\n")
            self.assertEqual(switched.stdout.count("1 单机沙箱".encode()), 2)
            self.assertIn(b"1 Single-host sandbox", switched.stdout)
            self.assertIn(b"Download sources", switched.stdout)
            self.assertIn(b"Host checks:", start("--lang", "en", "--help").stdout)
            with patch.dict(os.environ, {"GOLDENHOOP_LANG": "", "LC_ALL": "", "LANG": "en_GB.UTF-8", "LC_MESSAGES": ""}):
                self.assertIn(b"Host checks:", start("--help").stdout)
                self.assertIn("只读检查".encode(), start("--lang", "zh-CN", "--help").stdout)
            self.assertIn(b"Single-host sandbox", start("--lang", "en", "--menu-v3", keys=b"0\n").stdout)
            if sys.platform == "linux":
                configured = start("--lang", "en", "--menu-v4", "--mirror", "https://one.example.test",
                                   keys=b"N\n1\nhttps://two.example.test/cache\nL\n2\nN\n0\n0\n")
                self.assertIn(b"https://one.example.test", configured.stdout)
                self.assertIn(b"https://two.example.test/cache", configured.stdout)
                health = start("--lang", "en", "--check")
                self.assertNotRegex((health.stdout + health.stderr).decode(), "[一-鿿]")
                self.assertIn(b"Single-host sandbox", health.stdout)

    def test_localized_helpers_preserve_valid_python_and_parameters(self):
        rendered = render(ENTRY, "0.1.0-beta.5", {"fixture.tar.gz": "1"*64})
        for language in rendered.split(b"# END installer messages"):
            helpers = re.findall(rb"""cat >"\$scratch/(\w+\.py)" <<'([A-Z_]+)'\n(.*?)\n\2\n""", language, re.S)
            self.assertGreaterEqual(len(helpers), 7)
            for name, _, program in helpers:
                compile(program, name.decode(), "exec")
        sources = {k: (REPO / p).read_bytes().replace(b"\r\n", b"\n")
                   for k, p in release_installer.BOOTSTRAP_SOURCES.items()}
        sources[release_installer.ENGLISH] = (REPO / release_installer.CATALOG).read_bytes().replace(
            b"Missing $1. $2", b"Missing $1")
        with self.assertRaisesRegex(ValueError, "translation changes parameters"):
            render(ENTRY, "0.1.0-beta.5", {"fixture.tar.gz": "1"*64}, sources)

    def test_independent_storage_assets_are_byte_exact_and_unique(self):
        from installer_dependency_release import export_storage, STORAGE_ASSETS
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for files in (list(STORAGE_ASSETS), ["postgres.oci.tar"], [*STORAGE_ASSETS, "s3.oci.tar"]):
                with self.subTest(files=files), tempfile.TemporaryDirectory() as target:
                    with tarfile.open(root / "pack", "w:gz") as source:
                        for name in files:
                            obj = tarfile.TarInfo(name)
                            obj.size = len(name)
                            source.addfile(obj, io.BytesIO(name.encode()))
                    if files == list(STORAGE_ASSETS):
                        export_storage(root / "pack", Path(target))
                        for src, dst in STORAGE_ASSETS.items():
                            self.assertEqual((Path(target) / dst).read_bytes(), src.encode())
                    else:
                        with self.assertRaises(ValueError):
                            export_storage(root / "pack", Path(target))

    def test_rendered_cluster_includes_all_runtime_helpers(self):
        rendered = render(ENTRY, "0.1.0-beta.4", {"fixture.tar.gz": "0" * 64})
        self.assertNotIn(b"@GOLDENHOOP_INSTALLER_", rendered)
        with tempfile.TemporaryDirectory() as directory:
            media = Path(directory)
            for module in ("bootstrap", "cluster_bootstrap", "cluster_runtime", "cluster_storage", "cluster_recovery", "installer_download"):
                marker = "GOLDENHOOP_" + module.upper()
                header = f"cat >\"$scratch/{module}.py\" <<'{marker}'\n".encode()
                self.assertEqual(rendered.count(header), 2)
                body, footer, _ = rendered.split(header, 1)[1].partition(f"\n{marker}\n".encode())
                self.assertTrue(footer)
                source = (REPO / f"packaging/installer/{module}.py").read_bytes().replace(b"\r\n", b"\n")
                self.assertEqual(body, source.rstrip(b"\n"))
                (media / f"{module}.py").write_bytes(body)
            if sys.platform == "linux":
                subprocess.run([sys.executable, "-IB", "cluster_bootstrap.py", "--help"],
                               cwd=media, capture_output=True, check=True, timeout=20)

    def test_offline_guest_imports_from_declared_media(self):
        with tempfile.TemporaryDirectory() as directory:
            media = Path(directory)
            for filename in installer_offline_vm.SOURCES:
                shutil.copyfile(REPO / "tests" / filename, media / filename)
            env = {key: value for key, value in os.environ.items() if not key.startswith("PYTHON")}
            result = subprocess.run(
                [sys.executable, "-B", "-s", str(media / "installer_offline_vm_guest.py"), "--help"],
                cwd=media, env=env, capture_output=True, timeout=20,
            )
            self.assertEqual(result.returncode, 0, result.stderr.decode(errors="replace"))

    def test_build_reads_distribution_schema_from_release_source(self):
        version = "0.1.0-beta.3"
        source = "a" * 40
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            host = root / "host.tar.gz"
            host.write_bytes(b"host fixture")
            dist = root / release_installer.DIST
            dist.mkdir()
            (dist / release_installer.RECEIPT).write_text('{"run_attempt": 1}', encoding="utf-8")

            def archive(_root, _name, _source, files, _programs):
                return SimpleNamespace(files=dict.fromkeys(files, "fixture-digest"))

            def hashes(_repo, _source, files):
                return dict.fromkeys(files, "fixture-digest")

            for schema in (4, 5):
                cargo = f"[workspace.metadata.goldenhoop]\ndistribution = {schema}\n".encode()
                with (
                    self.subTest(schema=schema),
                    patch.object(release_installer, "dependencies",
                                 return_value={release_installer.HOST + ".tar.gz": host}),
                    patch.object(release_installer, "read_archive", side_effect=archive),
                    patch.object(release_installer, "git_hashes", side_effect=hashes),
                    patch.object(release_installer.subprocess, "check_output", return_value=cargo),
                    patch.object(release_installer, "read_receipt",
                                 side_effect=RuntimeError("stop before Linux installer execution")) as receipt,
                ):
                    with self.assertRaisesRegex(RuntimeError, "stop before Linux installer execution"):
                        release_installer.build(root, root / "out", version, source, "1", "1", root, root)
                    receipt.assert_called_once_with(
                        dist, version, source, "1", 1, hashlib.sha256(host.read_bytes()).hexdigest(), schema, root)


class InstallerEntry(unittest.TestCase):
    @unittest.skipUnless(sys.platform == "linux" and os.geteuid() == 0, "root-owned deployment plan")
    def test_deployment_file_roundtrip_requires_the_same_version_and_fixed_fields(self):
        with tempfile.TemporaryDirectory(dir="/var/lib") as private:
            plan = Path(private) / "example.json"
            def menu(keys):
                return subprocess.run([BASH, self.entry], input="".join(f"{v}\n" for v in keys).encode(),
                                      capture_output=True, timeout=10)
            generated = menu([3, 8, 1, plan, 1, 1, "example", 0])
            self.assertEqual(generated.returncode, 0, generated.stderr)
            self.assertEqual(plan.stat().st_mode & 0o777, 0o600)
            data = json.loads(plan.read_bytes())
            self.assertEqual(data, {"format":1, "version":"0.1.0-beta.3", "local":"docker",
                                    "cluster":"k3s", "namespace":"example"})
            self.assertEqual(menu([3, 8, 2, plan, 0, 0]).returncode, 0)
            for change in ({"version":"0.1.0-beta.2"}, {"local":"trusted"}, {"extra":"never evaluated"},
                           {"namespace":"example\n1"}, {"namespace":"kube-system"}):
                plan.write_text(json.dumps(data | change))
                self.assertNotEqual(menu([3, 8, 2, plan, 0]).returncode, 0)

    def setUp(self):
        language = patch.dict(os.environ, {"GOLDENHOOP_LANG": "zh-CN"})
        language.start()
        self.addCleanup(language.stop)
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
        result = subprocess.run(command, input=b"?\n3\n5\n0\n0\n", cwd=self.root, capture_output=True, timeout=15)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("同时部署".encode(), result.stderr)
        self.assertIn(b"0.1.0-beta.3", result.stdout)
        menu = result.stdout.decode().split("高级部署\n", 1)[0]
        self.assertRegex(menu, r"(?m)^6\s+[^\n]*(?:Kubernetes|集群)")
        self.assertRegex(menu, r"(?m)^7\s+[^\n]*(?:单机|本机)[^\n]*(?:Kubernetes|集群)")
        self.assertIn("0 到 14", menu)
        self.assertIn("13 安装实例配额", menu)
        self.assertIn("14 灾备管理", menu)
        self.assertRegex(menu, r"(?m)^12\s+.*MCP.*模板.*联网")
        self.assertNotIn(b"@", self.entry.read_bytes().split(b"readonly version=", 1)[1].splitlines()[0])

    @unittest.skipUnless(BASH, "requires Bash")
    def test_unsupported_combination_is_not_substituted(self):
        result = subprocess.run([BASH, str(self.entry)], input=b"3\n5\n9\n",
                                capture_output=True, timeout=15)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("未知本机组合".encode(), result.stderr)

    @unittest.skipUnless(BASH, "requires Bash")
    def test_task_menu_distinguishes_fresh_and_existing_hosts_without_reading_secrets(self):
        source = self.entry.read_text(encoding="utf-8")
        for fmt, path in (("/var/lib/goldenhoop-installer", "installed"), ("/etc/goldenhoop-desktop", "desktop"),
                          ("/usr/local/bin/goldenhoop-desktop", "launcher")):
            source = source.replace(fmt, path)
        self.entry.write_text(source, encoding="utf-8", newline="\n")

        def menu(keys):
            result = subprocess.run([BASH, self.entry, "--menu-v4"], input=keys, cwd=self.root,
                                    capture_output=True, timeout=20)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertNotIn(b"private-token", result.stdout + result.stderr)
            return result.stdout.decode()

        first = menu(b"3\n0\n4\n0\n5\n0\n0\n")
        self.assertIn("1 单机沙箱", first)
        self.assertIn("2 可休眠桌面", first)
        self.assertIn("安装 K3s 和 GoldenHoop", first)
        self.assertIn("多台服务器", first)
        self.assertIn("两套独立服务", first)
        self.assertNotIn("移除组件", first)
        self.assertNotIn("14 灾备管理", first)
        # The real release sequence retires the dual-runtime desktop, then
        # installs Docker alongside a prepared cluster on the very same host.
        desktop = self.root / "desktop"
        desktop.mkdir()
        (desktop / "install.json").write_text("{}")
        (desktop / "retiring").write_text("private-token")
        launcher = self.root / "launcher"
        launcher.touch()
        self.assertIn("管理中心", menu(b"0\n"))
        launcher.unlink()
        retired = menu(b"5\n3\n2\n0\n0\n")
        self.assertIn("旧桌面已卸载", retired)
        self.assertIn("选择安装范围", retired)
        self.assertNotIn("使用「服务状态与日志」", retired)
        record = self.root / "installed/docker/receipt"
        record.parent.mkdir(parents=True)
        record.write_text("private-token", encoding="utf-8")
        stopped = menu(b"0\n")
        self.assertIn("服务未就绪", stopped)
        self.assertNotIn("1 查看连接", stopped)
        self.assertNotIn("4 资源配额", stopped)
        self.assertNotIn("private-token", stopped)
        self.entry.write_text(source.replace("refresh_instances() {", """
refresh_instances() { docker_ready=yes; ready_ports=(18080); }
unused_refresh() {"""), encoding="utf-8", newline="\n")
        existing = menu(b"1\n9\n1\n0\n0\n")
        self.assertIn("管理中心", existing)
        self.assertIn("单机沙箱", existing)
        self.assertIn("127.0.0.1:18080/console/", existing)
        self.assertIn("ssh -N -L 127.0.0.1:18080:127.0.0.1:18080 -o ExitOnForwardFailure=yes -o ServerAliveInterval=30 user@linux-host", existing)
        self.assertNotIn("127.0.0.1:17892/desktop/", existing)
        self.assertEqual(record.read_bytes(), b"private-token")

    @unittest.skipUnless(BASH and sys.platform == "linux" and os.geteuid() == 0, "requires a private Linux root")
    def test_recovery_home_identifies_a_partial_cluster_and_rejects_changed_ownership(self):
        root = self.root / "state"
        root.mkdir(mode=0o700)
        ip = "192.168.1.2"
        key = hashlib.sha256(f"k3s:{ip}:sample".encode()).hexdigest()[:20]
        folder = root / ("cluster-" + key)
        folder.mkdir(mode=0o700)
        original = {"owner": "a" * 16, "identity": {"mode": "k3s", "version": "0.1.0-beta.4",
                    "host": {"address": ip}, "namespace": "sample", "external_storage": None},
                    "ports": {"api": 17895, "postgres": 17432, "s3": 17900, "node": 18443}}
        record = folder / "owner.json"
        record.write_text(json.dumps(original))
        record.chmod(0o600)
        source = self.entry.read_text().replace("/var/lib/goldenhoop-installer", str(root))
        self.entry.write_text(source, newline="\n")

        def view():
            proc = subprocess.run([BASH, self.entry, "--menu-v4"], input=b"0\n", capture_output=True, timeout=20)
            self.assertEqual(proc.returncode, 0, proc.stderr)
            return proc.stdout.decode()

        preview = view()
        self.assertIn("自动修复并继续安装", preview)
        self.assertIn("sample", preview)
        self.assertNotIn("资源配额", preview)
        self.assertFalse((folder / "api-token").exists())
        original["identity"]["namespace"] = "replaced"
        record.write_text(json.dumps(original))
        rejected = view()
        self.assertIn("校验失败", rejected)
        self.assertNotIn("自动修复并继续安装", rejected)

    @unittest.skipUnless(BASH and sys.platform == "linux", "requires a Linux pseudo-terminal")
    def test_terminal_is_task_first_and_accepts_arrows_without_user_flags(self):
        import pty
        import select
        import time

        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        proc = subprocess.Popen([BASH, self.entry], cwd=self.root, env={**os.environ, "TERM": "xterm", "GOLDENHOOP_LANG": "zh-CN"},
                                stdin=slave, stdout=slave, stderr=slave, start_new_session=True)
        seen = bytearray()

        def expect(text):
            marker = text.encode()
            deadline = time.monotonic() + 8
            while marker not in seen:
                self.assertIsNone(proc.poll(), seen)
                self.assertGreater(deadline, time.monotonic(), seen)
                if select.select([master], [], [], 0.2)[0]:
                    seen.extend(os.read(master, 8192))
            del seen[:seen.index(marker) + len(marker)]

        try:
            expect("› 1 单机沙箱")
            # Unrecognised digits cannot accept the default when Enter follows.
            os.write(master, b"8\n")
            expect("无效按键")
            expect("› 1 单机沙箱")
            os.write(master, b"\x1b[B\x1b[B\n")
            expect("你有 Kubernetes 集群吗")
            expect("› 1 在这台服务器")
            os.write(master, b"0\n")
            expect("› 1 单机沙箱")
            os.write(master, b"0\n")
            self.assertEqual(proc.wait(timeout=5), 0)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()

    @unittest.skipUnless(BASH and sys.platform == "linux", "rendered offline MCP entry")
    def test_offline_mcp_template_before_install_does_not_default_live_operations(self):
        package = self.root / "goldenhoop-kubernetes-linux-amd64.tar.gz"
        tool = b'#!/bin/sh\nprintf "cli %s\\n" "$*"\n'
        with tarfile.open(package, "w:gz") as tar:
            item = tarfile.TarInfo("./bin/goldenhoop")
            item.size, item.mode = len(tool), 0o755
            tar.addfile(item, io.BytesIO(tool))
        pins = {package.name: hashlib.sha256(package.read_bytes()).hexdigest()}
        entry = render(ENTRY, "0.1.0-beta.5", pins).replace(b"/var/lib/goldenhoop-installer", b"no-local-install")
        self.entry.write_bytes(entry)
        inputs = {package.name: package, self.entry.name: self.entry}
        create_offline(self.archive, inputs, {**pins, self.entry.name: hashlib.sha256(entry).hexdigest()})
        for choice in (1, 2, 3):
            keys = f"S\n{self.archive}\n5\n6\n{choice}\n\n0\n".encode()
            result = subprocess.run([BASH, self.entry, "--menu-v4"], input=keys, cwd=self.root,
                                    capture_output=True, timeout=15, check=True)
            self.assertNotIn("输入实例 API 令牌", result.stderr.decode())
            if choice == 1:
                self.assertIn(b"cli --endpoint http://127.0.0.1:17892 mcp --config", result.stdout)
            else:
                self.assertNotIn(b"cli --endpoint", result.stdout)

    @unittest.skipUnless(BASH and sys.platform == "linux", "Linux air-gap source selection")
    def test_v4_offline_source_matches_the_actual_installer_before_showing_ready(self):
        data = self.root / self.name
        data.write_bytes(self.content)
        inputs = {self.name: data, self.entry.name: self.entry}
        create_offline(self.archive, inputs, {**self.pins, self.entry.name: hashlib.sha256(self.entry.read_bytes()).hexdigest()})
        command = [BASH, self.entry, "--menu-v4"]
        keys = f"s\n{self.archive}\ns\n2\n0\n".encode()
        accepted = subprocess.run(command, input=keys, capture_output=True, timeout=15)
        self.assertEqual(accepted.returncode, 0, accepted.stderr)
        self.assertIn("版本和清单已匹配", accepted.stdout.decode())
        self.assertIn("安装来源  离线包", accepted.stdout.decode())
        self.assertEqual(accepted.stdout.decode().count("安装来源  在线下载"), 2)
        self.entry.write_bytes(self.entry.read_bytes() + b"# another build\n")
        refused = subprocess.run(command, input=keys, capture_output=True, timeout=15)
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn("清单与当前向导版本不匹配", refused.stderr.decode())
        self.assertNotIn("安装来源  离线包", refused.stdout.decode())

    def routed(self, keys, *, env=None, current=False):
        """Drive the rendered menu, replacing host dependencies with recording doubles."""
        rendered = self.entry.read_text(encoding="utf-8")
        functions, main = rendered.split("\n# Installer entry\n", 1)
        # The plan must stay in the test directory even when running tests as root.
        self.assertEqual(functions.count("prefix=/var/lib/goldenhoop-installer\n"), 2)
        functions = functions.replace("prefix=/var/lib/goldenhoop-installer\n", 'prefix="$PWD/plans"\n')
        fixture = r'''
scratch="$PWD/inputs"
linux_host() { :; }
require_kvm() { :; }
desktop_check() { :; }
need() { echo "NEED:$1"; }
docker_check() { :; }
fetch_assets() {
    scratch="$PWD/inputs"
    echo "FETCH:$*"
    if [[ -z $offline ]]; then echo SOURCE:online
    elif [[ $offline -ef "$PWD/offline.tar.gz" ]]; then echo SOURCE:offline
    else exit 83; fi
}
activate_cluster() { echo "unexpected service activation" >&2; exit 84; }
cluster_online() { echo "ONLINE-CLUSTER:$1:$2"; cluster_applied=${FIXTURE_CLUSTER_APPLIED:-yes}; }
autoselect_offline_dependencies() { [[ ${FIXTURE_AUTO_DEPS:-} != yes ]] || dependency_cache="$PWD/deps"; }
stat() { [[ $3 == -- && $4 == "$PWD/plans"* ]] || exit 79; echo 0:700; }
tar() { :; }
python3() {
    if [[ $2 == -c ]]; then printf '%064d\n' 1
    elif [[ $2 == "$scratch/kube/bin/goldenhoop-cluster.py" ]]; then echo "CLUSTER:${*:3}"
    elif [[ $2 == "$scratch/cluster_bootstrap.py" ]]; then echo "K3S-MANAGE:${*:3}"
    else exit 80; fi
}
bash() {
    case $1 in
      "$scratch/desktop/goldenhoop-desktop/install.sh") shift; echo "INSTALL:desktop $*";;
      "$scratch/goldenhoop-docker.sh") shift
        case $1 in load-accepted-agent) printf 'sha256:%064d\n' 1;;
          install-accepted) echo "INSTALL:docker ${!#}";;
          manage) echo "MANAGE:${*:2}";; *) exit 81;; esac;;
      *) exit 82;;
    esac
}
# Prompt reads still come from stdin. Put the fixture's real, absolute kubeconfig
# path in the same format on Git Bash and Linux, without touching any user's file.
ask() { echo "ASK:$1" >&2; IFS= read -r REPLY || exit 0; [[ $REPLY != TEST_CONFIG ]] || REPLY="$PWD/config"; }
'''
        driver = self.root / "menu-test.sh"
        driver.write_bytes((functions + "\n" + fixture + "\n# Installer entry\n" + main).encode())
        (self.root / "config").touch()
        # Preserve Unix menu newlines on Windows instead of feeding CR to read.
        cmd = [BASH, str(driver), "--menu-v4" if current else "--menu-v3"]
        run = subprocess.run(cmd, cwd=self.root, env={**os.environ, **(env or {})}, input="".join(f"{k}\n" for k in keys).encode(),
                             capture_output=True, timeout=15)
        return subprocess.CompletedProcess(run.args, run.returncode, run.stdout.decode(), run.stderr.decode())

    @unittest.skipUnless(BASH, "requires Bash")
    def test_task_menu_cluster_choices_and_approved_pair_reach_the_same_backends(self):
        for keys, expected in [([3, 1], "k3s:none"), ([3, 3], "existing:none"),
                               ([4, 1, 1], "k3s:docker"), ([4, 4, 3], "existing:commands")]:
            result = self.routed([*keys, 0], current=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("ONLINE-CLUSTER:" + expected, result.stdout)
        route = release_installer.combined_menu_path(ENTRY)
        keys = [*route, "TEST_CONFIG", "context", "namespace", ""]
        for approved in (0, 1):
            result = self.routed([*keys, approved, 0], current=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stderr.count("确认执行以上计划"), 1)
            self.assertIn("--plan-only", result.stdout)
            self.assertEqual("INSTALL:docker isolated" in result.stdout, bool(approved))
            self.assertEqual("--confirm-plan" in result.stdout, bool(approved))

    @unittest.skipUnless(BASH, "requires Bash")
    def test_management_shortcut_and_legacy_route_discover_without_changing_files(self):
        # Replace only the three discovery paths with private test fixtures.
        root = self.root / "discovery"
        docker = root / "docker"
        docker.mkdir(parents=True)
        (docker / "receipt").write_text("private-secret", encoding="utf-8")
        desktop = root / "install.json"
        desktop.write_text("private-secret", encoding="utf-8")
        owner = root / "owner.json"
        owner.write_text("private-secret", encoding="utf-8")
        source = self.entry.read_text(encoding="utf-8")
        source = source.replace("readonly docker_home=/var/lib/goldenhoop-installer/docker",
                                f"readonly docker_home='{docker.as_posix()}'")
        source = source.replace("/etc/goldenhoop-desktop/install.json", desktop.as_posix())
        source = source.replace("/var/lib/goldenhoop-installer/k3s/owner.json", owner.as_posix())
        entry = self.root / "discovery-entry.sh"
        entry.write_text(source, encoding="utf-8", newline="\n")
        before = {p: p.read_bytes() for p in (docker / "receipt", desktop, owner)}
        outputs = []
        for keys in (b"8\n4\n0\n", b"3\n4\n4\n0\n"):
            run = subprocess.run([BASH, str(entry)], input=keys, cwd=self.root, check=False,
                                 capture_output=True, timeout=15)
            self.assertEqual(run.returncode, 0, run.stderr)
            self.assertNotIn(b"private-secret", run.stdout + run.stderr)
            output = run.stdout.decode()
            self.assertIn("Docker：发现向导安装记录", output)
            self.assertIn("Firecracker：发现安装记录", output)
            self.assertIn("K3s：发现本机所有权记录", output)
            self.assertIn("发现记录不代表服务健康", output)
            outputs.append(output.split("本机安装记录（只读", 1)[1].split("本次检查未读取凭据", 1)[0])
        self.assertEqual(*outputs)
        self.assertEqual(before, {p: p.read_bytes() for p in before})

    @unittest.skipUnless(BASH, "requires Bash")
    def test_docker_plan_menu_requires_confirmation_before_reapply(self):
        for choice, action in [(1, "export-plan"), (2, "check-plan"), (3, "reapply-plan")]:
            with self.subTest(choice=choice):
                keys = [8, 5, choice, "/private/plans/plan.json"]
                if choice == 3:
                    cancelled = self.routed([*keys, 0, 0])
                    self.assertEqual(cancelled.returncode, 0, cancelled.stderr)
                    self.assertNotIn("MANAGE:", cancelled.stdout)
                    keys.append(1)
                run = self.routed([*keys, 0])
                self.assertEqual(run.returncode, 0, run.stderr)
                self.assertIn("MANAGE:/var/lib/goldenhoop-installer/docker 0.1.0-beta.3 "
                              + action + " /private/plans/plan.json", run.stdout)

    @unittest.skipUnless(BASH, "requires Bash")
    def test_k3s_management_uses_explicit_confirmation_for_token_changes(self):
        for keys, expected in [([8, 7, 1, 0], "--list-managed-k3s-nodes"),
                               ([8, 7, 2, 1, 0], "--join-token-create"),
                               ([8, 7, 3, "1" * 32, 1, 0], "--join-token-revoke " + "1" * 32),
                               ([8, 7, 4, 0], "--join-token-records"),
                               ([8, 7, 5, "1" * 32, "worker-1", "b" * 32, "10.8.0.3", 1, 0],
                                "--join-target-bind " + "1" * 32 + " worker-1 " + "b" * 32 + " 10.8.0.3"),
                               ([8, 7, 6, "1" * 32, 1, 0], "--join-target-confirm " + "1" * 32),
                               ([8, 7, 7, "1" * 32, 1, 0], "--agent-cordon " + "1" * 32),
                               ([8, 7, 8, "1" * 32, 1, 0], "--agent-drain " + "1" * 32),
                               ([8, 7, 9, "1" * 32, 1, 0], "--agent-resume " + "1" * 32),
                               ([8, 7, 10, "1" * 32, 1, 0], "--agent-retire-prepare " + "1" * 32),
                               ([8, 7, 11, "1" * 32, "/private/receipt", 1, 0],
                                "--agent-retire-confirm " + "1" * 32 + " /private/receipt")]:
            run = self.routed(keys)
            self.assertEqual(run.returncode, 0, run.stderr)
            self.assertIn("K3S-MANAGE:" + expected, run.stdout)
        for keys in ([8, 7, 2, 0, 0], [8, 7, 3, "1" * 32, 0, 0]):
            run = self.routed(keys)
            self.assertEqual(run.returncode, 0, run.stderr)
            self.assertNotIn("K3S-MANAGE:", run.stdout)

    @unittest.skipUnless(BASH, "requires Bash")
    def test_main_cluster_multinode_and_management_preserve_old_routes(self):
        cancelled = self.routed([6, 4, 0], env={"FIXTURE_CLUSTER_APPLIED": "no"})
        self.assertEqual(cancelled.returncode, 0, cancelled.stderr)
        self.assertIn("ONLINE-CLUSTER:k3s:none", cancelled.stdout)
        self.assertNotIn("K3S-MANAGE:", cancelled.stdout)
        created = self.routed([6, 4, 1, "worker-1", "b" * 32, "10.8.0.3", 1, 0])
        self.assertEqual(created.returncode, 0, created.stderr)
        self.assertIn("K3S-MANAGE:--join-token-create-bound worker-1 " + "b" * 32 + " 10.8.0.3", created.stdout)
        listing = self.routed([6, 5, 1, 0])
        self.assertEqual(listing.returncode, 0, listing.stderr)
        self.assertIn("K3S-MANAGE:--list-managed-k3s-nodes", listing.stdout)

    @unittest.skipUnless(BASH, "requires Bash")
    def test_automatic_agent_online_route_requires_confirmation(self):
        cancelled = self.routed([11, "/private/join.json", 0, 0])
        self.assertEqual(cancelled.returncode, 0, cancelled.stderr)
        self.assertNotIn("K3S-MANAGE:", cancelled.stdout)
        accepted = self.routed([11, "/private/join.json", 1, 0])
        self.assertEqual(accepted.returncode, 0, accepted.stderr)
        self.assertIn("K3S-MANAGE:--join-k3s-agent-online /private/join.json", accepted.stdout)

    @unittest.skipUnless(BASH, "requires Bash")
    def test_automatic_agent_offline_route_requires_a_selected_pack(self):
        self.archive.touch()
        keys = [4, self.archive.name, 11, "/private/join.json", 1, 0]
        missing = self.routed(keys)
        self.assertNotEqual(missing.returncode, 0)
        self.assertNotIn("K3S-MANAGE:", missing.stdout)
        selected = self.routed(keys, env={"FIXTURE_AUTO_DEPS": "yes"})
        self.assertEqual(selected.returncode, 0, selected.stderr)
        self.assertIn("K3S-MANAGE:--join-k3s-agent-offline /private/join.json ", selected.stdout)
        self.assertIn("/deps", selected.stdout)

    @unittest.skipUnless(BASH, "requires Bash")
    def test_agent_join_menu_requires_confirmation(self):
        keys = [9, "/private/join.json", "/private/k3s", "/private/images.tar.zst"]
        cancelled = self.routed([*keys, 0, 0])
        self.assertEqual(cancelled.returncode, 0, cancelled.stderr)
        self.assertNotIn("K3S-MANAGE:", cancelled.stdout)
        accepted = self.routed([*keys, 1, 0])
        self.assertEqual(accepted.returncode, 0, accepted.stderr)
        self.assertIn("K3S-MANAGE:--join-k3s-agent /private/join.json /private/k3s /private/images.tar.zst",
                      accepted.stdout)

    @unittest.skipUnless(BASH, "requires Bash")
    def test_local_agent_retirement_menu_requires_confirmation(self):
        keys = [10, "/private/request.json", "/private/receipt.json"]
        cancelled = self.routed([*keys, 0, 0])
        self.assertEqual(cancelled.returncode, 0, cancelled.stderr)
        self.assertNotIn("K3S-MANAGE:", cancelled.stdout)
        accepted = self.routed([*keys, 1, 0])
        self.assertEqual(accepted.returncode, 0, accepted.stderr)
        self.assertIn("K3S-MANAGE:--agent-retire-local /private/request.json /private/receipt.json", accepted.stdout)

    @unittest.skipUnless(sys.platform == "linux" and BASH, "Linux offline SQLite menu")
    def test_offline_sqlite_menu_cancels_or_invokes_the_chosen_binary(self):
        candidate = self.root / "candidate"
        marker = self.root / "called"
        candidate.write_text("#!/bin/sh\nprintf '%s\\n' \"$@\" > '" + str(marker) + "'\n")
        candidate.chmod(0o700)
        db = self.root / "control.db"
        db.touch()
        dest = self.root / "new-backup"
        digest = hashlib.sha256(candidate.read_bytes()).hexdigest()
        source = self.entry.read_text(encoding="utf-8")
        before, main = source.split("\n# Installer entry\n", 1)
        # Exercise argument and confirmation routing with a fake candidate only;
        # the production Rust preparer owns the real filesystem and SQLite checks.
        fixture = "\nlinux_host() { :; }\nstat() { printf '0:700\\n'; }\npython3() { :; }\n"
        driver = self.root / "sqlite-menu.sh"
        driver.write_text(before + fixture + "\n# Installer entry\n" + main, encoding="utf-8")
        prefix = ["8", "6", str(candidate), digest, str(db),
                  "11111111-1111-4111-8111-111111111111", "33", str(dest)]
        for answer in ("0", "1"):
            run = subprocess.run([BASH, str(driver)], cwd=self.root,
                                 input="\n".join([*prefix, answer, "0", ""]).encode(),
                                 capture_output=True, timeout=15, check=False)
            self.assertEqual(run.returncode, 0, run.stderr)
            self.assertEqual(marker.exists(), answer == "1")
        self.assertEqual(marker.read_text().splitlines(), [
            "--database", str(db), "prepare-sqlite-upgrade", "--installation",
            "11111111-1111-4111-8111-111111111111", "--from-schema", "33", "--output", str(dest)])
        self.assertFalse(dest.exists())

    @unittest.skipUnless(BASH, "requires Bash")
    def test_k3s_and_existing_use_the_same_deployer_with_or_without_local_service(self):
        for keys, expected in [([6, 1], "k3s:none"), ([6, 2], "existing:none"),
                               ([7, 1, 1], "k3s:docker"), ([7, 4, 2], "existing:commands")]:
            with self.subTest(keys=keys):
                run = self.routed([*keys, 0])
                self.assertEqual(run.returncode, 0, run.stderr)
                self.assertEqual([line for line in run.stdout.splitlines() if line.startswith("ONLINE-CLUSTER:")],
                                 ["ONLINE-CLUSTER:" + expected])

    @unittest.skipUnless(BASH, "requires Bash")
    def test_main_cluster_shortcuts_use_the_same_online_and_offline_install_plans(self):
        data = self.root / self.name
        data.write_bytes(self.content)
        create_offline(self.archive, {self.name: data}, self.pins)
        for direct, legacy, local in [(6, 3, []), (7, 5, [1])]:
            for source in ("online", "offline"):
                with self.subTest(direct=direct, source=source):
                    prefix = [4, self.archive.name] if source == "offline" else []
                    steps = [*local, 1, 1, "TEST_CONFIG", "selected-ctx", "selected-ns", "", 1, 0]
                    effects = []
                    for route in ([direct, *local, 3], [3, legacy, *local]):
                        run = self.routed([*prefix, *route, *steps[len(local):]])
                        self.assertEqual(run.returncode, 0, run.stderr)
                        self.assertEqual(run.stderr.count("确认执行以上计划"), 1)
                        lines = run.stdout.splitlines()
                        self.assertEqual([s for s in lines if s.startswith("SOURCE:")],
                                         [f"SOURCE:{source}"] * (2 if local else 1))
                        self.assertEqual([s for s in lines if s.startswith("INSTALL:")],
                                         ["INSTALL:docker isolated"] if local else [])
                        preview, apply = [s for s in lines if s.startswith("CLUSTER:")]
                        self.assertIn("--backend gvisor --role scope", preview)
                        self.assertIn("--context selected-ctx --namespace selected-ns", preview)
                        self.assertTrue(preview.endswith(" --plan-only"), preview)
                        self.assertEqual(apply, preview.removesuffix("--plan-only") + "--confirm-plan " + "0" * 63 + "1")
                        # Only the per-invocation plan directory should differ between aliases.
                        effects.append([re.sub(r"/plan\.[^/]+/cluster", "/PLAN/cluster", s) for s in lines
                                        if s.startswith(("FETCH:", "CLUSTER:", "INSTALL:"))])
                    self.assertEqual(*effects)

    @unittest.skipUnless(BASH, "requires Bash")
    def test_main_cluster_shortcuts_return_cancel_or_exit_without_applying(self):
        # A trailing exit must end input processing; keys after it must never reach a submenu.
        for route, tail, prompt, previewed in [
            ([6], [0], "Kubernetes：", False),
            ([7], [0], "本机选择", False),
            ([7, 1], [3, 1, 0], "集群组件", False),
            ([6], [3, 1, 1, "TEST_CONFIG", "ctx", "ns", "", 0], "确认执行以上计划", True),
            ([7, 1], [3, 1, 1, "TEST_CONFIG", "ctx", "ns", "", 0], "确认执行以上计划", True),
        ]:
            with self.subTest(route=route, tail=tail):
                run = self.routed([*route, *tail, 0, 7, 9])
                self.assertEqual(run.returncode, 0, run.stderr)
                self.assertIn(prompt, run.stderr)
                self.assertEqual(run.stderr.count("请输入编号"), 2)
                self.assertEqual("--plan-only" in run.stdout, previewed)
                self.assertEqual("FETCH:" in run.stdout, previewed)
                self.assertNotIn("INSTALL:", run.stdout)
                self.assertNotIn("--confirm-plan", run.stdout)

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
