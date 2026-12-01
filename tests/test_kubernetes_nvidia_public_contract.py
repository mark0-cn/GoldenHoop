import base64
import json
import os
import socket
import sys
import unittest
from unittest.mock import Mock, call
from uuid import uuid4

from kubernetes_nvidia_public_contract import (
    Contract, MARKER, PROFILE, confirm_api_listener, execution_output, verify_binding, verify_cuda,
)


CHALLENGE = "00000000-0000-0000-0000-000000000001"
DEVICE = "00000000-0000-0000-0000-000000000002"
KNOWN_VECTOR = {"protocol": 1, "challenge": CHALLENGE, "devices": [{"id": DEVICE, "result": 1015568748}]}


class NvidiaAcceptanceEvidence(unittest.TestCase):
    def test_compute_requires_exact_result_challenge_and_count(self):
        self.assertEqual(verify_cuda(KNOWN_VECTOR, CHALLENGE, 1), {DEVICE})
        wrong = dict(KNOWN_VECTOR, devices=[{"id": DEVICE, "result": 1015568747}])
        with self.assertRaisesRegex(RuntimeError, "CUDA calculation"):
            verify_cuda(wrong, CHALLENGE, 1)
        with self.assertRaisesRegex(RuntimeError, "bind"):
            verify_cuda(KNOWN_VECTOR, str(uuid4()), 1)
        with self.assertRaisesRegex(RuntimeError, "number"):
            verify_cuda(KNOWN_VECTOR, CHALLENGE, 0)

    def test_execution_requires_contiguous_terminal_frames(self):
        identity = str(uuid4())
        finish = {"id": identity, "state": "succeeded", "exit_code": 0, "cleanup": "complete"}
        encoded = base64.standard_b64encode(json.dumps(KNOWN_VECTOR).encode()).decode("ascii")
        def event(seq, kind, body):
            data = json.dumps({"sequence": seq, "kind": kind, "data": body, "execution_id": identity})
            return f"id: {identity}:{seq}\nevent: execution\ndata: {data}\n\n".encode()
        start = event(1, "started", {})
        stdout = event(2, "stdout", {"encoding": "base64", "data": encoded})
        completed = event(3, "completed", finish)
        self.assertEqual(execution_output(start + stdout + completed, identity), (KNOWN_VECTOR, finish))
        with self.assertRaisesRegex(RuntimeError, "incomplete or unrelated"):
            execution_output(start + completed, identity)
        with self.assertRaisesRegex(RuntimeError, "complete execution stream"):
            execution_output(start + stdout, identity)
        with self.assertRaisesRegex(RuntimeError, "incomplete execution event frame"):
            execution_output(start + stdout + completed[:-1], identity)

    def test_cleanup_cannot_substitute_another_native_workload(self):
        node = "approved-nvidia"
        sandbox, installation = str(uuid4()), str(uuid4())
        original = {
            "sandboxId": sandbox, "gpuCount": 1, "podTermination": None,
            "allocation": {"installationId": installation, "allocationUid": str(uuid4()),
                           "namespaceUid": str(uuid4()), "submissionId": str(uuid4())},
            "native": {"nodeName": node, "podUid": str(uuid4()), "containerId": "1" * 64,
                       "runtimeId": "2" * 64, "certificateSha256": "a" * 64},
        }
        proof = {"podUid": original["native"]["podUid"],
                 "exit": {"nodeName": node, "containerId": "1" * 64, "finishedAt": "2026-12-02T00:00:00Z"}}
        args = {"sandbox": sandbox, "installation": installation, "count": 1, "node": node}
        collected = dict(original, podTermination=proof)
        verify_binding(original, **args)
        verify_binding(collected, original=original, **args)
        with self.assertRaisesRegex(RuntimeError, "replacement"):
            verify_binding(dict(collected, native=dict(original["native"], runtimeId="3" * 64)),
                           original=original, **args)
        with self.assertRaisesRegex(RuntimeError, "original native exit"):
            verify_binding(dict(collected, podTermination=dict(proof, exit=dict(proof["exit"], containerId="9" * 64))),
                           original=original, **args)

    def test_unsupported_profile_stops_before_any_gpu_allocation(self):
        contract = Contract.__new__(Contract)
        contract.installation = str(uuid4())
        contract.api = Mock()
        contract.api.exchange.side_effect = [
            {"installation_id": contract.installation, "worker_ready": True},
            [{"id": PROFILE, "availability": "available", "placement": "kubernetes",
              "isolation": "gvisor", "capabilities": ["commands"]}],
        ]
        contract.processes = Mock()
        contract.checker_json = Mock()
        with self.assertRaisesRegex(RuntimeError, "no verified GPU capability"):
            contract.run()
        contract.checker_json.assert_not_called()
        self.assertEqual(contract.api.exchange.call_args_list,
                         [call("GET", "/healthz"), call("GET", "/v1/profiles")])

    def test_cleanup_discovers_only_owned_records_across_pages(self):
        contract = Contract.__new__(Contract)
        contract.marker = str(uuid4())
        contract.owned, contract.settled = {}, set()
        cursor = str(uuid4())
        own = {"id": str(uuid4()), "profile": PROFILE, "metadata": {MARKER: contract.marker}}
        unrelated = dict(own, id=str(uuid4()), metadata={MARKER: str(uuid4())})
        contract.api = Mock()
        contract.api.exchange.side_effect = [
            {"items": [unrelated], "next_cursor": cursor},
            {"items": [own], "next_cursor": None},
        ]
        contract.discover_owned()
        self.assertEqual(list(contract.owned), [own["id"]])
        self.assertEqual(contract.api.exchange.call_args_list,
                         [call("GET", "/v1/sandboxes?limit=100"),
                          call("GET", f"/v1/sandboxes?limit=100&after={cursor}")])

    @unittest.skipUnless(sys.platform == "linux", "requires Linux procfs")
    def test_listener_belongs_to_the_original_linux_process(self):
        with socket.socket() as server:
            server.bind(("127.0.0.1", 0))
            host, port = server.getsockname()
            with self.assertRaisesRegex(RuntimeError, "does not own"):
                confirm_api_listener(os.getpid(), host, port)
            server.listen()
            confirm_api_listener(os.getpid(), host, port)


if __name__ == "__main__":
    unittest.main()
