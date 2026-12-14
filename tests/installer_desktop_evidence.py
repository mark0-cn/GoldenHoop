"""Failure-only evidence from the packaged desktop test. Never export raw logs or DB rows."""
import hashlib
import json
import os
import re
import sqlite3
import subprocess
import sys
from contextlib import closing
from pathlib import Path

UUID = re.compile(r"[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}")
SHA = re.compile(r"[a-f0-9]{64}")
STEPS = ("install", "doctor", "smoke", "clients", "check-disabled-route", "retire")
STATES = set("pending queued starting running succeeded failed cancelled timed_out unknown active inactive "
             "complete not_required terminated stopping paused pausing resuming collected prepared "
             "created preparing launch_intent launching tracked collecting absent new stopped draining drained "
             "retired reserved missing vm_collected".split())
CODES = set("invalid_request unauthorized forbidden not_found conflict invalid_state unsupported_capability "
            "backend_unavailable quota_exceeded deadline_exceeded internal".split())
FIXED_ERRORS = {"native guest command failed", "native guest returned different file content",
                "desktop service stopped before enrollment", "desktop enrollment returned a different sandbox",
                "desktop observe command failed", "public and native collection receipts did not agree"}
STAGES = {"create", "workload", "delete", "collection"}


def uuid(value):
    return isinstance(value, str) and UUID.fullmatch(value)


def compact(data):
    """Only recognized scalar value types; never pass through nested or arbitrary strings."""
    if not isinstance(data, dict):
        return {}
    selected = {}
    for key, value in data.items():
        if key in ("installation_id","sandbox_id","operation_id","execution_id","retired") and uuid(value):
            selected[key] = value
        elif key in ("state","public_state","public_cleanup","native_phase","cleanup","native_cleanup") and isinstance(value,str) and value in STATES:
            selected[key] = value
        elif key == "code" and isinstance(value,str) and value in CODES:
            selected[key] = value
        elif key == "stage" and isinstance(value,str) and value in STAGES:
            selected[key] = value
        elif key == "http_status" and type(value) is int and 100 <= value <= 599:
            selected[key] = value
        elif key in ("python_rust","same_process","observed","command") and type(value) is bool:
            selected[key] = value
        elif key in ("completed_kvm_cycles","browser_generations") and type(value) is int and 0 <= value <= 3:
            selected[key] = value
        elif key in ("mode","profile","files","desktop","result") and isinstance(value,str) and value in {
                "firecracker","commands-only","local-firecracker","verified","enrolled","disabled","passed","failed"}:
            selected[key] = value
    return selected


def read(path, limit=65536):
    try:
        with path.open("rb") as f:
            return f.read(limit)
    except OSError:
        return b""


def decode(raw):
    try:
        if len(raw) > 65536:
            return {}
        value = json.loads(raw)
        return value if isinstance(value,dict) else {}
    except (ValueError, UnicodeError):
        return {}


def browser_diagnostic(stats):
    """Keep fixed categories and bounded counts. Never copy a browser payload or URL."""
    if not isinstance(stats, dict):
        return {}
    result = {}
    for field, choices in (
        ("stage", ("start", "navigate", "rfb_connect", "input", "framebuffer", "expected_disconnect")),
        ("reason", ("unchanged_frame_deadline", "first_frame_deadline", "viewer_left_connected_state",
                    "canvas_capture_timeout", "viewer_closed_during_capture")),
    ):
        if stats.get(field) in choices:
            result[field] = stats[field]
    for field in ("asset_modules", "binary_frames", "ws_closed", "ws_errors", "unchanged_captures"):
        value = stats.get(field)
        if type(value) is int and 0 <= value <= 10_000_000:
            result[field] = value
    for sample in ("last_sample", "display"):
        frame = stats.get(sample)
        if not isinstance(frame, dict):
            continue
        values = {field:frame[field] for field in ("displays","width","height","distinct_sampled_colors","close_code")
                  if type(frame.get(field)) is int and 0 <= frame[field] <= 1_000_000}
        if frame.get("viewer") in ("missing","connected","connecting","disconnected","rejected","unavailable"):
            values["viewer"] = frame["viewer"]
        result[sample] = values
    return result


def transition_diagnostic(value):
    """Keep phase and ledger categories without command text or raw service errors."""
    if not isinstance(value, dict):
        return {}
    out = {}
    for k, allowed in (("target", ("active","hibernated")),
                       ("reason", ("failed","unavailable","deadline")),
                       ("observed", ("active","hibernating","hibernated","resuming","failed","unavailable"))):
        if value.get(k) in allowed:
            out[k] = value[k]
    for k in ("generation","elapsed_ms"):
        if type(value.get(k)) is int and 0 <= value[k] <= 10_000_000:
            out[k] = value[k]
    ledger = value.get("ledger")
    if isinstance(ledger,dict):
        fields = {}
        for k in ("source_state","source_cleanup","capture_state","capture_operation_state","restore_operation_state"):
            if isinstance(ledger.get(k),str) and ledger[k] in STATES | {"ready","creating","restoring"}:
                fields[k] = ledger[k]
        for k in ("capture_error_code","capture_operation_error_code","restore_operation_error_code"):
            if isinstance(ledger.get(k),str) and ledger[k] in CODES:
                fields[k] = ledger[k]
        for k in ("source_collected","source_fenced","dispatched","has_reference","metadata_busy"):
            if type(ledger.get(k)) is bool:
                fields[k] = ledger[k]
        for k in ("capture_operation","restore_operation"):
            if uuid(ledger.get(k)):
                fields[k] = ledger[k]
        out["ledger"] = fields
    return out


def clients_receipt(data):
    proof = compact(data)
    if transition := transition_diagnostic(data.get("transition")):
        proof["transition"] = transition
    if observed := browser_diagnostic(data.get("browser_failure")):
        proof["browser_failure"] = observed
    resident = data.get("resident")
    if isinstance(resident, dict) and all(type(resident.get(k)) is int and resident[k] > 0
                                          for k in ("pid","start_ticks")):
        digest = resident.get("ram_nonce_sha256")
        if isinstance(digest,str) and SHA.fullmatch(digest):
            proof["resident"] = {k:resident[k] for k in ("pid","start_ticks","ram_nonce_sha256")}
    frames = data.get("frames")
    if isinstance(frames,list) and len(frames) <= 3:
        proof["frames"] = [{k:f[k] for k in ("generation","before","after")} for f in frames
                           if isinstance(f,dict) and type(f.get("generation")) is int and 1 <= f["generation"] <= 3
                           and all(isinstance(f.get(k),str) and SHA.fullmatch(f[k]) for k in ("before","after"))]
    snapshots = data.get("snapshot_ids")
    if isinstance(snapshots,list) and len(snapshots) <= 2 and all(uuid(s) for s in snapshots):
        proof["snapshot_ids"] = snapshots
    return proof


def smoke_errors(path):
    rows = []
    for line in read(path).decode("utf-8", "replace").splitlines():
        if line.startswith("goldenhoop-smoke: "):
            try:
                row = compact(json.loads(line.removeprefix("goldenhoop-smoke: ")))
            except ValueError:
                continue
            if row.get("stage") in STAGES:
                rows.append(row)
        elif line.startswith("goldenhoop-desktop: "):
            msg = line.removeprefix("goldenhoop-desktop: ")
            if msg in FIXED_ERRORS or re.fullmatch(r"operation " + UUID.pattern + r" failed \(see service journal\)", msg):
                rows.append({"original_error":msg})
        if len(rows) >= 16:
            break
    return rows


def unit_status(unit):
    allowed = {"ActiveState":{"active","inactive","failed","activating","deactivating","reloading","maintenance"},
               "SubState":{"running","dead","failed","exited","auto-restart","start","stop","stop-sigterm","start-post"},
               "LoadState":{"loaded","not-found","error","masked"}}
    try:
        p = subprocess.run(["systemctl","show",unit,"--property=LoadState,ActiveState,SubState,MainPID,NRestarts"],
                           stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, timeout=3)
        out = {}
        for line in p.stdout.splitlines():
            k, _, v = line.partition("=")
            if k in allowed and v in allowed[k]:
                out[k] = v
            elif k in ("MainPID","NRestarts") and v.isascii() and v.isdigit() and len(v) <= 10:
                out[k] = int(v)
        return out or {"observed":False}
    except (OSError, subprocess.SubprocessError):
        return {"observed":False}


def observe(installation, sandbox, dbpath, native):
    units = {"api":"goldenhoop-desktop-api.service","worker":"goldenhoop-desktop-worker.service",
             "supervisor":f"goldenhoop-firecracker@{installation}.service"}
    out = {"units":{role:unit_status(unit) for role, unit in units.items()}}
    if not uuid(sandbox):
        return out
    # Observe only this sandbox's persisted public and native states, before fixture retirement.
    try:
        with closing(sqlite3.connect(dbpath.as_uri()+"?mode=ro", uri=True, timeout=1)) as db:
            row = db.execute("SELECT state,cleanup FROM sandboxes WHERE id=?", (sandbox,)).fetchone()
            out["sandbox"] = compact(dict(zip(("state","cleanup"), row))) if row else {"observed":False}
            out["operations"] = [compact(dict(zip(("operation_id","state","code"), r))) for r in db.execute(
                "SELECT id,state,json_extract(payload,'$.error.code') FROM operations WHERE resource_id=? ORDER BY id LIMIT 8", (sandbox,))]
            out["executions"] = [compact(dict(zip(("execution_id","state","cleanup"), r))) for r in db.execute(
                "SELECT id,state,json_extract(payload,'$.cleanup') FROM executions WHERE sandbox_id=? ORDER BY id LIMIT 8", (sandbox,))]
    except sqlite3.Error:
        out["database_observation_complete"] = False
    record = decode(read(native/"records"/(sandbox+".json"),65537))
    owner = record.get("owner")
    if isinstance(owner,dict) and (owner.get("installation_id"),owner.get("sandbox_id")) == (installation,sandbox):
        out["native_record"] = compact({"native_phase":record.get("phase"),"sandbox_id":sandbox})
    else:
        out["native_record"] = {"observed":False}
    return out


def report(scratch, mode, phase, exit_code):
    result = {"result":"failed","source_commit":os.environ["GITHUB_SHA"],"run_id":os.environ["GITHUB_RUN_ID"],
              "run_attempt":os.environ["GITHUB_RUN_ATTEMPT"],"failed_mode":mode,"failed_step":phase,
              "exit_code":int(exit_code),"installations":{}}
    for item in ("desktop","commands-only"):
        steps = {}
        for step in STEPS:
            status = read(scratch/f"{item}.{step}.rc",8).strip()
            if status.isdigit():
                raw = read(scratch/f"{item}.{step}.json",65537)
                data = decode(raw)
                if step == "check-disabled-route":
                    receipt = {key: data[key] for key in ("anonymous_http_status", "desktop_http_status")
                               if type(data.get(key)) is int and 100 <= data[key] <= 599}
                else:
                    receipt = clients_receipt(data) if step=="clients" else compact(data)
                entry = {"exit_code":int(status),"receipt":receipt}
                if data:
                    entry["receipt_sha256"] = hashlib.sha256(raw).hexdigest()
                if step == "smoke" and int(status):
                    entry["errors"] = smoke_errors(scratch/f"{item}.{step}.stderr")
                steps[step] = entry
        result["installations"][item] = steps
    digest = read(scratch/"archive.sha256").decode("ascii","replace").strip()
    if SHA.fullmatch(digest):
        result["archive_sha256"] = digest
    selected = result["installations"][mode]
    installed = selected.get("doctor",{}).get("receipt",{}).get("installation_id") or selected.get("install",{}).get("receipt",{}).get("installation_id")
    current = read(Path("/etc/goldenhoop-desktop/installation-id"),128).decode("ascii","replace").strip()
    if uuid(installed) and installed == current:
        errors = selected.get("smoke",{}).get("errors",[])
        sandbox = next((row["sandbox_id"] for row in errors if row.get("sandbox_id")), None)
        result["before_fixture_retirement"] = observe(installed,sandbox,Path("/var/lib/goldenhoop-desktop-api/control.db"),Path("/var/lib/gh-desktop/n"))
    return result


if __name__ == "__main__":
    print(json.dumps(report(Path(sys.argv[1]), *sys.argv[2:])))
