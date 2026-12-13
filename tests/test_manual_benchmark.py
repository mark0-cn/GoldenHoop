"""Exercise accounting and the offline agent task without starting a benchmark installation."""

import base64
import hashlib
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Event
from types import SimpleNamespace
import unittest
from unittest.mock import patch
from uuid import uuid4

import manual_benchmark as bench
import performance_matrix as matrix
import acceptance_metrics as hardware
from firecracker_desktop_browser import binary_bytes


class PerformanceMatrixTests(unittest.TestCase):
    def test_firecracker_pool_uses_the_installed_clean_desktop_without_mutating_cold_requests(self):
        client = matrix.Client("http://127.0.0.1:18080", "private")
        cold = dict(profile="local-firecracker", image="sha256:" + "a" * 64, resources=matrix.RESOURCES,
                    ttl_seconds=matrix.TTL_SECONDS, metadata={"purpose": "cold"})
        original = json.loads(json.dumps(cold))
        defaults = {"image": "sha256:" + "b" * 64, "ttl_seconds": 1200}
        pool_id = str(uuid4())
        with (patch.object(client, "get", return_value=defaults) as get,
              patch.object(client, "write", return_value={"id": pool_id}) as write,
              patch.object(client, "wait"), patch.object(client, "sandbox") as sandbox,
              patch.object(matrix, "command")):
            sandbox.return_value.__enter__.return_value = ("/v1/sandboxes/" + str(uuid4()), 5)
            result = matrix.measure_pool(client, cold, 1)
        get.assert_called_once_with("/desktop/defaults.json")
        request = write.call_args_list[0].args[2]
        self.assertEqual(request["min_remaining_seconds"], 600)
        self.assertEqual(request["template"], dict(profile="local-firecracker", **defaults,
                         resources=dict(cpu_millis=1000, memory_bytes=536870912, pids=256),
                         required_capabilities=["commands", "files", "memory_snapshot", "network_isolation"]))
        sandbox.assert_called_once_with(request["template"], pool="/v1/sandbox-pools/" + pool_id)
        self.assertEqual(result["resources"], request["template"]["resources"])
        self.assertEqual(cold, original)
        self.assertFalse(client.pending)
        report = dict(suite="matrix", schema_version=1, conditions={}, result="passed",
                      cleanup="complete", measurements={"pool": result})
        baseline = json.loads(json.dumps(report))
        baseline["measurements"]["pool"]["image_digest"] = "0" * 64
        with self.assertRaisesRegex(RuntimeError, "incompatible standby"):
            matrix.compare(report, baseline)

        with (patch.object(client, "get", side_effect=matrix.UnexpectedResponse("GET", "/desktop/defaults.json", 404)),
              patch.object(client, "write") as write):
            self.assertEqual(matrix.measure_pool(client, cold, 1)["status"], "unmeasured")
            write.assert_not_called()

    def test_desktop_payload_bytes_and_three_generations(self):
        for size in (0, 1, 2, 3, 4096, 65537):
            encoded = base64.b64encode(bytes(size)).decode()
            self.assertEqual(binary_bytes({"response": {"opcode": 2, "payloadData": encoded}}), size)
        self.assertEqual(binary_bytes({"response": {"opcode": 1, "payloadData": "text"}}), 0)
        screen = dict(first_frame_ms=200, input_to_update_ms=100, input_to_guest_ms=160,
                      window_ms=500, sent_bytes=1024, received_bytes=50000)
        cycle = dict(screen, hibernate_ms=1200, resume_ms=1062)
        rows = hardware.checked_samples("desktop", [cycle, cycle, screen])
        self.assertEqual([row["generation"] for row in rows], [1, 2, 3])
        self.assertEqual(rows[0]["received_bytes_per_second"], 100000)
        with self.assertRaises(ValueError):
            hardware.checked_samples("desktop", [cycle, screen])
        with self.assertRaises(ValueError):
            hardware.checked_samples("desktop", [cycle, cycle, dict(screen, ticket="private")])

    def test_failover_metrics_are_bound_to_the_verified_attempt_and_receipt(self):
        values = dict.fromkeys(hardware.FIELDS["helm"], 12.5)
        flags = dict.fromkeys(("namespace_removed", "primary_changed", "original_pod_preserved",
                               "atomic_rollback", "node_route_recovered"), True)
        proof = dict(source_commit="a" * 40, run_id="42", run_attempt=3, result="passed",
                     helm=dict(flags, cleanup="complete"))
        with TemporaryDirectory() as tmp:
            receipt, output = Path(tmp) / "receipt.json", Path(tmp) / "metrics.json"
            receipt.write_text(json.dumps(proof), encoding="utf-8")
            with patch.dict("os.environ", GH_ACCEPTANCE_METRICS=str(output), GITHUB_SHA="a" * 40,
                            GITHUB_RUN_ID="42", GITHUB_RUN_ATTEMPT="3"):
                with self.assertRaises(ValueError):
                    hardware.publish("helm", [dict(values, election_ms=14)], receipt)
                self.assertFalse(output.exists())
                with patch.dict("os.environ", GITHUB_RUN_ATTEMPT="4"), self.assertRaises(ValueError):
                    hardware.publish("helm", [values], receipt)
                hardware.publish("helm", [values], receipt)
            summary = json.loads(output.read_bytes())
            self.assertEqual(summary["acceptance_sha256"], hashlib.sha256(receipt.read_bytes()).hexdigest())
            self.assertEqual(summary["samples"], [values])

    def test_multinode_invalid_measurements_are_rejected(self):
        values = dict.fromkeys(hardware.FIELDS["multinode"], 25)
        self.assertEqual(hardware.checked_samples("multinode", [values]), [values])
        for bad in (None, 0, float("nan"), True, "malformed"):
            with self.assertRaises(ValueError):
                hardware.checked_samples("multinode", [dict(values, peer_join_ms=bad)])

    def test_node_measurements_require_distinct_ready_nodes_and_stable_pods(self):
        import performance_matrix_backends as backends
        nodes = [{"metadata": {"name": name, "uid": str(uuid4())},
                  "status": {"conditions": [{"type": "Ready", "status": "True"}]}}
                 for name in ("left", "right")]
        paths = {"/v1/sandboxes/" + str(uuid4()): 20 + i for i in range(2)}
        pods = [{"metadata": {"uid": str(uuid4())}, "spec": {"nodeName": name}, "status": {"phase": "Running"}}
                for name in ("left", "right")]

        def listing(*items):
            return json.dumps({"items": list(items)}).encode()

        result = {"completed_ms": 8.3, "first_stdout_ms": 6.4}
        with (patch.object(backends, "command", return_value=result),
              patch.object(backends.subprocess, "check_output") as observed):
            observed.side_effect = [listing(*nodes), listing(pods[0]), listing(pods[0])]
            self.assertEqual(backends.placement(None, paths, "test", "work")["status"], "unmeasured")
            observed.side_effect = [listing(*nodes), listing(pods[0]), listing(pods[1]),
                                    listing(pods[0]), listing(pods[1]), listing(*nodes)]
            sample = backends.placement(None, paths, "test", "work")
            self.assertEqual(sample["used_nodes"], 2)
            self.assertEqual(sample["per_node"][1]["ready_ms"]["p99"], 21)
            observed.side_effect = [listing(*nodes), listing(pods[0]), listing(pods[1]), listing(pods[1])]
            with self.assertRaisesRegex(RuntimeError, "pod changed"):
                backends.placement(None, paths, "test", "work")

    def test_small_sample_quantiles_and_matching_baselines(self):
        values = matrix.distribution(range(1, 101))
        self.assertEqual(values, {"p50": 50, "p95": 95, "p99": 99})
        measured = {"status": "measured", "response_ms": values, "qps": 100}
        report = dict(schema_version=1, suite="matrix", result="passed", cleanup="complete",
                      conditions={"concurrency": 4}, measurements={"api": measured, "desktop": matrix.skipped("KVM")})
        baseline = json.loads(json.dumps(report))
        baseline["measurements"]["api"]["qps"] = 80
        self.assertEqual(matrix.compare(report, baseline)["api.qps"], 25)
        for invalid in ({"cleanup": "unconfirmed"}, {"conditions": {"concurrency": 1}}):
            with self.assertRaisesRegex(RuntimeError, "incompatible"):
                matrix.compare(report, {**baseline, **invalid})

    def test_admission_retry_preserves_the_same_key_and_unresolved_failure(self):
        client = matrix.Client("http://127.0.0.1:18080", "private")
        with patch.object(client, "open", side_effect=TimeoutError) as send:
            with self.assertRaises(TimeoutError):
                client.write("POST", "/v1/sandboxes", {}, allocation=True)
        keys = [request.args[-1]["Idempotency-Key"] for request in send.call_args_list]
        self.assertEqual(len(keys), 2)
        self.assertEqual([keys[0]], list(client.pending))
        self.assertEqual(keys[0], keys[1])

    def test_failed_workload_still_collects_the_owned_sandbox(self):
        client = matrix.Client("http://127.0.0.1:18080", "private")
        sid = str(uuid4())
        receipt = dict(operation={"resource_id": sid}, sandbox={"id": sid})
        with (patch.object(client, "write", return_value=receipt),
              patch.object(client, "operation", side_effect=TimeoutError),
              patch.object(client, "collect") as collect):
            with self.assertRaises(TimeoutError):
                with client.sandbox({}):
                    self.fail("no readiness")
        collect.assert_called_once_with("/v1/sandboxes/" + sid)

    def test_new_transfer_does_not_follow_untrusted_origins(self):
        for origin in ("http://example.org", "https://user@host", "https://host/redirect"):
            with self.assertRaises(RuntimeError):
                matrix.Client(origin, "private")


def observation(ordinal, *, ok=True, clean=True, latency=1):
    return dict(ordinal=ordinal, result='passed' if ok else 'failed', cleanup='complete' if clean else 'unknown',
                latency_ms={'verified_agent_ready_ms': latency})


class OfflineProject:
    """Run the guest programs in a temporary project; use the same public file and SSE wire shapes."""

    def __init__(self, root):
        self.root = root
        self.commands = {}
        self.bad_stdout = False

    def request(self, method, route, *, body=None, **kwargs):
        if method == 'PUT':
            (self.root / body['path']).write_bytes(base64.b64decode(body['data_base64'], validate=True))
        elif method == 'GET' and '?path=' in route:
            value = (self.root / route.split('?path=')[1]).read_bytes()
            return dict(data_base64=base64.b64encode(value).decode())
        elif method == 'POST':
            identity = str(uuid4())
            self.commands[identity] = subprocess.run(
                [sys.executable, *body['argv'][1:]], cwd=self.root, capture_output=True, text=True, timeout=5)
            return dict(id=identity)
        else:
            process = self.commands[route.split('/')[-2]]
            raw = 'corrupt' if self.bad_stdout else process.stdout
            value = base64.b64encode(raw.encode()).decode()
            return b'data: ' + json.dumps(dict(kind='stdout', data=dict(data=value))).encode() + b'\n\n'

    def poll(self, path, predicate, message):
        child = self.commands[path.split('/')[-1]]
        result = dict(exit_code=child.returncode, cleanup='complete', state='succeeded', output_truncated=False)
        if child.returncode != 0 or not predicate(result):
            raise AssertionError(message + ': ' + child.stderr)
        return result


class MeasurementTests(unittest.TestCase):
    def test_quick_and_baseline_emit_exact_rounds_and_keep_profiling_separate(self):
        with patch.object(sys, 'path', [str(Path(__file__).resolve().parents[1] / 'scripts'), *sys.path]):
            from benchmark_report import validate_published

        dispatched = []

        def capture(profile, directory, replay, **binding):
            dispatched.append((profile, binding))
            return dict(scenario=profile, status='disabled' if profile == 'off' else 'unavailable')

        def fake_sample(install, ordinal, scenario):
            row = observation(ordinal)
            if scenario == 'agent':
                row['steps'] = [dict(name=name, elapsed_ms=2) for name, *_ in bench.AGENT_TASK]
                row['latency_ms']['session_ms'] = 20
            return row

        real_steady = bench.steady

        def virtual_steady(one, rate, seconds):
            now = [0.0]

            def advance(delay):
                now[0] += delay
                bench.time.sleep(0)  # allow the real executor to run without a wall-clock load window

            return real_steady(one, rate, seconds, clock=lambda: now[0], sleep=advance)

        for mode, profile, size, steady, n_sessions in (
                ('quick', 'off', [1, 2, 4], [60], 10),
                ('baseline', 'burst', [x for x in (1, 2, 4, 8) for _ in range(5)], [300, 600, 1200], 50)):
            with self.subTest(mode=mode), TemporaryDirectory() as tmp:
                args = SimpleNamespace(manual_mode=mode, manual_profile=profile, manual_output=Path(tmp),
                                       owner='42-3', source_commit='a' * 40)
                with patch.dict(bench.os.environ, GITHUB_REF='refs/heads/main', GITHUB_EVENT_NAME='workflow_dispatch',
                                GITHUB_REPOSITORY='mark0-cn/GoldenHoop'):
                    report = bench.new_report(args)
                with (patch.dict(sys.modules, manual_benchmark_profile=SimpleNamespace(capture=capture)),
                      patch.object(bench, 'sample', side_effect=fake_sample), patch.object(bench, 'steady', virtual_steady),
                      patch.object(bench, 'machine_info', return_value={'binary_sha256': 'b' * 64}), patch('builtins.print')):
                    bench.exercise(SimpleNamespace(docker_ids=lambda: []), args, report)
                groups = report['groups']
                self.assertEqual(size, [g['concurrency'] for g in groups if g['scenario'] == 'burst'])
                self.assertTrue(all(g['submitted'] == 40 for g in groups if g['scenario'] == 'burst'))
                self.assertEqual(steady, [g['planned'] for g in groups if g['scenario'] == 'steady'])
                self.assertEqual(n_sessions, groups[-1]['submitted'])
                self.assertEqual('passed', report['measurement_result'])
                self.assertEqual(profile, dispatched[-1][0])
                self.assertEqual({'run_id': 42, 'run_attempt': 3, 'commit': 'a' * 40,
                                  'expected_binary_sha256': 'b' * 64}, dispatched[-1][1])
                self.assertEqual('failed', json.loads((Path(tmp) / 'report.json').read_text())['result'])
                report.update(finished_at=bench.utc_now(), cleanup='complete')
                bench.save(Path(tmp), report)
                doc_input = json.loads((Path(tmp) / 'report.json').read_text())
                if mode == 'baseline':
                    validate_published(doc_input, 42, 3, 'a' * 40)
                else:
                    with self.assertRaises(ValueError):
                        validate_published(doc_input, 42, 3, 'a' * 40)

    def test_failed_or_uncollected_samples_cannot_improve_latency_or_throughput(self):
        rows = [observation(1, ok=False, latency=.1), observation(2, clean=False, latency=.2), observation(3, latency=47)]
        g = bench.group_result('burst', 4, 1, 4, rows, 2)
        self.assertEqual((1, 2, 1, 1, .5), (g['successes'], g['failures'], g['not_submitted'],
                                             g['unconfirmed_collection'], g['throughput_per_second']))
        self.assertEqual(47, g['latency_ms']['verified_agent_ready_ms']['p95'])

    def test_failed_wave_drains_started_clients_but_does_not_start_next_wave(self):
        g = bench.batched(lambda ordinal, scenario: observation(ordinal, ok=ordinal != 2), 'burst', 40, 4)
        self.assertEqual((4, 36, 3, 1), (g['submitted'], g['not_submitted'], g['successes'], g['failures']))

    def test_bounded_arrivals_count_missed_slots_and_late_completion(self):
        now = [0.0]
        started, release = Event(), Event()

        def sleep(delay):
            self.assertTrue(started.wait(3))
            now[0] += delay
            if now[0] >= 4:
                now[0] += .1
                release.set()

        def slow(ordinal, scenario):
            started.set()
            if not release.wait(3):
                raise AssertionError('scheduler did not advance without waiting on the client')
            return observation(ordinal)

        g = bench.steady(slow, 1, 4, cap=1, clock=lambda: now[0], sleep=sleep)
        self.assertEqual((4, 1, 3, 0, 1), (g['planned'], g['submitted'], g['not_submitted'],
                                          g['completed_in_window'], g['successes']))
        self.assertEqual(0, g['throughput_per_second'])
        self.assertEqual(100, g['drain_ms'])

    def test_offline_task_changes_code_runs_regression_and_returns_checked_output(self):
        with TemporaryDirectory() as root:
            fixture = OfflineProject(Path(root))
            row = {'latency_ms': {}}
            bench.agent_task(fixture, '/v1/sandboxes/x', row, bench.time.monotonic_ns())
            self.assertEqual(10, len(row['steps']))
            self.assertEqual(5, len(fixture.commands))
            self.assertEqual(b'42\n', (fixture.root / 'answer.txt').read_bytes())
            self.assertIn('first_command_from_create_ms', row['latency_ms'])
            fixture.bad_stdout = True
            row = {'latency_ms': {}}
            with self.assertRaisesRegex(AssertionError, 'reproduce wrong answer'):
                bench.agent_task(fixture, '/v1/sandboxes/x', row, bench.time.monotonic_ns())
            self.assertEqual(3, len(row['steps']))
            self.assertNotIn('session_ms', row['latency_ms'])

    def test_main_dispatch_and_attempt_pair_required(self):
        env = dict(GITHUB_REF='refs/heads/main', GITHUB_EVENT_NAME='workflow_dispatch', GITHUB_REPOSITORY='owner/repo',
                   GITHUB_RUN_ID='203', GITHUB_RUN_ATTEMPT='2')
        args = SimpleNamespace(owner='203-2')
        with patch.dict(bench.os.environ, env):
            bench.validate_dispatch(args)
            for key, value in (('GITHUB_REF', 'refs/tags/main'), ('GITHUB_EVENT_NAME', 'push'),
                               ('GITHUB_RUN_ATTEMPT', '3')):
                with patch.dict(bench.os.environ, {key: value}), self.assertRaises(ValueError):
                    bench.validate_dispatch(args)


if __name__ == '__main__':
    unittest.main()
