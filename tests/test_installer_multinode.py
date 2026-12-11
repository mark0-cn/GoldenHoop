"""Replay decisions at the installer, Kubernetes and CRI observation boundaries."""

from copy import deepcopy
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
from uuid import uuid4

import installer_multinode_contract as contract


class MultiNodeChecks(unittest.TestCase):
    def test_guest_imports_under_isolated_python_with_only_declared_files(self):
        with tempfile.TemporaryDirectory() as temp:
            media = Path(temp)
            for source in contract.SOURCES:
                shutil.copyfile(Path(__file__).with_name(source), media / source)
            env = {key: value for key, value in os.environ.items() if not key.startswith("PYTHON")}
            help_result = subprocess.run([sys.executable, "-IB", media / contract.SOURCES[0], "--help"],
                                         cwd=media, env=env, capture_output=True, timeout=15)
            self.assertEqual(help_result.returncode, 0, help_result.stderr.decode(errors="replace"))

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
        route = [6, 2, "/fixture/kubeconfig", "default", "peer", "runsc-ready", contract.NODE_SOCKET,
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
                 patch.object(contract, "installation_surface", side_effect=[base, existing]), \
                 patch.object(contract, "run", return_value=subprocess.CompletedProcess([], status, b"", stderr)) as launch, \
                 patch.object(contract, "local_cri", return_value={"items": [None] * pod_count}):
                if reason:
                    with self.assertRaisesRegex(AssertionError, reason):
                        contract.assert_wrong_node_refused(Path("/fixture"), route, "gh-wrong")
                else:
                    self.assertTrue(contract.assert_wrong_node_refused(
                        Path("/fixture"), route, "gh-wrong")["before_confirmation"])
                    self.assertEqual(launch.call_args.kwargs["data"].decode().splitlines(), list(map(str, route)))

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
