"""Measure the public lifecycle of real sandboxes on the installed host fixture."""

import base64
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import json
import math
import os
from pathlib import Path
import platform
import re
import subprocess
from time import monotonic_ns
from uuid import UUID, uuid4


PROFILE = 'local-gvisor'
RESOURCES = {'cpu_millis': 1000, 'memory_bytes': 268435456, 'pids': 128}
TTL_SECONDS = 300
COMMAND_SECONDS = 12
WARMUPS = 2
PAYLOAD = (
    'from pathlib import Path; import sys; '
    'p=Path("/workspace/benchmark.bin"); '
    'assert p.read_bytes() == bytes.fromhex(sys.argv[1]); '
    'p.write_bytes(b"complete:" + p.read_bytes())'
)
METRICS = (
    'create_ack_ms', 'create_operation_ms', 'verified_agent_ready_ms',
    'command_complete_ms', 'collection_complete_ms',
)


def output(*argv):
    return subprocess.run([str(arg) for arg in argv], capture_output=True, check=True,
                          text=True, encoding='utf-8', timeout=15).stdout.strip()


def process_start(pid):
    try:
        return int(Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19])
    except FileNotFoundError:
        return None


def engine_usage(identity):
    assert re.fullmatch(r'[a-f0-9]{64}', identity)
    value = json.loads(output('docker', 'stats', '--no-stream', '--no-trunc', '--format', '{{json .}}', identity))
    assert value['ID'] == identity
    values = {key: value[key] for key in ('CPUPerc', 'MemUsage', 'MemPerc', 'PIDs', 'BlockIO', 'NetIO')}
    assert all(metric and metric != '--' for metric in values.values()) and int(values['PIDs']) > 0, values
    return values


def measure_one(install, ordinal, *, collect_stats=True, work=None):
    row = dict(ordinal=ordinal, result='failed', cleanup='unknown', phase='create_ack')
    monotonic = row['latency_ms'] = {}
    original = route = sid = None

    def put(mapping, key, start):
        mapping[key] = round((monotonic_ns() - start) / 1_000_000, 3)

    try:
        start = monotonic_ns()
        created = install.request('POST', '/v1/sandboxes', status=202, key=str(uuid4()), body={
            'profile': PROFILE, 'image': install.args.image, 'resources': RESOURCES, 'ttl_seconds': TTL_SECONDS,
        })
        put(monotonic, 'create_ack_ms', start)
        sid = row['sandbox_id'] = str(UUID(created['sandbox']['id']))
        route = '/v1/sandboxes/' + sid
        row['phase'] = 'create_operation'
        install.operation(created['operation'])
        assert install.request('GET', route)['state'] == 'running'
        put(monotonic, 'create_operation_ms', start)
        row['phase'] = 'verified_agent_ready'
        nonce = uuid4().bytes
        files = route + '/files'
        install.request('PUT', files, status=204, body={'path': 'benchmark.bin', 'data_base64': base64.b64encode(nonce).decode()})
        location = files + '?path=benchmark.bin'
        assert base64.b64decode(install.request('GET', location)['data_base64'], validate=True) == nonce
        put(monotonic, 'verified_agent_ready_ms', start)
        if not collect_stats:
            row['_ready_ns'] = monotonic_ns()
        original = row['runtime_identity'] = install.runtime(sid)
        original['start_ticks'] = process_start(original['pid'])
        assert original['start_ticks'] and original['runtime'] == 'runsc'
        assert original['host_limits'] == dict(cpu_nanocpus=RESOURCES['cpu_millis'] * 1_000_000,
                                               memory_bytes=RESOURCES['memory_bytes'], pids=RESOURCES['pids'])
        row['phase'] = 'command_completion'
        command_start = monotonic_ns()
        if work is None:
            execution = install.request('POST', route + '/commands', status=202, key=str(uuid4()), body={
                'argv': ['python3', '-c', PAYLOAD, nonce.hex()], 'timeout_seconds': COMMAND_SECONDS,
            })
            result = install.poll('/v1/executions/' + execution['id'], lambda item: item['state'] == 'succeeded',
                                  'benchmark command did not succeed')
            put(monotonic, 'command_complete_ms', command_start)
            assert result['exit_code'] == 0 and result['cleanup'] == 'complete' and not result['output_truncated']
            assert base64.b64decode(install.request('GET', location)['data_base64'], validate=True) == b'complete:' + nonce
            row['execution_id'] = str(UUID(execution['id']))
        else:
            work(install, route, row, start)
        if collect_stats:
            row['phase'] = 'resource_usage'
            row['engine_stats_after_command'] = engine_usage(original['container_id'])
        row['phase'] = 'collection'
    except Exception as error:
        row['error'] = f'{type(error).__name__}: {error}'.replace(install.token, '[redacted]')[:2000]
    finally:
        if route:
            try:
                collection = monotonic_ns()
                install.operation(install.request('DELETE', route, status=202, key=str(uuid4())))
                assert install.request('GET', route)['cleanup'] == 'complete' and not install.docker_ids(sid)
                if original and original.get('start_ticks') is not None:
                    assert process_start(original['pid']) != original['start_ticks'], 'original process is still present'
                put(monotonic, 'collection_complete_ms', collection)
                row['cleanup'] = 'complete'
            except Exception as error:
                row['cleanup_error'] = f'{type(error).__name__}: {error}'.replace(install.token, '[redacted]')[:2000]
        complete = set(monotonic) == set(METRICS) if work is None else set(METRICS).issubset(monotonic)
        if row['cleanup'] == 'complete' and 'error' not in row and complete:
            row.update(result='passed', phase='complete')
    return row


def summarize(rows):
    successful = [sample for sample in rows if sample['result'] == 'passed']
    metrics = {}
    for name in METRICS:
        values = sorted(sample['latency_ms'][name] for sample in successful)
        if values:
            nearest_rank = lambda percentile: values[math.ceil(len(values) * percentile) - 1]
            metrics[name] = dict(min=values[0], p50=nearest_rank(.50), p95=nearest_rank(.95), max=values[-1])
    return dict(attempts=len(rows), successes=len(successful), failures=len(rows) - len(successful),
                unconfirmed_collection=sum(sample['cleanup'] != 'complete' for sample in rows), latency_ms=metrics)


def exercise(install, args, report):
    assert not install.docker_ids(), 'benchmark requires an empty owned installation'
    uname = platform.uname()
    cpu = re.search(r'^model name\s*:\s*(.*)$', Path('/proc/cpuinfo').read_text(), re.M)
    report.update(
        started_at=datetime.now(timezone.utc).isoformat(),
        installation=install.installation,
        profile=PROFILE,
        agent_image_id=install.image_id,
        candidate_files_sha256=install.report['candidate_files_sha256'],
        machine=dict(system=uname.system, architecture=uname.machine, kernel=uname.release,
                     cpu_model=cpu[1] if cpu else None, available_logical_cpus=len(os.sched_getaffinity(0)),
                     physical_memory_bytes=os.sysconf('SC_PHYS_PAGES') * os.sysconf('SC_PAGE_SIZE'),
                     distribution=platform.freedesktop_os_release().get('PRETTY_NAME'),
                     runner_image=args.runner_image, runner_image_version=args.runner_image_version),
        versions=dict(python=platform.python_version(), systemd=output('systemd', '--version').splitlines()[0],
                      docker=json.loads(output('docker', 'version', '--format', '{{json .Server}}')),
                      gvisor=output(args.runsc_bin, '--version')),
        workload=dict(limits=RESOURCES, ttl_seconds=TTL_SECONDS, command_timeout_seconds=COMMAND_SECONDS,
                      executable='python3', program=PAYLOAD, input_bytes=16, result_bytes=25,
                      cache='preloaded local image; services already exercised; new sandbox per attempt'),
        measurement=dict(clock='client monotonic_ns', operation_poll_interval_ms=120,
                         latency_percentile='nearest-rank over successful attempts only',
                         host_stats='single Docker CLI sample after command and before collection'),
    )
    groups = report['groups'] = []
    for label, count, workers in (('warmup', WARMUPS, 1), ('serial', args.benchmark_samples, 1),
                                  ('concurrent', args.benchmark_samples, args.benchmark_concurrency)):
        group = dict(name=label, concurrency=workers)
        groups.append(group)
        begin = monotonic_ns()
        with ThreadPoolExecutor(max_workers=workers) as executor:
            results = list(executor.map(lambda ordinal: measure_one(install, ordinal), range(1, count + 1)))
        group.update(samples=results, summary=summarize(results), wall_ms=round((monotonic_ns() - begin)/1_000_000, 3))
    remaining = report['remaining_original_engine_ids'] = install.docker_ids()
    assert not remaining, 'benchmark-owned engine resources remain'
    return all(group['summary']['successes'] == len(group['samples']) for group in groups)
