"""Replay decisions at the installer, Kubernetes and CRI observation boundaries."""

from copy import deepcopy
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
from uuid import uuid4

import installer_multinode_contract as contract
import installer_multinode_vm as owner
import installer_multinode_vm_guest as guest


class MultiNodeChecks(unittest.TestCase):
    def test_step_reports_only_the_guest_source_location(self):
        guest_file = guest.MEDIA / "installer_multinode_vm_guest.py"
        failure = subprocess.CalledProcessError(
            1, ["ssh"], stderr=f'  File "{guest_file}", line 260, in seed_step\nprivate test input'.encode())
        with patch.object(owner.Guest, "ssh", side_effect=failure):
            with self.assertRaisesRegex(AssertionError, r"^seed failed at installer_multinode_vm_guest.py:260 \(exit 1\)$"):
                owner.Guest.step(object.__new__(owner.Guest), "seed", timeout=3)

    def test_seed_entry_dispatches_to_the_control_node_installer(self):
        machine = "c" * 32
        release = Path("release.tar.gz")
        stdin = SimpleNamespace(buffer=io.BytesIO(machine.encode()))
        with tempfile.TemporaryDirectory() as temp:
            receipt = str(Path(temp) / "{}.json")
            with (
                patch.object(sys, "argv", ["guest", "seed"]),
                patch.object(sys, "stdin", stdin),
                patch.object(guest.os, "geteuid", return_value=0, create=True),
                patch.object(guest.os, "umask"),
                patch.object(guest, "output", return_value="kvm"),
                patch.object(guest, "RECEIPT", receipt),
                patch.object(guest, "read_inputs", return_value=(Path("pack"), release)) as read,
                patch.object(guest, "seed") as seed,
            ):
                guest.main()
            report = json.loads(Path(receipt.format("seed")).read_bytes())
            self.assertEqual(report["result"], "passed")
            read.assert_called_once_with("target", report)
            seed.assert_called_once_with(release, report, machine)

    def test_guest_imports_under_isolated_python_with_only_declared_files(self):
        with tempfile.TemporaryDirectory() as temp:
            media = Path(temp)
            for source in contract.SOURCES:
                shutil.copyfile(Path(__file__).with_name(source), media / source)
            env = {key: value for key, value in os.environ.items() if not key.startswith("PYTHON")}
            help_result = subprocess.run([sys.executable, "-IB", media / contract.SOURCES[0], "--help"],
                                         cwd=media, env=env, capture_output=True, timeout=15)
            self.assertEqual(help_result.returncode, 0, help_result.stderr.decode(errors="replace"))

    def test_pair_guest_imports_from_the_exact_media_file_set(self):
        with tempfile.TemporaryDirectory() as temp:
            media = Path(temp)
            for source in owner.SOURCES:
                shutil.copyfile(Path(__file__).with_name(source), media / source)
            result = subprocess.run([sys.executable, "-IB", media / "installer_multinode_vm_guest.py", "--help"],
                                    cwd=media, capture_output=True, timeout=15)
            self.assertEqual(result.returncode, 0, result.stderr.decode(errors="replace"))

    def test_seed_reads_distribution_before_later_release_members(self):
        with tempfile.TemporaryDirectory() as temp:
            media = Path(temp)
            entry = media / "goldenhoop-install.sh"
            release = media / "release.tar.gz"
            pack = media / "goldenhoop-deps-ubuntu-24.04-amd64-k3s-0.1.0-alpha.2.tar.gz"
            entry.write_bytes(b"fixture entry")
            pack.write_bytes(b"fixture pack")
            revision = "a" * 40
            receipt = json.dumps({"source_commit": revision}).encode()
            for records, reason in (
                ([(guest.DISTRIBUTION, receipt)], None),
                ([(guest.DISTRIBUTION, receipt), (guest.DISTRIBUTION, receipt)], "invalid distribution receipt"),
                ([], "missing distribution receipt"),
                ([(guest.DISTRIBUTION, b'{"source_commit":"' + b"b" * 40 + b'"}')], "wrong source"),
            ):
                with self.subTest(reason=reason):
                    with tarfile.open(release, "w:gz") as archive:
                        # The producer writes the receipt before the much larger program packages.
                        for name, data in [*records, ("goldenhoop-agent-linux-amd64.tar.gz", b"program" * 32768)]:
                            member = tarfile.TarInfo(name)
                            member.size = len(data)
                            archive.addfile(member, io.BytesIO(data))
                    identity = {"source_commit": revision, "fixture_id": "d" * 32, "dependency_name": pack.name,
                                "entry_sha256": hashlib.sha256(entry.read_bytes()).hexdigest(),
                                "dependency_sha256": hashlib.sha256(pack.read_bytes()).hexdigest(),
                                "release_sha256": hashlib.sha256(release.read_bytes()).hexdigest()}
                    (media / "inputs.json").write_text(json.dumps(identity), encoding="utf-8")
                    with patch.object(guest, "MEDIA", media), patch.object(guest, "offline_host", return_value=guest.GATEWAY), \
                         patch.object(guest, "output", return_value=guest.NODES["target"][0]):
                        if reason:
                            with self.assertRaisesRegex(AssertionError, reason):
                                guest.read_inputs("target", {})
                        else:
                            result = {}
                            self.assertEqual(guest.read_inputs("target", result), (pack, release))
                            self.assertEqual(result["source_commit"], revision)
                            self.assertTrue(result["cold_and_offline"])

    @unittest.skipUnless(sys.platform == "linux" and all(shutil.which(x) for x in (
        "cloud-localds", "genisoimage", "ssh-keygen", "qemu-img", "bsdtar",
    )) and Path("/usr/share/OVMF/OVMF_VARS_4M.fd").is_file(), "requires Linux VM media tools")
    def test_real_seed_media_separates_hosts_and_the_private_network(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            image = root / "base.qcow2"
            owner.cmd("qemu-img", "create", "-q", "-f", "qcow2", image, "1G")
            args = SimpleNamespace(image=image, entry=root / "entry", release=root / "release",
                                   dependencies=root / "pack", dependency_name="fixed-pack.tar.gz")
            for field in (args.entry, args.release, args.dependencies):
                field.write_bytes(b"media tool preflight only")
            identity = {"fixture_id": uuid4().hex}
            iso = owner.payload(args, root, identity)
            controller = root / "controller"
            pub = owner.key(controller)
            fingerprints = set()
            for role, (node, ip, mac) in owner.NODES.items():
                fixture = owner.Guest(role, root, args, identity, "qcow2", iso, controller, pub)
                def from_seed(name):
                    return owner.cmd("bsdtar", "-xOf", fixture.root / "seed.iso", name, capture_output=True).stdout
                config = json.loads(from_seed("network-config"))
                nic, = config["ethernets"].values()
                self.assertEqual(nic["addresses"], [ip + "/24"])
                self.assertEqual(nic["match"], {"macaddress": mac})
                self.assertEqual(nic["routes"], [{"to": "default", "via": owner.GATEWAY}])
                self.assertFalse(nic["dhcp4"])
                meta = from_seed("meta-data").decode()
                self.assertIn(f"instance-id: gh-multinode-{identity['fixture_id']}-{role}", meta)
                self.assertIn(f"local-hostname: {node}", meta)
                cloud = json.loads(from_seed("user-data").decode().split("\n", 1)[1])
                self.assertEqual(cloud["users"][0]["ssh_authorized_keys"], [pub])
                self.assertFalse(cloud["ssh_pwauth"])
                fingerprints.add(cloud["ssh_keys"]["ed25519_public"])
                self.assertIn(owner.TAP[role], fixture.qemu[fixture.qemu.index("-netdev") + 1])
                self.assertIn("-enable-kvm", fixture.qemu)
                self.assertIsNone(fixture.proc)
            self.assertEqual(len(fingerprints), 2)

    def test_receipts_reject_the_same_guest_fabricated_from_two_attempts(self):
        uid = lambda: str(uuid4())
        identity = {"fixture_id": uuid4().hex, "source_commit": "a" * 40, "run_id": "42", "run_attempt": 2}
        cluster, target, peer, pod = uid(), uid(), uid(), uid()
        join_request = uuid4().hex
        marker = {"container_id": "containerd://peer", "marker_sha256": "c" * 64, "restart_count": 0}
        nodes = {role: {"name": spec[0], "address": spec[1], "node_uid": node_uid}
                 for (role, spec), node_uid in zip(owner.NODES.items(), (target, peer))}
        base = {**identity, "result": "passed"}
        offline = {**base, "cold_and_offline": True, "private_gateway": owner.GATEWAY}
        rows = {
            "seed": {**offline, "role": "target", "stage": "seed_ready", "cluster_uid": cluster,
                     "seed_installation": uid(), "join_request": join_request},
            "join": {**offline, "role": "peer", "stage": "agent_started"},
            "contract": {**base, "stage": "complete", "scope": "guest", "fixture_teardown": "awaiting_owner_receipt",
                         "cluster_uid": cluster, "nodes": nodes, "peer_before": marker, "peer_after": marker,
                         "agent_join": {"request": join_request, "node_uid": peer, "token_id": "abc123", "token_revoked": True,
                                        "restart": {"before_pid": 12, "after_pid": 34}},
                         "agent_maintenance": {"node_uid": peer, "pdb_refused": True,
                                               "original_pod_uid": uid(), "namespace_uid": uid(),
                                               "eviction_after_pdb_change": True, "scheduling_resumed": True},
                         "trial_retired": {"removed_uids": dict(workload=uid(), storage=uid(), runtime=uid())},
                         "wrong_target": {"node": nodes["peer"]["name"], "reason": "not-the-local-node",
                                          "before_confirmation": True, "installation_surface_unchanged": True},
                         "workload": {"workload": "passed", "cleanup": "complete", "cri_states": ["absent"],
                                      "pod_uid": pod, "installation": uid(), "placement": {
                                          "node_uid": target, "pod_uid": pod, "cri_runtime": contract.RUNSC,
                                          "cri_state": contract.READY}}},
        }
        def verify():
            owner.verify_receipts(identity, {stage: json.dumps(row).encode() for stage, row in rows.items()})
        verify()
        rows["join"]["run_attempt"] = 1
        with self.assertRaisesRegex(AssertionError, "wrong input or run identity"):
            verify()

    def test_two_ready_nodes_must_have_distinct_machine_identity(self):
        nodes = []
        expected = {"cluster_uid": str(uuid4())}
        for i, role in enumerate(("target", "peer"), 1):
            uid = str(uuid4())
            expected[role] = {"name": role, "uid": uid}
            nodes.append({"metadata": {"name": role, "uid": uid, "labels": {
                contract.HOSTNAME: role, "kubernetes.io/os": "linux", "kubernetes.io/arch": "amd64",
            }}, "status": {"addresses": [{"type": "InternalIP", "address": f"192.168.60.{i}"}],
                           "conditions": [{"type": "Ready", "status": "True"}],
                           "nodeInfo": {"machineID": str(i) * 32, "kubeletVersion": "test"}}})
        with patch.object(contract, "namespace_uid", return_value=expected["cluster_uid"]), \
             patch.object(contract, "kube_json", return_value={"items": nodes}):
            self.assertEqual(contract.topology(expected, "1" * 32)["peer"]["node_uid"], expected["peer"]["uid"])
            with self.assertRaisesRegex(AssertionError, "prepared target"):
                contract.topology(expected, "2" * 32)
            nodes[1]["status"]["nodeInfo"]["machineID"] = "1" * 32
            with self.assertRaises(AssertionError):
                contract.topology(expected, "1" * 32)

    def test_wrong_node_is_not_a_generic_failure_or_an_approved_install(self):
        refusal = contract.NODE_REFUSAL.encode()
        route = [3, 3, "/fixture/kubeconfig", "default", "peer", "runsc-ready", contract.NODE_SOCKET,
                 1, "local-path", "gh-wrong", 1, 0]
        base = {"namespaces": [("peer", str(uuid4()))]}
        for reason, status, stderr, existing, pod_count in (
            (None, 1, refusal, base, 0),
            ("machine identity", 1, b"missing kubeconfig", base, 0),
            ("machine identity", 0, refusal, base, 0),
            ("reached installation approval", 1, refusal + "确认执行以上计划".encode(), base, 0),
            ("changed the installation surface", 1, refusal, {"namespaces": []}, 0),
            ("admitted a sandbox", 1, refusal, base, 1),
        ):
            with self.subTest(reason=reason, status=status), \
                 patch.object(contract, "install_keys", side_effect=lambda keys: [9, 1, *keys]), \
                 patch.object(contract, "installation_surface", side_effect=[base, existing]), \
                 patch.object(contract, "run", return_value=subprocess.CompletedProcess([], status, b"", stderr)) as launch, \
                 patch.object(contract, "local_cri", return_value={"items": [None] * pod_count}):
                if reason:
                    with self.assertRaisesRegex(AssertionError, reason):
                        contract.assert_wrong_node_refused(Path("/fixture"), route, "gh-wrong")
                else:
                    self.assertTrue(contract.assert_wrong_node_refused(
                        Path("/fixture"), route, "gh-wrong")["before_confirmation"])
                    self.assertIn("--menu-v4", launch.call_args.args)
                    self.assertEqual(launch.call_args.kwargs["data"].decode().splitlines(), ["9", "1", *map(str, route)])

    def test_native_placement_uses_the_running_pod_not_a_stale_cri_record(self):
        uid, native = str(uuid4()), "a" * 64
        target = {"name": "target", "node_uid": str(uuid4()), "hostname": "target-label"}
        installed = {"node": "target", "runtime_class": "selected"}
        pod = {"spec": {"nodeName": "target"}, "metadata": {"uid": uid}}
        runtime = {"handler": "runsc-loopback", "metadata": {"uid": str(uuid4())},
                   "scheduling": {"nodeSelector": {contract.HOSTNAME: "target-label"}}}
        status = {"id": native, "metadata": {"uid": uid, "namespace": "gh-target"}, "state": contract.READY}
        active = {"items": [status]}
        detail = {"status": status, "info": {"runtimeType": contract.RUNSC}}
        other = deepcopy(pod)
        other["spec"]["nodeName"] = "peer"
        peer_class = {**runtime, "scheduling": {"nodeSelector": {contract.HOSTNAME: "peer"}}}
        stale = {"items": [{**status, "metadata": {"uid": str(uuid4())}}]}
        not_ready = {"items": [{**status, "state": "SANDBOX_NOTREADY"}]}
        for reason, candidate, selected, listing, inspection in (
            (None, pod, runtime, active, detail),
            ("off the target", other, runtime, active, detail),
            ("RuntimeClass does not select", pod, peer_class, active, detail),
            ("exactly one record", pod, runtime, stale, detail),
            ("", pod, runtime, not_ready, detail),
            ("a different runtime", pod, runtime, active, {**detail, "info": {"runtimeType": "io.containerd.runc.v2"}}),
        ):
            with self.subTest(reason=reason), patch.object(contract, "kube_json", return_value=selected), \
                 patch.object(contract, "local_cri", side_effect=[listing, inspection]):
                if reason is not None:
                    with self.assertRaisesRegex(AssertionError, reason):
                        contract.placement(target, "gh-target", installed, candidate)
                else:
                    self.assertEqual(contract.placement(target, "gh-target", installed, candidate)["pod_uid"], uid)

    def test_peer_pod_replacement_cannot_pass_with_the_same_marker(self):
        nonce = "9" * 32
        expected = {"name": "peer", "namespace": "owned-peer", "namespace_uid": str(uuid4()), "pod": "witness",
                    "pod_uid": str(uuid4()), "marker_sha256": hashlib.sha256(nonce.encode()).hexdigest()}
        pod = {"metadata": {"uid": expected["pod_uid"]}, "spec": {"nodeName": "peer"},
               "status": {"phase": "Running", "containerStatuses": [{
                   "name": "probe", "ready": True, "state": {"running": {}},
                   "containerID": "containerd://test", "restartCount": 0,
               }]}}
        with patch.object(contract, "namespace_uid", return_value=expected["namespace_uid"]), \
             patch.object(contract, "kube_json", return_value=pod), patch.object(contract, "k", return_value=nonce) as command:
            self.assertEqual(contract.peer_witness(expected)["container_id"], "containerd://test")
            pod["metadata"]["uid"] = str(uuid4())
            with self.assertRaisesRegex(AssertionError, "Pod was replaced"):
                contract.peer_witness(expected)
            self.assertEqual(command.call_count, 1)

    def test_retirement_sends_uid_preconditions_only_after_all_ownership_checks(self):
        ns, owner = "gh-multinode-0123456789ab-target", "0123456789abcdef"
        cluster, workload, storage, runtime, install = (str(uuid4()) for _ in range(5))
        prefix = "goldenhoop-" + owner
        report = {"installation": install, "namespace_uid": workload, "placement": {"runtime_class_uid": runtime}}
        installed = {"mode": "existing", "installation_id": install, "namespace_uid": workload,
                     "service": prefix + "-service.service", "runtime_class": prefix}
        with tempfile.TemporaryDirectory() as temp:
            state = Path(temp)
            (state / "owner.json").write_text(json.dumps({"owner": owner, "identity": {
                "identity": {"cluster_uid": cluster}, "namespace": ns, "mode": "existing",
            }}), encoding="utf-8")
            for uid, accept in ((str(uuid4()), False), (runtime, True)):
                objects = [{"metadata": {"uid": item, "annotations": {contract.OWNER: owner}}}
                           for item in (workload, storage, uid)]
                with patch.object(contract, "namespace_uid", return_value=cluster), \
                     patch.object(contract, "selected_state", return_value=(state, installed)), \
                     patch.object(contract, "kube_json", side_effect=objects), \
                     patch.object(contract, "Path", return_value=SimpleNamespace(is_file=lambda: True)), \
                     patch.object(contract, "run") as run, \
                     patch.object(contract, "output", return_value="inactive"), \
                     patch.object(contract, "k", return_value=""):
                    if not accept:
                        with self.assertRaisesRegex(AssertionError, "resource UID changed"):
                            contract.retire_trial(cluster, ns, report)
                        run.assert_not_called()
                        continue
                    proof = contract.retire_trial(cluster, ns, report)
                    self.assertEqual(proof["removed_uids"], {ns: workload, ns + "-data": storage, prefix: runtime})
                    deletes = run.call_args_list[5:]
                    self.assertEqual([c.args[-3].rsplit("/", 1)[-1] for c in deletes], [ns, ns + "-data", prefix])
                    self.assertEqual([json.loads(c.kwargs["data"])["preconditions"]["uid"] for c in deletes],
                                     [workload, storage, runtime])


if __name__ == "__main__":
    unittest.main()
