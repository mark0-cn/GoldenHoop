use super::*;
use goldenhoop_protocol::{
    NVIDIA_PROBE_PROTOCOL, NvidiaProbeDevice, nvidia_probe_input, nvidia_probe_result,
};
use serde_json::json;

fn execution() -> Execution {
    let now = Utc::now();
    Execution {
        id: Uuid::new_v4(),
        sandbox_id: Uuid::nil(),
        state: ExecutionState::Succeeded,
        exit_code: Some(0),
        created_at: now,
        started_at: Some(now),
        finished_at: Some(now),
        output_truncated: false,
        cleanup: CleanupState::Complete,
        reason: None,
    }
}

fn cuda(challenge: Uuid, ids: &[Uuid]) -> NvidiaProbeReceipt {
    NvidiaProbeReceipt {
        protocol: NVIDIA_PROBE_PROTOCOL,
        challenge,
        devices: ids
            .iter()
            .enumerate()
            .map(|(ordinal, id)| NvidiaProbeDevice {
                id: *id,
                result: nvidia_probe_result(nvidia_probe_input(challenge, ordinal as u32)),
            })
            .collect(),
    }
}

fn events(record: &Execution, proof: &NvidiaProbeReceipt) -> Vec<ExecutionEvent> {
    let event = |sequence, kind, data| ExecutionEvent {
        execution_id: record.id,
        sequence,
        timestamp: record.finished_at.unwrap(),
        kind,
        data,
    };
    let receipt = serde_json::to_vec(proof).unwrap();
    let (prefix, suffix) = receipt.split_at(17);
    let stdout = |sequence, bytes| {
        event(
            sequence,
            EventKind::Stdout,
            json!({"encoding": "base64", "data": STANDARD.encode(bytes)}),
        )
    };
    vec![
        event(1, EventKind::Started, json!({})),
        stdout(2, prefix),
        stdout(3, suffix),
        event(4, EventKind::Completed, json!(record)),
    ]
}

#[test]
fn binds_complete_chunked_output_to_execution_challenge_and_requested_count() {
    let challenge = Uuid::new_v4();
    let proof = cuda(challenge, &[Uuid::new_v4(), Uuid::new_v4()]);
    let record = execution();
    let captured = events(&record, &proof);
    assert_eq!(verify_events(&record, &captured, challenge, 2), Some(proof));
    assert!(verify_events(&record, &captured, Uuid::new_v4(), 2).is_none());
    assert!(verify_events(&record, &captured, challenge, 0).is_none());
    let zero = cuda(challenge, &[]);
    assert_eq!(
        verify_events(&record, &events(&record, &zero), challenge, 0),
        Some(zero)
    );
}

#[test]
fn refuses_gaps_foreign_events_incomplete_cleanup_and_excess_output() {
    let challenge = Uuid::new_v4();
    let proof = cuda(challenge, &[Uuid::new_v4()]);
    let record = execution();
    let captured = events(&record, &proof);
    for mutated in [
        {
            let mut events = captured.clone();
            events.remove(1);
            events
        },
        {
            let mut events = captured.clone();
            events[2].execution_id = Uuid::new_v4();
            events
        },
        {
            let mut events = captured.clone();
            events[1].kind = EventKind::Stderr;
            events
        },
        {
            let mut events = captured.clone();
            events[1].data["data"] =
                json!(STANDARD.encode(vec![0; NVIDIA_PROBE_OUTPUT_BYTES as usize]));
            events
        },
    ] {
        assert!(verify_events(&record, &mutated, challenge, 1).is_none());
    }
    let mut uncollected = record;
    uncollected.cleanup = CleanupState::Pending;
    assert!(verify_events(&uncollected, &events(&uncollected, &proof), challenge, 1).is_none());
}

#[test]
fn reallocation_requires_fresh_native_identity_and_the_same_devices() {
    let installation_id = Uuid::new_v4();
    let namespace_uid = Uuid::new_v4().to_string();
    let make = |ids: &[Uuid]| {
        let sandbox_id = Uuid::new_v4();
        let native = NativePodBinding {
            pod_uid: Uuid::new_v4().to_string(),
            node_name: "nvidia-1".into(),
            container_id: Uuid::new_v4().to_string(),
            runtime_id: Uuid::new_v4().to_string(),
            certificate_sha256: "test node pin".into(),
        };
        NvidiaTrial {
            sandbox_id,
            allocation: AllocationReceipt {
                allocation: format!("gh-{sandbox_id}"),
                allocation_uid: Uuid::new_v4().to_string(),
                namespace_uid: namespace_uid.clone(),
                installation_id,
                submission_id: Uuid::new_v4(),
            },
            execution: execution(),
            cuda: cuda(Uuid::new_v4(), ids),
            pod_termination: PodTerminationReceipt {
                init_cancelled: None,
                pod_uid: native.pod_uid.clone(),
                exit: None,
            },
            native,
        }
    };
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
    let zero = make(&[]);
    let original = make(&[a, b]);
    let mut fresh = make(&[b, a]);
    assert!(same_pool_reallocation(&zero, &original, &fresh));
    assert!(!same_pool_reallocation(
        &zero,
        &original,
        &make(&[a, Uuid::new_v4()])
    ));
    fresh
        .native
        .runtime_id
        .clone_from(&original.native.runtime_id);
    assert!(!same_pool_reallocation(&zero, &original, &fresh));
}
