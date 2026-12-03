"""Exercise accounting and the offline agent task without starting a benchmark installation."""

import base64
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
