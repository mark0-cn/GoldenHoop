"""Emit numeric timings only after the associated real acceptance receipt passes."""

import hashlib
import json
import math
import os
from pathlib import Path
import re


FIELDS = {
    "helm": {"rollback_ms", "election_ms", "failover_ms", "route_recovery_ms",
             "interrupted_command_ms", "workload_cleanup_ms"},
    "multinode": {"peer_join_ms", "peer_restart_ms", "maintenance_ms", "target_create_ms",
                  "target_reinstall_ms", "target_command_ms", "target_cleanup_ms", "peer_retire_ms"},
    "desktop": {"first_frame_ms", "input_to_update_ms", "input_to_guest_ms", "window_ms",
                "received_bytes", "sent_bytes"},
}


def checked_samples(case, samples):
    """Reject unchecked guest values, extra fields and identifiers before publishing."""
    expected = 3 if case == "desktop" else 1
    if len(samples) != expected:
        raise ValueError("incomplete performance measurement")
    output = []
    for index, row in enumerate(samples, 1):
        fields = FIELDS[case]
        if case == "desktop" and index < 3:
            fields = fields | {"hibernate_ms", "resume_ms"}
        if set(row) != fields or not all(type(x) in (int, float) and math.isfinite(x) and x > 0
                                         for x in row.values()):
            raise ValueError("invalid performance measurement")
        item = dict(row)
        if case == "desktop":
            if row["window_ms"] < row["first_frame_ms"] + row["input_to_update_ms"] - .01:
                raise ValueError("overlapping browser observation intervals")
            item["generation"] = index
            for direction in ("received", "sent"):
                size = row[direction + "_bytes"]
                if type(size) is not int:
                    raise ValueError("non-integral WebSocket byte counter")
                item[direction + "_bytes_per_second"] = round(size * 1000 / row["window_ms"], 3)
        elif case == "helm" and (row["election_ms"] > row["failover_ms"]
                                  or row["route_recovery_ms"] > row["interrupted_command_ms"]):
            raise ValueError("inconsistent failover timing")
        output.append(item)
    return output


def publish(case, samples, receipt):
    path = os.environ.get("GH_ACCEPTANCE_METRICS")
    if not path:
        return
    raw = receipt.read_bytes()
    proof = json.loads(raw)
    commit = os.environ["GITHUB_SHA"]
    run = os.environ["GITHUB_RUN_ID"]
    attempt = int(os.environ["GITHUB_RUN_ATTEMPT"])
    if not (re.fullmatch("[0-9a-f]{40}", commit) and run.isdigit() and attempt > 0
            and proof["source_commit"] == commit and proof["result"] == "passed"):
        raise ValueError("wrong acceptance source or failed measurement")
    if case != "desktop" and (str(proof["run_id"]) != run or proof["run_attempt"] != attempt):
        raise ValueError("performance measurement belongs to a different attempt")
    if case == "desktop":
        public = proof["public"]
        collected = (proof["image"]["owner"] == f"{run}-{attempt}"
                     and proof["cleanup"] == public["cleanup"] == "complete"
                     and public["result"] == "passed"
                     and public["observations"]["desktop"]["completed_kvm_cycles"] == 2)
    elif case == "helm":
        helm = proof["helm"]
        collected = (helm["cleanup"] == "complete" and helm["namespace_removed"]
                     and helm["primary_changed"] and helm["original_pod_preserved"]
                     and helm["atomic_rollback"] and helm["node_route_recovered"])
    elif case == "multinode":
        collected = (proof["stage"] == "complete" and proof["scratch_absent"]
                     and proof["network_resources_absent"] and proof["runner_network_restored"]
                     and proof["agent_retirement"]["node_absent"] and proof["agent_retirement"]["agent_stopped"]
                     and set(proof["guests"]) == {"peer", "target"}
                     and all(g["reaped"] and g["clean_poweroff"] for g in proof["guests"].values()))
    else:
        raise ValueError("unknown measurement")
    if not collected:
        raise ValueError("unconfirmed acceptance cleanup")
    result = dict(schema_version=1, case=case, source_commit=commit, run_id=run, run_attempt=attempt,
                  acceptance_sha256=hashlib.sha256(raw).hexdigest(), cleanup="complete",
                  samples=checked_samples(case, samples))
    output = Path(path)
    with output.open("x", encoding="utf-8") as target:
        json.dump(result, target, allow_nan=False, indent=2, sort_keys=True)
        target.write("\n")
    output.chmod(0o644)
