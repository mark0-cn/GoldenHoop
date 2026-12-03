"""Manual, installed single-host workloads. Each observation includes verified resource collection."""

import base64
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import json
import math
import os
from pathlib import Path
import platform
import re
from threading import Barrier
import time
from uuid import UUID, uuid4

import single_host_benchmark_contract as lifecycle


def utc_now():
    return datetime.now(timezone.utc).isoformat()


def new_report(args):
    run_id, attempt = map(int, args.owner.split('-'))
    return dict(schema_version=1, workload_version=1, suite='manual_sandbox_benchmark',
                mode=args.manual_mode, result='failed', measurement_result='failed', cleanup='unknown', profile=lifecycle.PROFILE,
                started_at=utc_now(), run_id=run_id, run_attempt=attempt, source_commit=args.source_commit,
                ref=os.environ['GITHUB_REF'], event=os.environ['GITHUB_EVENT_NAME'],
                repository=os.environ['GITHUB_REPOSITORY'], groups=[], warmups=[],
                profiling=dict(scenario=args.manual_profile, status='disabled' if args.manual_profile == 'off'
                               else 'unavailable', reason='measurement has not completed'))


def validate_dispatch(args):
    if (os.environ.get('GITHUB_REF') != 'refs/heads/main' or
            os.environ.get('GITHUB_EVENT_NAME') != 'workflow_dispatch' or
            not os.environ.get('GITHUB_REPOSITORY') or
            args.owner != f"{os.environ.get('GITHUB_RUN_ID')}-{os.environ.get('GITHUB_RUN_ATTEMPT')}"):
        raise ValueError('manual benchmark requires its own main workflow_dispatch run and attempt')


def save(directory, report):
    # Preserve completed rounds if the runner is interrupted later. Only the final report has
    # cleanup="complete"; a partial checkpoint is never a publishable baseline.
    path = directory / 'report.json'
    temporary = directory / 'report.json.tmp'
    try:
        with temporary.open('x', encoding='utf-8') as handle:
            json.dump(report, handle, separators=(',', ':'), allow_nan=False)
            handle.write('\n')
        temporary.chmod(0o644)
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)


def machine_info(install, args):
    cpu = re.search(r'^model name\s*:\s*(.*)$', Path('/proc/cpuinfo').read_text(), re.M)
    return dict(machine=dict(architecture=platform.machine(), kernel=platform.release(),
                             cpu_model=cpu[1] if cpu else 'unknown',
                             available_logical_cpus=len(os.sched_getaffinity(0)),
                             physical_memory_bytes=os.sysconf('SC_PHYS_PAGES') * os.sysconf('SC_PAGE_SIZE'),
                             runner_image=args.runner_image, runner_image_version=args.runner_image_version),
                versions=dict(docker=lifecycle.output('docker', 'version', '--format', '{{.Server.Version}}'),
                              gvisor=lifecycle.output(args.runsc_bin, '--version')),
                installation=install.installation, agent_image_id=install.image_id,
                binary_sha256=install.report['candidate_files_sha256']['bin/goldenhoopd'],
                measurement=dict(profile=lifecycle.PROFILE, store='sqlite', sandbox_limits=lifecycle.RESOURCES,
                                 poll_interval_ms=120, image_cache='preloaded', stats_in_hot_path=False,
                                 latency='nearest rank, verified successful lifecycles only',
                                 steady_max_in_flight=4))


def workload(mode):
    if mode == 'quick':
        return (1, 2, 4), 1, ((1, 60),), 10
    if mode == 'baseline':
        return (1, 2, 4, 8), 5, ((1, 300), (2, 300), (4, 300)), 50
    raise ValueError(mode)


BROKEN = 'def add(a, b):\n    return a - b\n'
FIXED = BROKEN.replace('a - b', 'a + b')
TEST = 'from calc import add\nassert add(3, 2) == 5\nprint("PASS")\n'
AGENT_TASK = (
    ('write source', 'put', 'calc.py', BROKEN),
    ('write test', 'put', 'test_calc.py', TEST),
    ('read source', 'get', 'calc.py', BROKEN),
    ('reproduce wrong answer', 'command', 'from calc import add; print(add(3, 2))', '1\n'),
    ('locate faulty line', 'command',
     'from pathlib import Path; print(next(x.strip() for x in Path("calc.py").read_text().splitlines() if "return" in x))',
     'return a - b\n'),
    ('apply fix', 'command', 'from pathlib import Path; p=Path("calc.py"); '
     's=p.read_bytes(); assert s.count(b"a - b")==1; p.write_bytes(s.replace(b"a - b",b"a + b")); print("patched")', 'patched\n'),
    ('verify fixed source', 'get', 'calc.py', FIXED),
    ('run regression test', 'command', 'import runpy; runpy.run_path("test_calc.py")', 'PASS\n'),
    ('write result', 'command', 'from calc import add; from pathlib import Path; '
     'n=add(10,32); Path("answer.txt").write_bytes(f"{n}\\n".encode()); print(n)', '42\n'),
    ('read result', 'get', 'answer.txt', '42\n'),
)


def command_output(install, route, source):
    # -B suppresses stale same-second .pyc files when the one-character fix preserves source size.
    execution = install.request('POST', route + '/commands', status=202, key=str(uuid4()),
                                body={'argv': ['python3', '-B', '-c', source],
                                      'timeout_seconds': lifecycle.COMMAND_SECONDS})
    path = '/v1/executions/' + str(UUID(execution['id']))
    ended = install.poll(path, lambda value: value['state'] == 'succeeded', 'agent command failed')
    assert ended['exit_code'] == 0 and ended['cleanup'] == 'complete' and not ended['output_truncated']
    events = install.request('GET', path + '/events', raw=True)
    stdout = bytearray()
    for line in events.splitlines():
        if not line.startswith(b'data:'):
            continue
        event = json.loads(line[5:].strip())
        if event['kind'] in ('stdout', 'stderr'):
            chunk = base64.b64decode(event['data']['data'], validate=True)
            if event['kind'] == 'stderr' and chunk:
                raise RuntimeError('unexpected guest stderr')
            stdout.extend(chunk)
    return stdout.decode('utf-8')


def agent_task(install, route, row, create_start_ns):
    steps = row['steps'] = []
    for name, action, arg, expected in AGENT_TASK:
        row['phase'] = name
        start = time.monotonic_ns()
        if action == 'put':
            install.request('PUT', route + '/files', status=204, body={
                'path': arg, 'data_base64': base64.b64encode(expected.encode()).decode()})
        elif action == 'get':
            value = install.request('GET', route + '/files?path=' + arg)
            assert base64.b64decode(value['data_base64'], validate=True) == expected.encode(), name
        else:
            assert command_output(install, route, arg) == expected, name
        end = time.monotonic_ns()
        steps.append(dict(name=name, elapsed_ms=round((end - start) / 1e6, 3)))
        if action == 'command' and 'command_complete_ms' not in row['latency_ms']:
            row['latency_ms']['command_complete_ms'] = steps[-1]['elapsed_ms']
            row['latency_ms']['first_command_from_create_ms'] = round((end - create_start_ns) / 1e6, 3)
    row['latency_ms']['session_ms'] = round((end - create_start_ns) / 1e6, 3)


def sample(install, ordinal, scenario):
    start = time.monotonic_ns()
    row = lifecycle.measure_one(install, ordinal, collect_stats=False, work=agent_task if scenario == 'agent' else None)
    row['latency_ms']['lifecycle_ms'] = round((time.monotonic_ns() - start) / 1e6, 3)
    return row


def distribution(values):
    ordered = sorted(values)
    return dict(min=ordered[0], p50=ordered[math.ceil(len(ordered) * .5) - 1],
                p95=ordered[math.ceil(len(ordered) * .95) - 1], max=ordered[-1])


def group_result(scenario, concurrency, round_number, planned, rows, seconds, **extra):
    good = [row for row in rows if row['result'] == 'passed' and row['cleanup'] == 'complete']
    counts = dict(planned=planned, submitted=len(rows), not_submitted=planned - len(rows), successes=len(good),
                  failures=len(rows) - len(good), unconfirmed_collection=sum(row['cleanup'] != 'complete' for row in rows))
    keys = sorted({key for row in good for key in row['latency_ms']})
    metrics = {k: distribution(row['latency_ms'][k] for row in good if k in row['latency_ms']) for k in keys}
    result = dict(scenario=scenario, concurrency=concurrency, round=round_number, rate_per_second=None,
                  duration_seconds=None, completed_in_window=None, wall_ms=round(seconds * 1000, 3),
                  throughput_per_second=round(len(good) / seconds, 4) if seconds else 0,
                  latency_ms=metrics, samples=rows, **counts)
    result.update(extra)
    if scenario == 'agent':
        step_times = {}
        for row in good:
            for step in row.get('steps', []):
                step_times.setdefault(step['name'], []).append(step['elapsed_ms'])
        result['step_ms'] = {name: distribution(times) for name, times in step_times.items()}
    return result


def batched(run_one, scenario, count, concurrency, round_number=1, *, deadline=math.inf):
    rows, batches = [], []
    begin = time.monotonic()
    with ThreadPoolExecutor(max_workers=concurrency) as pool:
        while len(rows) < count and time.monotonic() < deadline:
            size = min(concurrency, count - len(rows))
            # Release each wave together. Its wall clock starts when its last thread reaches the barrier.
            opened = []
            gate = Barrier(size, action=lambda: opened.append(time.monotonic_ns()), timeout=15)

            def invoke(ordinal):
                gate.wait()
                return run_one(ordinal, scenario)

            futures = [pool.submit(invoke, len(rows) + i + 1) for i in range(size)]
            batch = [f.result() for f in futures]
            stamps = [r.pop('_ready_ns', None) for r in batch]
            batches.append(dict(size=size, last_ready_ms=round((max(stamps) - opened[0]) / 1e6, 3)
                                if all(s is not None for s in stamps) else None))
            rows.extend(batch)
            if any(r['result'] != 'passed' for r in batch):
                break
    return group_result(scenario, concurrency, round_number, count, rows, time.monotonic() - begin, batches=batches)


def steady(run_one, rate, seconds, *, cap=4, deadline=math.inf, clock=time.monotonic, sleep=time.sleep):
    """Closed concurrency cap, open arrivals: a missed tick is never queued or replayed."""
    begin = clock()
    end = min(begin + seconds, deadline)
    planned = max(0, math.ceil((end - begin) * rate - 1e-8))
    pending, rows = set(), []
    in_window = 0

    def invoke(ordinal):
        row = run_one(ordinal, 'steady')
        row.pop('_ready_ns', None)
        return clock(), row

    def collect(futures):
        nonlocal in_window
        for f in futures:
            completed, row = f.result()
            in_window += int(completed <= end and row['result'] == 'passed' and row['cleanup'] == 'complete')
            rows.append(row)

    with ThreadPoolExecutor(max_workers=cap) as pool:
        for tick in range(planned):
            target = begin + tick / rate
            if target > clock():
                sleep(max(0, target - clock()))
            done = {f for f in pending if f.done()}
            pending -= done
            collect(done)
            if done and any(r['result'] != 'passed' for r in rows[-len(done):]):
                break
            now = clock()
            if now >= end or now >= target + 1 / rate or len(pending) >= cap:
                continue
            pending.add(pool.submit(invoke, tick + 1))
        else:
            sleep(max(0, end - clock()))
        collect(pending)
    wall = clock() - begin
    window = end - begin
    return group_result('steady', cap, 1, planned, sorted(rows, key=lambda r: r['ordinal']), wall,
                        rate_per_second=rate, duration_seconds=round(window, 6), completed_in_window=in_window,
                        drain_ms=round(max(0, wall - window) * 1000, 3),
                        throughput_per_second=round(in_window / window, 4) if window > 0 else 0)


def exercise(install, args, report):
    import manual_benchmark_profile as profiler

    assert not install.docker_ids(), 'manual benchmark requires an empty owned installation'
    report.update(machine_info(install, args))
    levels, rounds, windows, sessions = workload(args.manual_mode)

    def run_one(ordinal, scenario):
        return sample(install, ordinal, scenario)

    def record(group, *, warmup=False):
        report['warmups' if warmup else 'groups'].append(group)
        save(args.manual_output, report)
        print(f"{group['scenario']} x{group['concurrency']} round {group['round']}: "
              f"{group['successes']}/{group['planned']} complete", flush=True)
        if group['failures'] or group['unconfirmed_collection'] or not group['successes']:
            raise RuntimeError('benchmark workload failed; inspect the samples in report.json')

    for level in levels:
        record(batched(run_one, 'burst', lifecycle.WARMUPS, level), warmup=True)
        for number in range(1, rounds + 1):
            record(batched(run_one, 'burst', 40, level, number))
    for rate, seconds in windows:
        record(steady(run_one, rate, seconds))
    record(batched(run_one, 'agent', sessions, 1))
    assert not install.docker_ids(), 'formal workload left owned containers behind'
    report['measurement_result'] = report['result'] = 'passed'
    replay_cleanup_unknown = False

    def replay(scenario, deadline):
        nonlocal replay_cleanup_unknown
        while time.monotonic() < deadline:
            if scenario == 'steady':
                rate, seconds = windows[-1]
                diagnostic = steady(run_one, rate, seconds, deadline=deadline)
            else:
                n = 4 if scenario == 'burst' else 1
                diagnostic = batched(run_one, scenario, n, n, deadline=deadline)
            if diagnostic['failures'] or diagnostic['unconfirmed_collection']:
                replay_cleanup_unknown = bool(diagnostic['unconfirmed_collection'])
                return False
        return not install.docker_ids()

    report['profiling'] = profiler.capture(args.manual_profile, args.manual_output, replay,
                                          run_id=report['run_id'], run_attempt=report['run_attempt'],
                                          commit=report['source_commit'], expected_binary_sha256=report['binary_sha256'])
    if replay_cleanup_unknown or install.docker_ids():
        raise RuntimeError('diagnostic workload collection is unconfirmed')
