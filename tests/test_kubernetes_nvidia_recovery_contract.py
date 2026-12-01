import copy
import signal
import subprocess
import sys
import unittest
from uuid import UUID, uuid4

from kubernetes_nvidia_recovery_contract import GPU, POOL_SELECTOR, OwnedWorker, shortage_receipt


def waiting():
    sandbox, installation, class_uid, uid, pod_uid = [str(uuid4()) for _ in range(5)]
    name = "ghp-" + UUID(sandbox).hex
    image = "example.invalid/nvidia-agent@sha256:" + "a" * 64
    scope = {"namespace": "gpu-test", "installationId": installation, "image": image,
             "runtimeClass": "runsc-gpu", "runtimeClassUid": class_uid}
    allocation = {
        "metadata": {"name": name, "namespace": scope["namespace"], "uid": uid},
        "spec": {"installationId": installation, "sandboxId": sandbox, "generation": 1, "isolation": "gvisor",
                 "gpuCount": 1, "image": image, "runtimeClass": scope["runtimeClass"], "runtimeClassUid": class_uid},
    }
    pod = {
        "metadata": {"name": name, "namespace": scope["namespace"], "uid": pod_uid, "ownerReferences": [{
            "apiVersion": "goldenhoop.io/v1alpha1", "kind": "PodAllocation", "name": name, "uid": uid, "controller": True,
        }]},
        "spec": {"runtimeClassName": scope["runtimeClass"], "nodeSelector": {POOL_SELECTOR: "true"}, "containers": [
            {"name": "workload", "image": image, "resources": {"requests": {GPU: "1"}, "limits": {GPU: "1"}}},
        ]},
        "status": {"phase": "Pending", "conditions": [
            {"type": "PodScheduled", "status": "False", "reason": "Unschedulable",
             "message": "0/1 nodes are available: 1 Insufficient nvidia.com/gpu."},
        ]},
    }
    return allocation, pod, sandbox, scope


class NvidiaRecoveryEvidence(unittest.TestCase):
    def test_only_original_unscheduled_gpu_pod_is_shortage_evidence(self):
        allocation, pod, sandbox, scope = waiting()
        self.assertEqual(shortage_receipt(allocation, pod, sandbox, scope)["shortage"], GPU)
        cpu = copy.deepcopy(pod)
        cpu["status"]["conditions"][0]["message"] = "0/1 nodes are available: 1 Insufficient cpu."
        self.assertIsNone(shortage_receipt(allocation, cpu, sandbox, scope))
        for field, bad in (("runtimeClassName", "runc"), ("nodeName", "already-scheduled")):
            wrong = copy.deepcopy(pod)
            wrong["spec"][field] = bad
            with self.assertRaises(RuntimeError):
                shortage_receipt(allocation, wrong, sandbox, scope)
        wrong = copy.deepcopy(pod)
        wrong["metadata"]["ownerReferences"][0]["uid"] = str(uuid4())
        with self.assertRaisesRegex(RuntimeError, "different runtime or allocation"):
            shortage_receipt(allocation, wrong, sandbox, scope)

    @unittest.skipUnless(sys.platform == "linux", "requires Linux child signal semantics")
    def test_crash_only_signals_the_known_owned_linux_child(self):
        command = [sys.executable, "-B", "-c", "import time; time.sleep(10)"]
        owned = OwnedWorker.__new__(OwnedWorker)
        untouched = subprocess.Popen(command)
        owned.child = subprocess.Popen(command)
        try:
            with self.assertRaisesRegex(RuntimeError, "still live"):
                owned.start()
            self.assertEqual(owned.stop(crash=True), -signal.SIGKILL)
            self.assertIsNone(untouched.poll())
            with self.assertRaisesRegex(RuntimeError, "already exited"):
                owned.stop(crash=True)
        finally:
            for process in (owned.child, untouched):
                if process.poll() is None:
                    process.kill()
                process.wait(timeout=5)


if __name__ == "__main__":
    unittest.main()
