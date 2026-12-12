"""Exercise the two real installed supervisors around a durable systemd drain."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import tempfile
import time
import traceback
from uuid import uuid4

from kubernetes_gvisor_stage import KindFixture, call, digest_file


ROOT = Path(__file__).resolve().parents[1]
BASELINE = "bb9f10039c11e5a16acd9dc469c9df91e2ec3622"
UNIT = "packaging/systemd/goldenhoop-firecracker@.service"


def exercise(cluster, baseline, candidate, report):
    node = cluster.on_node
    installation = str(uuid4())
    # The jailer derives per-VM paths below this root, within sockaddr_un.
    scope = "/root/gu-" + installation[:8]
    data_root, vm = scope + "/s", scope + "/s/vm"
    unit = "gh-up-" + installation + ".service"
    unit_path = "/run/systemd/system/" + unit
    marker = data_root + "/installation-mount-namespace.json"
    persisted = data_root + "/config.json"
    node("mkdir", "-m", "0700", scope)

    def populate(source, name):
        path = scope + "/" + name
        digest = digest_file(source)
        call(["docker", "cp", source, f"{cluster.node}:{path}"], timeout=115)
        node("chown", "0:0", path)
        node("chmod", "0500", path)
        assert node("sha256sum", path).split()[0] == digest
        return {"path": path, "size": source.stat().st_size, "sha256": digest}

    old, new = populate(baseline, "old"), populate(candidate, "candidate")
    assert old["sha256"] != new["sha256"]
    report.update(baseline_binary_sha256=old["sha256"], candidate_binary_sha256=new["sha256"])
    cfg = {"installation_id": installation, "data_root": data_root,
           "artifacts": dict.fromkeys(("firecracker", "jailer", "kernel", "rootfs"), old),
           "supervisor": old, "image": "sha256:" + old["sha256"],
           "max_resources": {"cpu_millis": 1000, "memory_bytes": 256 * 1024 * 1024, "pids": 64},
           "max_ttl_seconds": 60}
    candidate_cfg = {**cfg, "supervisor": new}
    old_path, next_path, invalid_path = (scope + "/" + name for name in ("old.json", "next.json", "invalid.json"))
    for path, value in ((old_path, cfg), (next_path, candidate_cfg),
                        (invalid_path, {**candidate_cfg, "max_ttl_seconds": 61})):
        node("sh", "-ec", 'set -C; umask 077; cat > "$1"', "fixture", path, data=json.dumps(value).encode())

    def status():
        fields = ("ActiveState", "MainPID", "NFileDescriptorStore", "ExecMainStatus", "ExecMainStartTimestampMonotonic")
        return dict(line.split("=", 1) for line in node(
            "systemctl", "show", unit, *(f"--property={field}" for field in fields)).splitlines())

    def contents():
        return json.loads(node("cat", marker))

    def journal():
        return node("journalctl", "--no-pager", "-u", unit, "-n", "45")

    def wait(predicate, timeout=35):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                value = predicate(status())
                if value:
                    return value
            except RuntimeError:
                pass
            time.sleep(.2)
        raise AssertionError(f"installed upgrade fixture did not settle: {status()}\n{journal()[-3800:]}")

    prior_content = None

    def set_program(program, path):
        nonlocal prior_content
        if prior_content is not None:
            assert status()["MainPID"] == "0"
            assert node("cat", unit_path) == prior_content.strip()
        template = (ROOT / UNIT).read_text(encoding="utf-8").replace("%i", installation)
        template = template.replace("StartLimitIntervalSec=45s", "StartLimitIntervalSec=0")
        template = template.replace("Restart=on-failure", "Restart=no\nRestartForceExitStatus=75")
        content, count = re.subn(r"(?m)^ExecStart=.+$", f"ExecStart={program['path']} manage-installed "
                                  f"--installation {installation} --config {path}", template)
        assert count == 1
        scratch = unit_path + ".fixture"
        node("sh", "-ec", 'set -C; umask 022; cat > "$1"', "fixture", scratch, data=content.encode())
        if prior_content is None:
            node("test", "!", "-e", unit_path)
        node("mv", "--", scratch, unit_path)
        prior_content = content
        node("systemctl", "daemon-reload")

    def start():
        before = status()["ExecMainStartTimestampMonotonic"]
        if status()["ActiveState"] == "failed":
            node("systemctl", "reset-failed", unit)
        node("systemctl", "start", "--no-block", unit)
        return before

    def ready(expected):
        def sample(status):
            pid = int(status["MainPID"])
            if pid <= 1 or status["NFileDescriptorStore"] != "1" or contents()["phase"] != "active":
                return
            proof = json.loads(node("cat", data_root + "/manager.json"))
            if proof["ready"] and proof["process"]["pid"] == pid:
                assert proof["process"]["executable_sha256"] == expected["sha256"]
                assert node("sha256sum", f"/proc/{pid}/exe").split()[0] == expected["sha256"]
                return proof
        return wait(sample)

    def failed(before, text):
        def stopped(value):
            return (value["ExecMainStartTimestampMonotonic"] != before and value["MainPID"] == "0"
                    and value["ActiveState"] == "failed" and value["NFileDescriptorStore"] == "1" and value)
        assert wait(stopped)["ExecMainStatus"] == "1"
        assert text in journal(), journal()[-3800:]

    def drain():
        node("systemctl", "stop", "--no-block", unit)
        assert wait(lambda state: state["MainPID"] == "0" and state["ActiveState"] == "inactive"
                    and state)["ExecMainStatus"] == "0"
        record = contents()
        assert record["phase"] == "drained" and status()["NFileDescriptorStore"] == "1"
        return record

    def refused(argv, message):
        actual = node("sh", "-ec", 'if "$@" 2>&1; then exit 99; fi', "fixture", *argv)
        assert message in actual, actual

    prepare = (new["path"], "prepare-installed-upgrade", "--config", old_path, "--candidate-config")
    cancel = (new["path"], "cancel-installed-upgrade", "--config", old_path)
    set_program(old, old_path)
    node("systemctl", "enable", "--runtime", unit)
    start()
    first = ready(old)
    initial = contents()
    sandbox, generation = str(uuid4()), str(uuid4())
    journal_path = f"{data_root}/records/{sandbox}.json"
    # Retain a terminal journal for a generation that never acquired a VM.
    # Both releases must observe its physical absence in the original namespace.
    journal_value = {"format": 1,
                     "owner": {"installation_id": installation, "sandbox_id": sandbox, "generation": generation,
                               "request_sha256": "1" * 64, "host_boot_id": first["process"]["boot_id"],
                               "expires_at": "2000-01-01T00:00:00Z", "boot_deadline_ns": 1},
                     "artifacts": cfg["artifacts"], "resources": cfg["max_resources"],
                     "supervisor_artifact": old, "original_cgroup": first["original_cgroup"],
                     "phase": "collected", "ever_ready": False, "error": "fixture closed before VM launch",
                     "supervisor_cgroup_events": {}}
    original_journal = json.dumps(journal_value, separators=(",", ":"))
    node("sh", "-ec", 'set -C; umask 077; cat > "$1"', "fixture", journal_path, data=original_journal.encode())
    refused((*prepare, next_path), "native installation already has an owner")
    assert contents() == initial
    stopped = drain()
    assert stopped["drain"]["inventory"]["vm_generations"] == 1

    def config_sha():
        return node("sha256sum", persisted).split()[0]

    def stage_written_config(prepared):
        # Recreate the durable state if the candidate replaces config.json
        # and exits before the prepared namespace record can be committed.
        value = json.loads(node("cat", persisted))
        value["supervisor"] = {key: new[key] for key in value["supervisor"]}
        raw = json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode()
        expected = prepared["supervisor_upgrade"]["replacement_config_sha256"]
        assert hashlib.sha256(raw).hexdigest() == expected
        node("sh", "-ec", 'set -C; umask 077; cat > "$1"; mv -T -- "$1" "$2"',
             "fixture", persisted + ".fixture", persisted, data=raw)
        assert config_sha() == expected and contents() == prepared

    original_hash = config_sha()
    assert original_hash == stopped["drain"]["config_sha256"]
    set_program(new, next_path)
    failed(start(), "installed configuration changed without a prepared upgrade")
    assert contents() == stopped and config_sha() == original_hash
    refused((*prepare, invalid_path), "may change only the supervisor artifact")
    assert contents() == stopped
    assert json.loads(node(*prepare, next_path))["upgrade"] == "prepared"
    prepared = contents()
    assert prepared["drain"] == stopped["drain"] and config_sha() == original_hash
    assert json.loads(node(*prepare, next_path))["upgrade"] == "prepared" and contents() == prepared
    stage_written_config(prepared)
    assert json.loads(node(*cancel)) == {"upgrade": "cancelled"}
    assert contents() == stopped and config_sha() == original_hash
    set_program(old, old_path)
    start()
    assert ready(old)["epoch"] != first["epoch"] and contents()["namespace"] == initial["namespace"]
    drain()
    node(*prepare, next_path)
    prepared = contents()
    set_program(new, next_path)
    namespace = f'mnt:[{prepared["namespace"]["inode"]}]'
    stored = node("sh", "-ec",
                  'for f in /proc/1/fd/*; do if test "$(readlink "$f" || :)" = "$1"; then printf "%s\\n" "$f"; fi; done',
                  "fixture", namespace).splitlines()
    [descriptor] = stored
    assert re.fullmatch(r"/proc/1/fd/[0-9]+", descriptor)
    in_namespace = ("nsenter", f"--mount={descriptor}", "--")
    node(*in_namespace, "mount", "-t", "tmpfs", "-o", "size=64k,nodev,nosuid,noexec", "gh-upgrade-late", vm)
    try:
        failed(start(), "a mount remains at or below the installed VM directory")
        assert contents() == prepared and config_sha() == original_hash
    finally:
        assert node(*in_namespace, "findmnt", "-n", "-o", "SOURCE", "--mountpoint", vm) == "gh-upgrade-late"
        node(*in_namespace, "umount", "--", vm)
    stage_written_config(prepared)
    start()
    changed = ready(new)
    active = contents()
    assert active["namespace"] == initial["namespace"] and active["root"] == initial["root"]
    assert "supervisor_upgrade" not in active and active["configuration_sha256"] == config_sha() == changed["config_sha256"]
    assert changed["epoch"] != first["epoch"]
    [authorization] = active["closed_journal_upgrades"]
    assert authorization == prepared["supervisor_upgrade"]["authorization"]
    assert node("cat", journal_path) == original_journal
    seal = json.loads(node("cat", f"{data_root}/collected-upgrade-{authorization}/{sandbox}.json"))
    assert seal["sandbox"] == sandbox and seal["generation"] == generation and seal["installation"] == installation
    accepted = drain()
    set_program(old, old_path)
    failed(start(), "unknown field")
    assert contents() == accepted and config_sha() == changed["config_sha256"]
    set_program(new, next_path)

    def replace_fixture_journal(text):
        node("sh", "-ec", 'set -C; umask 077; cat > "$1"; mv -T -- "$1" "$2"',
             "fixture", journal_path + ".fixture", journal_path, data=text.encode())

    replace_fixture_journal(json.dumps({**journal_value, "error": "altered terminal history"}))
    failed(start(), "native generation image or executable artifacts differ")
    replace_fixture_journal(original_journal)
    start()
    assert ready(new)["epoch"] != changed["epoch"] and node("cat", journal_path) == original_journal
    assert drain()["drain"]["inventory"]["vm_generations"] == 1
    node(new["path"], "request-retirement", "--config", next_path)
    start()
    wait(lambda state: state["MainPID"] == "0" and state["NFileDescriptorStore"] == "0"
         and state["ActiveState"] == "inactive" and contents()["phase"] == "retired")
    node("systemctl", "disable", "--runtime", unit)
    assert node("cat", unit_path) == prior_content.strip()
    node("rm", "--", unit_path)
    node("systemctl", "daemon-reload")
    node("test", "!", "-e", unit_path)
    report.update(original_namespace=initial["namespace"], candidate_namespace=active["namespace"],
                  original_epoch=first["epoch"], candidate_epoch=changed["epoch"],
                  refused_unprepared_configuration=True, rollback_before_activation=True,
                  rollback_after_config_write_before_activation=True,
                  late_mount_refused_before_admission=True, resumed_prepared_upgrade=True,
                  resumed_after_config_write_before_activation=True,
                  collected_legacy_journal_retained_and_read=True, changed_legacy_journal_refused=True,
                  backwards_startup_refused=True, final_descriptor_count=0, owned_unit_absent=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("kind", "baseline", "candidate", "work-dir", "output"):
        parser.add_argument("--" + option, required=True, type=Path)
    args = parser.parse_args()
    paths = (UNIT, "Cargo.lock", "crates/firecracker/src/main.rs", "crates/firecracker/src/lifecycle/manager.rs",
             "crates/firecracker/src/lifecycle/installation.rs", "crates/firecracker/src/lifecycle/installation/upgrade.rs",
             "crates/firecracker/src/lifecycle/installation/history.rs", "crates/firecracker/src/lifecycle/driver.rs",
             "crates/firecracker/src/lifecycle.rs",
             "crates/firecracker/src/lifecycle/installation/retirement.rs", "tests/firecracker_installed_upgrade_contract.py")
    for component in ("driver", "manager"):
        directory = ROOT / "crates/firecracker/src/lifecycle" / component
        paths += tuple(path.relative_to(ROOT).as_posix() for path in sorted(directory.rglob("*.rs")))
    report = {"result": "failed", "scope": "real systemd and two manager binaries; no KVM guest",
              "baseline_source": BASELINE, "checkout_base_commit": call(["git", "rev-parse", "HEAD"]),
              "source_files_sha256": {name: digest_file(ROOT / name) for name in paths}}
    with tempfile.TemporaryDirectory(prefix="gh-m6-supervisor-upgrade-", dir=args.work_dir) as scratch:
        cluster = KindFixture(Path(scratch), args.kind.resolve(strict=True))
        try:
            cluster.start()
            exercise(cluster, args.baseline, args.candidate, report)
            report["result"] = "passed"
        except Exception:
            report["error"] = traceback.format_exc()[-5000:]
        finally:
            try:
                cluster.close()
                report["cluster_cleanup"] = "complete"
            except Exception:
                report.update(result="failed", cleanup_error=traceback.format_exc()[-2800:])
    report["cleanup"] = "complete" if report.get("cluster_cleanup") == "complete" and not Path(scratch).exists() else "unconfirmed"
    assert not args.output.exists()
    args.output.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(json.dumps({key: report.get(key) for key in ("result", "cleanup", "error")}))
    return int(report["result"] != "passed" or report["cleanup"] != "complete")


if __name__ == "__main__":
    raise SystemExit(main())
