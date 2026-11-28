"""Actual native closed-ID receipts; no Python capture/recovery implementation."""
import copy
import json
from pathlib import Path
import signal
import uuid


def exercise(handle, initial, cfg, manager, call, rpc, record, read_counter, counter, execution, report):
    root = Path(cfg['data_root'])/'rootfs'
    owner = initial['owner']
    before = read_counter(counter)
    captures = [str(uuid.uuid4()), str(uuid.uuid4())]
    observations = []
    for capture, operation in zip(captures, ['rootfs_collect', 'rootfs_reconcile']):
        absent = call(dict(operation='rootfs_inspect', handle=handle, capture=capture), expect=False)
        assert absent['code'] == 'not_found', absent
        assert not (root/f'refusal-{capture}.json').exists()
        closed = call(dict(operation=operation, handle=handle, capture=capture))
        assert closed['phase'] == 'refused' and closed['capture_outcome'] == 'not_started'
        assert closed['objects_absent'] and closed['source_released'] and not closed['source_resumed']
        assert closed['reserved_bytes'] == 0 and closed['producer_settled']
        assert closed['manifest'] is None and closed['reference'] is None
        receipt = json.loads((root/f'refusal-{capture}.json').read_bytes())
        assert receipt == closed['refusal']
        source = receipt['source']
        assert source == dict(installation=owner['installation_id'], sandbox=owner['sandbox_id'],
                              source_generation=owner['generation'], capture=capture,
                              request_sha256=owner['request_sha256'])
        for suffix in ['json', 'lock', 'disk']:
            assert not (root/f'capture-{capture}.{suffix}').exists()
        assert not (root/f'admission-{capture}.json').exists()
        assert call(dict(operation='rootfs_capture', handle=handle, capture=capture)) == closed
        assert call(dict(operation='rootfs_reconcile', handle=handle, capture=capture)) == closed
        assert not record(handle['sandbox_id']).get('rootfs_hold')
        foreign = copy.deepcopy(handle)
        foreign['backend_ref'] = foreign['backend_ref'].rsplit(':', 1)[0]+':'+str(uuid.uuid4())
        refused = call(dict(operation='rootfs_reconcile', handle=foreign, capture=capture), expect=False)
        # Native opaque-handle mismatch is conservatively mapped to uncertainty.
        # It grants no authority; verify the original receipt remains unchanged.
        assert refused['code'] in ['conflict', 'not_found', 'invalid_state', 'backend_unavailable'], refused
        assert json.loads((root/f'refusal-{capture}.json').read_bytes()) == receipt
        observations.append(dict(capture=capture, status=closed, receipt=receipt, foreign_refused=refused))
    report['cases'].append('actual_unused_native_rootfs_capture_ids_close_source_bound_without_reservation_and_refuse_reallocation_or_foreign_generation')
    death = manager.hard_kill()
    assert death['actual_process_absent'] and death['exit_status'] == -signal.SIGKILL
    manager.start()
    current = record(handle['sandbox_id'])
    assert current['owner'] == owner and current['supervisor'] == initial['supervisor']
    assert current['process'] == initial['process'] and current['phase'] == 'running'
    assert not current.get('rootfs_hold')
    for observed in observations:
        capture = observed['capture']
        assert call(dict(operation='rootfs_inspect', handle=handle, capture=capture)) == observed['status']
        assert call(dict(operation='rootfs_capture', handle=handle, capture=capture)) == observed['status']
        assert call(dict(operation='rootfs_collect', handle=handle, capture=capture)) == observed['status']
        assert not any((root/f'capture-{capture}.{suffix}').exists() for suffix in ['json', 'lock', 'disk'])
    later = read_counter(counter)
    assert later > before
    assert rpc(handle, dict(method='inspect', id=execution), 'execution')['state'] == 'running'
    report['observations']['rootfs_unused_native'] = dict(result='passed', source_before=initial,
        source_after=current, closed=observations, actual_manager_death=death,
        counter_before=before, counter_after=later, original_source_continues=True,
        all_closed_ids_remain_unallocated=True)
    report['cases'].append('SIGKILL_manager_preserves_unused_native_rootfs_closures_and_original_live_source_without_allocating_or_freezing_again')
