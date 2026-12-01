"""Verify systemd retains the exact Linux mount namespace across service failure."""
import argparse
import json
from pathlib import Path
import re
import tempfile
import time
from uuid import uuid4

from kubernetes_gvisor_stage import KindFixture, call, digest_file


ROOT = Path(__file__).resolve().parents[1]
RECEIPT = "installation-mount-namespace.json"


def check(cluster, binary, report):
    installation = str(uuid4())
    unit = "gh-m6-" + installation[:13] + ".service"
    impostor_unit = unit.removesuffix(".service") + "-other.service"
    wrong_fd_unit = unit.removesuffix(".service") + "-wrong.service"
    scope = f"/root/gh-m6-{installation}"
    program = scope + "/join"
    data_root = scope + "/state"
    probe = scope + "/probe"
    node = cluster.on_node
    node("install", "-d", "-m", "0700", scope, probe)
    call(["docker", "cp", binary, f"{cluster.node}:{program}"], timeout=65)
    assert node("sha256sum", program).split()[0] == report["binary_sha256"]
    node("chmod", "0700", program)
    command = (program, installation, data_root)
    template = (ROOT / "packaging/systemd/goldenhoop-firecracker@.service").read_text(encoding="utf-8")
    fixture_unit, substitutions = re.subn(r"(?m)^ExecStart=.+$", "ExecStart=" + " ".join(command), template)
    assert substitutions == 1
    fixture_unit = fixture_unit.replace("%i", installation)

    def properties(name, *keys):
        lines = node("systemctl", "show", name, *(f"--property={key}" for key in keys)).splitlines()
        return {key: value for line in lines if "=" in line for key, value in [line.split("=", 1)]}

    def main_pid():
        return int(properties(unit, "MainPID").get("MainPID", "0"))

    def inside(pid, *argv):
        assert pid > 1
        return node("nsenter", f"--mount=/proc/{pid}/ns/mnt", "--", *argv)

    def receipt():
        return json.loads(node("cat", data_root + "/" + RECEIPT))

    def await_rejoin(previous=0):
        deadline = time.monotonic() + 28
        while time.monotonic() < deadline:
            status = properties(unit, "MainPID", "ActiveState", "NFileDescriptorStore")
            pid = int(status.get("MainPID", "0"))
            if pid > 1 and pid != previous and status.get("NFileDescriptorStore") == "1":
                try:
                    record = receipt()
                    ns = node("readlink", f"/proc/{pid}/ns/mnt")
                    if record["phase"] == "active" and ns == f'mnt:[{record["namespace"]["inode"]}]':
                        return pid, ns, record
                except (RuntimeError, ValueError):
                    pass
            time.sleep(.25)
        raise RuntimeError("systemd did not return the original mount descriptor: "
                           + node("journalctl", "-u", unit, "-n", "25", "--no-pager")[-3500:])

    def original_store_holds(namespace):
        return namespace in node("sh", "-c", 'for fd in /proc/1/fd/*; do readlink "$fd" || :; done').splitlines()

    written = {}

    def install(name, contents):
        path = "/run/systemd/system/" + name
        node("sh", "-ec", 'set -C; umask 022; cat > "$1"', "fixture", path, data=contents.encode())
        written[name] = path
        node("systemctl", "daemon-reload")

    def refused(name, error, extra=""):
        contents = fixture_unit.replace("[Service]\n", "[Service]\n" + extra)
        contents = contents.replace("Restart=on-failure", "Restart=no")
        install(name, contents)
        node("systemctl", "start", "--no-block", name)
        until = time.monotonic() + 22
        while time.monotonic() < until:
            result = properties(name, "ActiveState", "ExecMainStatus", "Result")
            if result.get("ActiveState") == "failed":
                assert result.get("Result") == "exit-code" and result.get("ExecMainStatus") == "1", result
                log = node("journalctl", "-u", name, "-n", "25", "--no-pager")
                assert error in log, log[-3500:]
                return
            time.sleep(.25)
        raise AssertionError(f"original installed scope was not refused by {name}")

    report["systemd"] = node("systemctl", "--version").splitlines()[0]
    report["kernel"] = node("uname", "-r")
    host_ns = node("readlink", "/proc/1/ns/mnt")
    namespace = None
    mounted = False
    failed = False
    try:
        # v257 may garbage-collect an inactive unreferenced transient unit
        # along with its store. Exercise the shipped unit's target reference.
        assert node("systemctl", "is-active", "multi-user.target") == "active"
        install(unit, fixture_unit)
        node("systemctl", "enable", "--runtime", unit)
        assert unit in properties("multi-user.target", "Wants")["Wants"].split()
        node("systemctl", "start", "--no-block", unit)
        first_pid, namespace, original = await_rejoin()
        assert host_ns != namespace and original["installation"] == installation
        assert original_store_holds(namespace)
        assert int(properties(unit, "NRestarts")["NRestarts"]) >= 1
        inside(first_pid, "mount", "-t", "tmpfs", "-o", "size=256k,nodev,nosuid,noexec", "gh-m6-probe", probe)
        mounted = True
        marker = "original-private-mount-" + installation
        inside(first_pid, "sh", "-ec", 'printf "%s" "$1" > "$2"', "fixture", marker, probe + "/proof")
        node("test", "!", "-e", probe + "/proof")
        mount_id = inside(first_pid, "findmnt", "-n", "-o", "ID", "--mountpoint", probe)
        assert re.fullmatch(r"[0-9]+", mount_id)

        node("systemctl", "kill", "--kill-whom=main", "--signal=SIGKILL", unit)
        replacement_pid, recovered, persisted = await_rejoin(first_pid)
        assert recovered == namespace and original == persisted and replacement_pid != first_pid
        node("test", "!", "-e", f"/proc/{first_pid}")
        assert inside(replacement_pid, "findmnt", "-n", "-o", "ID", "--mountpoint", probe) == mount_id
        assert inside(replacement_pid, "cat", probe + "/proof") == marker
        assert original_store_holds(namespace)
        report.update(original_host_namespace=host_ns, held_namespace=namespace,
                      original_main_pid=first_pid, replacement_main_pid=replacement_pid,
                      mount_id=int(mount_id), same_mount_after_sigkill=True,
                      probe_was_invisible_in_host_namespace=True)

        node("systemctl", "stop", unit)
        assert not main_pid() and original_store_holds(namespace)
        node("systemctl", "start", unit)
        restarted_pid, restarted, persisted = await_rejoin(replacement_pid)
        assert restarted == namespace and persisted == original
        assert inside(restarted_pid, "findmnt", "-n", "-o", "ID", "--mountpoint", probe) == mount_id
        assert inside(restarted_pid, "cat", probe + "/proof") == marker
        report.update(explicit_restart_main_pid=restarted_pid, same_mount_after_stop_start=True)

        node("systemctl", "stop", unit)
        assert not main_pid() and original_store_holds(namespace)
        refused(impostor_unit, "original active mount namespace descriptor is missing")
        report["scope_missing_fd_refused"] = True
        foreign_file = scope + "/foreign"
        node("sh", "-ec", 'umask 077; printf fixture > "$1"', "fixture", foreign_file)
        refused(wrong_fd_unit, "descriptor is not a Linux mount namespace",
                f"OpenFile={foreign_file}:goldenhoop-mount-namespace:read-only\n")
        assert receipt() == original and original_store_holds(namespace)
        report.update(result="passed", wrong_fd_type_refused=True)
    except Exception:
        failed = True
        raise
    finally:
        try:
            if mounted:
                # This fixture owns only the temporary probe, not any native VM.
                if not main_pid():
                    node("systemctl", "start", unit)
                actor, current, _ = await_rejoin()
                assert current == namespace
                inside(actor, "umount", "--", probe)
                inside(actor, "test", "!", "-e", probe + "/proof")
                report["original_private_probe_unmounted"] = True
            for name in written:
                if properties(name, "LoadState").get("LoadState") != "not-found":
                    node("systemctl", "stop", name)
            assert not main_pid()
            if unit in written:
                node("systemctl", "disable", "--runtime", unit)
            for name, path in written.items():
                if properties(name, "ActiveState").get("ActiveState") == "failed":
                    node("systemctl", "reset-failed", name)
                node("unlink", path)
                node("test", "!", "-e", path)
            if written:
                node("systemctl", "daemon-reload")
            if namespace is not None:
                # The fixture has no native workloads. Prove that unloading
                # its now-unreferenced unit released the saved descriptor.
                deadline = time.monotonic() + 20
                while original_store_holds(namespace) and time.monotonic() < deadline:
                    time.sleep(.25)
                assert not original_store_holds(namespace), "systemd kept a fixture namespace reference"
                report["systemd_released_fixture_descriptor"] = True
        except Exception as error:
            report["unit_cleanup_error"] = str(error)
            if not failed:
                raise


def check_manager_drain(cluster, binary, report):
    installation = str(uuid4())
    scope = f"/root/gd-{installation[:8]}"
    data_root = scope + "/s p"  # mountinfo escapes this space
    vm_root = data_root + "/vm"
    program = scope + "/manager"
    config = scope + "/config.json"
    unit = f"gh-m6-drain-{installation[:13]}.service"
    path = "/run/systemd/system/" + unit
    node = cluster.on_node
    node("mkdir", "-m", "0700", scope)
    call(["docker", "cp", binary, f"{cluster.node}:{program}"], timeout=65)
    node("test", "-f", program)
    node("test", "!", "-L", program)
    copied = node("stat", "-c", "%u:%g:%a", program)
    node("chown", "0:0", program)
    node("chmod", "0500", program)
    installed = node("stat", "-c", "%u:%g:%a", program)
    assert installed == "0:0:500", installed
    report["manager_binary_ownership"] = {"copied": copied, "installed": installed}
    artifact = {"path": program, "size": binary.stat().st_size, "sha256": digest_file(binary)}
    assert node("sha256sum", program).split()[0] == artifact["sha256"]
    report["manager_binary_sha256"] = artifact["sha256"]
    # This dry installation exercises the actual manager and systemd. It
    # deliberately runs no profile probe and issues no VM boot.
    cfg = {"installation_id": installation, "data_root": data_root,
           "artifacts": dict.fromkeys(("firecracker", "jailer", "kernel", "rootfs"), artifact),
           "supervisor": artifact, "image": "sha256:" + artifact["sha256"],
           "max_resources": {"cpu_millis": 1000, "memory_bytes": 256 * 1024 * 1024, "pids": 64},
           "max_ttl_seconds": 60}
    node("sh", "-ec", 'set -C; umask 077; cat > "$1"', "fixture", config, data=json.dumps(cfg).encode())
    shipped = (ROOT / "packaging/systemd/goldenhoop-firecracker@.service").read_text(encoding="utf-8")
    template, substitutions = re.subn(r"(?m)^ExecStart=.+$", f"ExecStart={program} manage-installed "
                                     f"--installation {installation} --config {config}", shipped)
    assert substitutions == 1
    node("sh", "-ec", 'set -C; umask 022; cat > "$1"', "fixture", path,
         data=template.replace("%i", installation).encode())

    def status():
        return dict(line.split("=", 1) for line in node(
            "systemctl", "show", unit, "-p", "ActiveState", "-p", "MainPID",
            "-p", "NFileDescriptorStore", "-p", "ExecMainStatus",
            "-p", "ExecMainStartTimestampMonotonic").splitlines())

    def receipt():
        return json.loads(node("cat", data_root + "/" + RECEIPT))

    def wait(ready):
        until = time.monotonic() + 35
        while time.monotonic() < until:
            state = status()
            pid = int(state["MainPID"])
            if ready and pid > 1 and state["NFileDescriptorStore"] == "1":
                try:
                    current = receipt()
                    marker = json.loads(node("cat", data_root + "/manager.json"))
                    node("test", "-S", data_root + "/manager.sock")
                    if marker["ready"] and current["phase"] == "active":
                        assert "drain" not in current
                        return pid, current
                except (RuntimeError, ValueError):
                    pass
            if not ready and not pid and state["ActiveState"] in ("inactive", "failed"):
                return state
            time.sleep(.25)
        raise AssertionError("installed manager did not settle: " + journal()[-3500:])

    def journal():
        return node("journalctl", "-u", unit, "-n", "30", "--no-pager")

    def inside(pid, *command):
        return node("nsenter", f"--mount=/proc/{pid}/ns/mnt", "--", *command)

    def stop():
        node("systemctl", "stop", "--no-block", unit)
        return wait(False)

    def refuse(*argv, message):
        output = node("sh", "-ec", 'if "$@" 2>&1; then exit 99; fi', "fixture", *argv)
        assert message in output, output

    def original_store_files():
        expected = f'mnt:[{original["namespace"]["inode"]}]'
        files = node("sh", "-ec", r'''
for fd in /proc/1/fd/*; do
    if test "$(readlink "$fd" || :)" = "$1"; then printf '%s\n' "$fd"; fi
done
''', "fixture", expected).splitlines()
        assert all(re.fullmatch(r"/proc/1/fd/[0-9]+", file) for file in files)
        return files

    def inside_saved(*argv):
        [fd] = original_store_files()
        return node("nsenter", f"--mount={fd}", "--", *argv)

    def wait_for_exit(previous, expected_state, code, descriptors):
        until = time.monotonic() + 35
        while time.monotonic() < until:
            state = status()
            if (state["ExecMainStartTimestampMonotonic"] != previous
                    and state["ActiveState"] == expected_state and state["MainPID"] == "0"):
                assert state["ExecMainStatus"] == code and state["NFileDescriptorStore"] == descriptors, state
                return state
            time.sleep(.25)
        raise AssertionError("installed retirement did not settle: " + journal()[-3500:])

    mounted = False
    original = None
    try:
        node("systemctl", "daemon-reload")
        node("systemctl", "enable", "--runtime", unit)
        node("systemctl", "start", "--no-block", unit)
        pid, original = wait(True)
        inside(pid, "mount", "-t", "tmpfs", "-o", "size=256k,mode=0700,nodev,nosuid,noexec",
               "gh-drain-probe", vm_root)
        mounted = True
        mount_id = inside(pid, "findmnt", "-n", "-o", "ID", "--mountpoint", vm_root)
        state = stop()
        assert state["ExecMainStatus"] == "1" and state["NFileDescriptorStore"] == "1", state
        assert receipt() == original
        assert "a mount remains at or below the installed VM directory" in journal()
        report["mount_refused_drain_with_original_descriptor_held"] = True
        refuse(program, "request-retirement", "--config", config, message="retirement requires a confirmed drain")
        if state["ActiveState"] == "failed":
            node("systemctl", "reset-failed", unit)
        node("systemctl", "start", "--no-block", unit)
        replacement, current = wait(True)
        assert replacement != pid and current == original
        assert inside(replacement, "findmnt", "-n", "-o", "ID", "--mountpoint", vm_root) == mount_id
        inside(replacement, "umount", "--", vm_root)
        mounted = False
        state = stop()
        assert state["ExecMainStatus"] == "0" and state["NFileDescriptorStore"] == "1", state
        config_sha = node("sha256sum", data_root + "/config.json").split()[0]
        drained = receipt()
        assert drained == {**original, "phase": "drained", "drain": {
            "config_sha256": config_sha, "inventory": {"vm_generations": 0, "volumes": None}}}
        report["actual_manager_drain"] = drained["drain"]
        node("systemctl", "start", "--no-block", unit)
        _, resumed = wait(True)
        assert resumed == original
        report["clean_restart_consumed_previous_drain_receipt"] = True
        refuse(program, "request-retirement", "--config", config, message="native installation already has an owner")
        assert receipt() == original
        report["retirement_request_refused_running_manager"] = True
        state = stop()
        assert state["ExecMainStatus"] == "0" and receipt() == drained

        mismatch = scope + "/other-config.json"
        node("sh", "-ec", 'set -C; umask 077; cat > "$1"', "fixture", mismatch,
             data=json.dumps({**cfg, "max_ttl_seconds": 61}).encode())
        refuse(program, "request-retirement", "--config", mismatch, message="differs from the original drain")
        assert receipt() == drained and len(original_store_files()) == 1
        report["retirement_request_refused_changed_configuration"] = True

        request = node(program, "request-retirement", "--config", config)
        assert json.loads(request) == {"retirement": "requested", "requires_service_start": True}
        requested = {**drained, "phase": "retirement_requested"}
        assert receipt() == requested and len(original_store_files()) == 1
        # Add a late kernel mount after the drain and durable request. The
        # first retirement invocation must reobserve it through the saved FD.
        inside_saved("mount", "-t", "tmpfs", "-o", "size=256k,mode=0700,nodev,nosuid,noexec",
                     "gh-retirement-probe", vm_root)
        mounted = True
        late = inside_saved("findmnt", "-n", "-o", "ID", "--mountpoint", vm_root)
        node("systemctl", "reset-failed", unit)
        before = status()["ExecMainStartTimestampMonotonic"]
        node("systemctl", "start", "--no-block", unit)
        wait_for_exit(before, "failed", "78", "1")
        assert receipt() == requested and "installed namespace retirement refused" in journal()
        assert "a mount remains at or below the installed VM directory" in journal()
        assert inside_saved("findmnt", "-n", "-o", "ID", "--mountpoint", vm_root) == late
        report["late_mount_blocked_retirement_and_preserved_original_descriptor"] = True
        inside_saved("umount", "--", vm_root)
        mounted = False

        # Retry the exact request. A successful release must run a second
        # invocation without its inherited FD before observing retirement.
        assert json.loads(node(program, "request-retirement", "--config", config)) == json.loads(request)
        node("systemctl", "reset-failed", unit)
        before = status()["ExecMainStartTimestampMonotonic"]
        node("systemctl", "start", "--no-block", unit)
        final = wait_for_exit(before, "inactive", "0", "0")
        retired = {**drained, "phase": "retired"}
        assert receipt() == retired and not original_store_files()
        assert '"retirement":"complete"' in journal()
        node("test", "!", "-e", data_root + "/manager.sock")
        report["actual_namespace_retirement"] = {"phase": "retired", "original_descriptor_absent": True,
                                                "recorded_namespace": retired["namespace"]}

        refuse(program, "manage", "--config", config, message="installed manager must recover")
        node("systemctl", "start", "--no-block", unit)
        wait_for_exit(final["ExecMainStartTimestampMonotonic"], "inactive", "0", "0")
        assert receipt() == retired and not original_store_files()
        node("test", "!", "-e", data_root + "/manager.sock")
        report["retired_scope_cannot_admit_new_work"] = True
    finally:
        if mounted:
            inside_saved("umount", "--", vm_root)
        state = stop()
        node("systemctl", "disable", "--runtime", unit)
        if state["ActiveState"] == "failed":
            node("systemctl", "reset-failed", unit)
        node("unlink", path)
        node("test", "!", "-e", path)
        node("systemctl", "daemon-reload")


def main():
    if not __debug__:
        raise RuntimeError("fixture assertions must be enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("binary", "kind", "work-dir", "output"):
        parser.add_argument("--" + option, required=True, type=Path)
    parser.add_argument("--manager-binary", required=True, type=Path)
    parser.add_argument("--source-commit")
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    manager = args.manager_binary.resolve(strict=True)
    assert Path.cwd() == ROOT
    head = call(["git", "rev-parse", "HEAD"])
    if args.source_commit:
        assert re.fullmatch(r"[0-9a-f]{40}", args.source_commit) and args.source_commit == head
    sources = [ROOT / name for name in ("Cargo.toml", "Cargo.lock", "tests/firecracker_install_mount_namespace.py",
                                       ".github/workflows/firecracker-install-namespace.yml",
                                       "tests/kubernetes_gvisor_stage.py",
                                       "packaging/systemd/goldenhoop-firecracker@.service")]
    sources += sorted((ROOT / "crates/firecracker").rglob("*.rs"))
    report = {"result": "failed", "cleanup": "unknown",
              "binary_sha256": digest_file(binary), "scope": "Linux namespace and systemd; no KVM workload",
              "source_files_sha256": {p.relative_to(ROOT).as_posix(): digest_file(p) for p in sources}}
    report["source_commit" if args.source_commit else "worktree_base"] = head
    with tempfile.TemporaryDirectory(prefix="gh-m6-namespace-", dir=args.work_dir) as temporary:
        root = Path(temporary).resolve()
        assert root.is_relative_to(args.work_dir.resolve(strict=True))
        cluster = KindFixture(root, args.kind.resolve(strict=True))
        report["cluster"] = cluster.name
        try:
            cluster.start()
            check(cluster, binary, report)
            check_manager_drain(cluster, manager, report)
        except Exception as error:
            report.update(result="failed", error=f"{type(error).__name__}: {error}")
        finally:
            try:
                cluster.close()
                report["owned_cluster_network_and_volumes_absent"] = True
            except Exception as error:
                report.update(result="failed", cleanup_error=str(error))
    report["temporary_directory_absent"] = not root.exists()
    if report.get("owned_cluster_network_and_volumes_absent") and report["temporary_directory_absent"]:
        if report["result"] == "passed":
            assert report["original_private_probe_unmounted"] and report["systemd_released_fixture_descriptor"]
        report["cleanup"] = "complete"
    else:
        report["result"] = "failed"
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("x", encoding="utf-8", newline="\n") as file:
        json.dump(report, file, indent=2, sort_keys=True)
        file.write("\n")
    print(json.dumps({k: v for k, v in report.items() if k != "source_files_sha256"}, sort_keys=True), flush=True)
    return 0 if report["result"] == "passed" else 1


if __name__ == "__main__":
    raise SystemExit(main())
