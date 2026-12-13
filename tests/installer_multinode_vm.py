"""Own a private QEMU pair and bind its guest and teardown receipts to one input."""

import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from uuid import UUID, uuid4

sys.path.insert(0, str(Path(__file__).resolve().parent))
from installer_multinode_contract import SOURCES as CONTRACT_SOURCES
from installer_multinode_vm_guest import GATEWAY, MEDIA, NODES, RECEIPT
from installer_offline_vm import checked_inputs, cmd


SOURCES = (*CONTRACT_SOURCES, "installer_multinode_vm_guest.py", "installer_offline_vm_guest.py")
STAGES = {"seed": "target", "join": "peer", "contract": "target"}
BRIDGE = "ghfixture0"
TAP = {"target": "ghfixture1", "peer": "ghfixture2"}


def ip(*args):
    return cmd("ip", *args, capture_output=True).stdout


def links():
    return {item["ifname"] for item in json.loads(ip("-j", "link", "show"))}


@contextmanager
def private_network(report):
    with open("/proc/thread-self/ns/net", "rb") as original:
        before = os.fstat(original.fileno())
        os.unshare(os.CLONE_NEWNET)
        created = []
        try:
            assert Path("/proc/thread-self/ns/net").stat().st_ino != before.st_ino, "refusing to use the runner's network"
            assert links() == {"lo"}, "the private namespace must start empty"
            ip("link", "set", "lo", "up")
            ip("link", "add", BRIDGE, "type", "bridge")
            created.append(BRIDGE)
            ip("address", "add", GATEWAY + "/24", "dev", BRIDGE)
            ip("link", "set", BRIDGE, "up")
            for dev in TAP.values():
                ip("tuntap", "add", "dev", dev, "mode", "tap")
                created.append(dev)
                ip("link", "set", dev, "master", BRIDGE)
                ip("link", "set", dev, "up")
            assert links() == {"lo", BRIDGE, *TAP.values()}
            assert not ip("-4", "route", "show", "default") and not ip("-6", "route", "show", "default")
            report["network"] = "private-linux-bridge-in-new-network-namespace"
            yield
        finally:
            try:
                # The interfaces were created in this process's private network namespace.
                for dev in reversed(created):
                    if dev in links():
                        if dev in TAP.values():
                            ip("tuntap", "del", "dev", dev, "mode", "tap")
                        else:
                            ip("link", "delete", dev)
                report["network_resources_absent"] = links() == {"lo"}
            finally:
                os.setns(original.fileno(), os.CLONE_NEWNET)
            report["runner_network_restored"] = os.path.samestat(Path("/proc/thread-self/ns/net").stat(), before)


def payload(args, root, identity):
    files = root / "payload"
    files.mkdir()
    source = Path(__file__).resolve().parent
    for name in SOURCES:
        shutil.copyfile(source / name, files / name)
    for name, item in (("goldenhoop-install.sh", args.entry), ("release.tar.gz", args.release),
                       (args.dependency_name, args.dependencies)):
        shutil.copyfile(item, files / name)
    (files / "inputs.json").write_text(json.dumps(identity), encoding="utf-8")
    media = root / "fixture.iso"
    cmd("genisoimage", "-quiet", "-iso-level", "3", "-R", "-V", "GHMULTI", "-o", media, files, timeout=240)
    return media


def key(path):
    cmd("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", path)
    return path.with_suffix(".pub").read_text(encoding="ascii").strip()


def network_config(role):
    _, address, mac = NODES[role]
    return {"version": 2, "ethernets": {"test_node": {
        "match": {"macaddress": mac}, "set-name": "ghnet0",
        "dhcp4": False, "dhcp6": False, "accept-ra": False,
        "addresses": [address + "/24"], "routes": [{"to": "default", "via": GATEWAY}],
    }}}


def user_config(controller_public, host_private, host_public):
    return {"disable_root": True, "ssh_pwauth": False, "ssh": {"emit_keys_to_console": False},
            "ssh_keys": {"ed25519_private": host_private, "ed25519_public": host_public},
            "users": [{"name": "ghfixture", "lock_passwd": True, "shell": "/bin/bash",
                       "ssh_authorized_keys": [controller_public], "sudo": "ALL=(root) NOPASSWD:ALL"}],
            "package_update": False, "package_upgrade": False,
            "runcmd": [["/bin/bash", "-ec", "install -d " + str(MEDIA)
                        + " && mount -o ro,nosuid,nodev LABEL=GHMULTI " + str(MEDIA)
                        + " && touch /run/gh-multinode-ready"]]}


class Guest:
    def __init__(self, role, root, args, identity, fmt, media, controller, public):
        self.role = role
        self.root = root / role
        self.proc = None
        self.root.mkdir()
        self.disk = self.root / "disk.qcow2"
        hostname, address, mac = NODES[role]
        host_key = self.root / "host-key"
        host_public = key(host_key)
        known_hosts = self.root / "known_hosts"
        known_hosts.write_text(f"{address} {host_public}\n", encoding="ascii")
        self.ssh_base = ["ssh", "-T", "-F", "/dev/null", "-i", str(controller), "-o", "BatchMode=yes",
                         "-o", "IdentitiesOnly=yes", "-o", "ClearAllForwardings=yes", "-o", "ConnectTimeout=4",
                         "-o", "HostKeyAlgorithms=ssh-ed25519", "-o", "GlobalKnownHostsFile=/dev/null",
                         "-o", f"UserKnownHostsFile={known_hosts}", "-o", "StrictHostKeyChecking=yes",
                         "ghfixture@" + address]
        user, meta, net = (self.root / name for name in ("user-data", "meta-data", "network-config"))
        config = user_config(public, host_key.read_text(encoding="ascii"), host_public)
        user.write_text("#cloud-config\n" + json.dumps(config) + "\n", encoding="utf-8")
        meta.write_text(f"instance-id: gh-multinode-{identity['fixture_id']}-{role}\nlocal-hostname: {hostname}\n",
                        encoding="utf-8")
        net.write_text(json.dumps(network_config(role)) + "\n", encoding="utf-8")
        seed = self.root / "seed.iso"
        cmd("cloud-localds", "--network-config", net, seed, user, meta)
        cmd("qemu-img", "create", "-q", "-f", "qcow2", "-F", fmt, "-b", args.image.resolve(), self.disk, "24G")
        firmware = Path("/usr/share/OVMF")
        code = firmware / "OVMF_CODE_4M.fd"
        variables = self.root / "nvram.fd"
        shutil.copyfile(firmware / "OVMF_VARS_4M.fd", variables)
        assert code.is_file()
        self.qemu = ["qemu-system-x86_64", "-enable-kvm", "-cpu", "host", "-uuid", str(uuid4()),
                     "-smp", "4" if role == "target" else "2", "-m", "6144" if role == "target" else "3072",
                     "-display", "none", "-monitor", "none", "-serial", "none", "-no-reboot",
                     "-netdev", f"tap,id=private,ifname={TAP[role]},script=no,downscript=no",
                     "-device", f"virtio-net-pci,netdev=private,mac={mac}",
                     "-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={code}",
                     "-drive", f"if=pflash,unit=1,format=raw,file={variables}",
                     "-drive", f"file={self.disk},if=virtio,format=qcow2",
                     "-drive", f"file={seed},format=raw,media=cdrom,readonly=on",
                     "-drive", f"file={media},format=raw,media=cdrom,readonly=on"]

    def ssh(self, *args, data=None, timeout=40, check=True):
        return subprocess.run([*self.ssh_base, shlex.join(map(str, args))], input=data,
                              capture_output=True, timeout=timeout, check=check)

    def step(self, name, *, data=None, timeout):
        try:
            return self.ssh("sudo", "-n", "python3", "-IB", MEDIA / "installer_multinode_vm_guest.py",
                            name, data=data, timeout=timeout)
        except subprocess.CalledProcessError as error:
            # Guest streams can carry join material. Report only source locations
            # from the bounded set of files shipped on the read-only media.
            locations = re.findall(r'File "([^"\n]+)", line ([1-9][0-9]{0,4}),',
                                   (error.stderr or b"")[-8192:].decode(errors="replace"))
            frames = [f"{Path(path).name}:{line}" for path, line in locations
                      if Path(path).parent == MEDIA and Path(path).name in SOURCES]
            if frames:
                raise AssertionError(f"{name} failed at {frames[-1]} (exit {error.returncode})") from None
            raise

    def start(self):
        with (self.root / "qemu.log").open("xb") as log:
            self.proc = subprocess.Popen(self.qemu, stdin=subprocess.DEVNULL, stdout=log, stderr=log)

    def ready(self):
        end = time.monotonic() + 240
        while time.monotonic() < end:
            assert self.proc.poll() is None, f"{self.role} QEMU exited during boot"
            try:
                result = self.ssh("test", "-f", "/run/gh-multinode-ready", timeout=10, check=False)
                if result.returncode == 0:
                    return
            except subprocess.TimeoutExpired:
                pass
            time.sleep(2)
        raise AssertionError(f"{self.role} did not boot with pinned SSH and the read-only ISO")

    def stop(self):
        if self.proc is None:
            return {"started": False}
        sent = False
        if self.proc.poll() is None:
            try:
                sent = self.ssh("sudo", "-n", "systemctl", "poweroff", "--no-block", timeout=12, check=False).returncode == 0
            except (OSError, subprocess.SubprocessError):
                pass
            try:
                self.proc.wait(timeout=65 if sent else 3)
            except subprocess.TimeoutExpired:
                self.proc.terminate()
                try:
                    self.proc.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
                    self.proc.wait(timeout=8)
        return {"started": True, "clean_poweroff": sent and self.proc.returncode == 0,
                "exit_status": self.proc.returncode, "reaped": self.proc.poll() is not None}

    def receipt(self, stage):
        assert self.proc is not None and self.proc.poll() is not None, "refusing to open a live guest disk"
        result = subprocess.run(["virt-cat", "-a", self.disk, RECEIPT.format(stage)], capture_output=True,
                                timeout=110, env={**os.environ, "LIBGUESTFS_BACKEND": "direct"})
        return result.stdout if result.returncode == 0 else b""


def verify_receipts(identity, receipts):
    raw = {stage: json.loads(content) for stage, content in receipts.items() if content}
    assert set(raw) == set(STAGES), "guest disk receipts are incomplete"
    for stage, row in raw.items():
        assert row["result"] == "passed", f"{stage} guest receipt failed"
        assert all(row.get(k) == v for k, v in identity.items()), f"{stage} receipt has wrong input or run identity"
    assert raw["seed"]["stage"] == "seed_ready" and raw["join"]["stage"] == "agent_started"
    assert raw["seed"]["role"] == "target" and raw["join"]["role"] == "peer"
    assert all(row["cold_and_offline"] and row["private_gateway"] == GATEWAY for row in (raw["seed"], raw["join"]))
    assert raw["seed"]["cluster_uid"] == raw["contract"]["cluster_uid"]
    UUID(raw["seed"]["cluster_uid"])
    guest = raw["contract"]
    assert guest["stage"] == "complete" and guest["scope"] == "guest" and guest["fixture_teardown"] == "awaiting_owner_receipt"
    assert all((guest["nodes"][role]["name"], guest["nodes"][role]["address"]) == spec[:2] for role, spec in NODES.items())
    target, peer = [guest["nodes"][role] for role in ("target", "peer")]
    assert UUID(target["node_uid"]) != UUID(peer["node_uid"])
    joined = guest["agent_join"]
    assert joined["node_uid"] == peer["node_uid"] and joined["token_revoked"] is True
    assert joined["request"] == raw["seed"]["join_request"] and re.fullmatch(r"[0-9a-f]{32}", joined["request"])
    assert re.fullmatch(r"[a-z0-9]{6}", joined["token_id"])
    assert joined["restart"]["before_pid"] > 0 and joined["restart"]["after_pid"] > 0
    assert joined["restart"]["before_pid"] != joined["restart"]["after_pid"]
    maintenance = guest["agent_maintenance"]
    assert maintenance["node_uid"] == peer["node_uid"] and maintenance["pdb_refused"] is True
    assert maintenance["eviction_after_pdb_change"] is True and maintenance["scheduling_resumed"] is True
    UUID(maintenance["original_pod_uid"])
    UUID(maintenance["namespace_uid"])
    work, refusal, prior = (guest[k] for k in ("workload", "wrong_target", "peer_before"))
    placement = work["placement"]
    assert work["workload"] == "passed" and work["cleanup"] == "complete" and work["cri_states"][-1] == "absent"
    assert placement["cri_runtime"] == "io.containerd.runsc.v1" and placement["cri_state"] == "SANDBOX_READY"
    assert placement["node_uid"] == target["node_uid"] and UUID(placement["pod_uid"]) == UUID(work["pod_uid"])
    assert UUID(work["installation"]) != UUID(raw["seed"]["seed_installation"])
    assert refusal["node"] == peer["name"] and refusal["reason"] == "not-the-local-node"
    assert refusal["before_confirmation"] is True and refusal["installation_surface_unchanged"] is True
    assert prior == guest["peer_after"] and prior["container_id"] and re.fullmatch(r"[0-9a-f]{64}", prior["marker_sha256"])
    assert len(guest["trial_retired"]["removed_uids"]) == 3


def owner_run(args, identity, report, *, timings=None):
    if timings is None:
        timings = {}

    def elapsed(start):
        return round((time.perf_counter() - start) * 1000, 3)

    guest_receipts, guests = {}, {}
    root = Path(tempfile.mkdtemp(prefix="gh-multinode-"))
    try:
        assert "," not in str(root) and "," not in str(args.image.absolute()), "QEMU backing paths cannot contain commas"
        report["stage"] = "prepare_media"
        media = payload(args, root, identity)
        orig = json.loads(cmd("qemu-img", "info", "--output=json", args.image.resolve(), capture_output=True).stdout)
        assert orig["format"] in {"raw", "qcow2"} and "backing-filename" not in orig
        controller = root / "controller"
        public = key(controller)
        guests = {role: Guest(role, root, args, identity, orig["format"], media, controller, public) for role in NODES}
        report["stage"] = "private_network"
        try:
            with private_network(report):
                try:
                    report["stage"] = "boot_pair"
                    for guest in guests.values():
                        guest.start()
                    for guest in guests.values():
                        guest.ready()
                    report["stage"] = "seed_target"
                    machine = guests["peer"].step("identity", timeout=25).stdout.strip()
                    assert re.fullmatch(rb"[0-9a-f]{32}", machine)
                    guests["target"].step("seed", data=machine, timeout=1380)
                    report["stage"] = "join_peer"
                    joining = time.perf_counter()
                    bundle = guests["target"].step("token", timeout=90).stdout
                    request = json.loads(bundle)["request"]
                    assert re.fullmatch(r"[0-9a-f]{32}", request)
                    guests["peer"].step("join", data=bundle, timeout=600)
                    del bundle
                    report["stage"] = "confirm_join"
                    confirmation = json.loads(guests["target"].step("confirm", data=request.encode(), timeout=360).stdout)
                    assert confirmation["request"] == request
                    timings["peer_join_ms"] = elapsed(joining)
                    report["stage"] = "restart_joined_peer"
                    restart_started = time.perf_counter()
                    restart = json.loads(guests["peer"].step("restart", timeout=150).stdout)
                    timings["peer_restart_ms"] = elapsed(restart_started)
                    confirmation["restart"] = restart
                    report["stage"] = "verify_node_maintenance"
                    maintenance = time.perf_counter()
                    confirmation["maintenance"] = json.loads(
                        guests["target"].step("maintenance", data=request.encode(), timeout=900).stdout)
                    timings["maintenance_ms"] = elapsed(maintenance)
                    report["stage"] = "run_multinode_contract"
                    result = guests["target"].step("contract", data=json.dumps(confirmation).encode(), timeout=3550)
                    target_times = json.loads(result.stdout)
                    assert set(target_times) == {"target_create_ms", "target_reinstall_ms", "target_command_ms",
                                                "target_cleanup_ms"}
                    timings.update(target_times)
                    report["stage"] = "retire_managed_peer"
                    retirement_started = time.perf_counter()
                    challenge = guests["target"].step("retire-prepare", data=request.encode(), timeout=480).stdout
                    report["stage"] = "stop_managed_peer"
                    receipt = guests["peer"].step("retire-local", data=challenge, timeout=420).stdout
                    del challenge
                    report["stage"] = "verify_peer_retirement"
                    retirement = json.loads(guests["target"].step("retire-confirm", data=receipt, timeout=180).stdout)
                    del receipt
                    assert retirement["node_uid"] == confirmation["node_uid"]
                    assert all(retirement[key] is True for key in ("node_absent", "agent_stopped", "control_node_ready",
                                                                   "seed_installation_preserved"))
                    report["agent_retirement"] = retirement
                    timings["peer_retire_ms"] = elapsed(retirement_started)
                finally:
                    for role, guest in reversed(guests.items()):
                        try:
                            report["guests"][role] = guest.stop()
                        except (OSError, subprocess.SubprocessError) as error:
                            report["guests"][role] = {"reaped": False, "cleanup_error": type(error).__name__}
        finally:
            for stage, role in STAGES.items():
                guest = guests[role]
                if guest.proc is not None and guest.proc.poll() is not None:
                    try:
                        guest_receipts[stage] = guest.receipt(stage)
                    except (OSError, subprocess.SubprocessError) as error:
                        report["receipt_errors"][stage] = type(error).__name__
            # Keep available child receipts even when the earlier action failed.
            for stage, content in guest_receipts.items():
                if content:
                    with args.output.with_suffix(f".{stage}.json").open("xb") as file:
                        file.write(content)
                    report["guest_sha256"][stage] = hashlib.sha256(content).hexdigest()
    finally:
        # If an owned QEMU process did not exit, preserve its disks for the runner owner.
        if all(guest.proc is None or guest.proc.poll() is not None for guest in guests.values()):
            shutil.rmtree(root)
        report["scratch_absent"] = not os.path.lexists(root)
    report["stage"] = "verify_receipts"
    return guest_receipts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("image", "entry", "release", "dependencies", "output"):
        parser.add_argument("--" + name, required=True, type=Path)
    for name in ("image", "entry", "release", "dependency"):
        parser.add_argument("--" + name + "-sha256", required=True)
    parser.add_argument("--dependency-name", required=True)
    args = parser.parse_args()
    assert __debug__ and sys.platform == "linux" and os.geteuid() == 0
    assert os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("GH_TEST_RUNNER") == "github-hosted"
    assert Path("/dev/kvm").is_char_device() and Path("/dev/net/tun").is_char_device()
    assert re.fullmatch(r"goldenhoop-deps-ubuntu-24\.04-amd64-k3s-[0-9a-z.-]+\.tar\.gz", args.dependency_name)
    checked_inputs(args)
    assert not any(os.path.lexists(args.output.with_suffix(f".{stage}.json")) for stage in STAGES)
    keys = {"source_commit": os.environ["GITHUB_SHA"], "run_id": os.environ["GITHUB_RUN_ID"],
            "run_attempt": int(os.environ["GITHUB_RUN_ATTEMPT"])}
    assert re.fullmatch("[a-f0-9]{40}", keys["source_commit"]) and keys["run_id"].isdigit() and keys["run_attempt"] > 0
    identity = {**keys, "fixture_id": uuid4().hex,
                **{key: getattr(args, key) for key in ("image_sha256", "entry_sha256", "release_sha256",
                   "dependency_sha256", "dependency_name")}}
    for variable, label, pattern in (
        ("GH_MULTINODE_ASSETS_ARTIFACT", "assets_artifact_id", r"[1-9][0-9]*"),
        ("GH_MULTINODE_PACK_ARTIFACT", "pack_artifact_id", r"[1-9][0-9]*"),
        ("GH_MULTINODE_ASSETS_ZIP_SHA256", "assets_zip_sha256", r"[a-f0-9]{64}"),
        ("GH_MULTINODE_PACK_ZIP_SHA256", "pack_zip_sha256", r"[a-f0-9]{64}"),
    ):
        value = os.environ[variable]
        assert re.fullmatch(pattern, value)
        identity[label] = value
    report = {**identity, "result": "failed", "mode": "multinode", "guests": {}, "receipt_errors": {},
              "guest_sha256": {}, "scratch_absent": False}
    os.umask(0o077)
    try:
        timings = {}
        receipts = owner_run(args, identity, report, timings=timings)
        verify_receipts(identity, receipts)
        assert report["scratch_absent"] and report["network_resources_absent"] and report["runner_network_restored"]
        assert set(report["guests"]) == set(NODES) and all(
            row["reaped"] and row["clean_poweroff"] for row in report["guests"].values())
        assert report["agent_retirement"]["node_absent"] and report["agent_retirement"]["agent_stopped"]
        report.update(result="passed", stage="complete")
    except AssertionError as failure:
        report["failure"] = str(failure)[:250]
        raise
    except Exception as failure:
        report["failure_type"] = type(failure).__name__
        raise
    finally:
        with args.output.open("x", encoding="utf-8") as file:
            json.dump(report, file, indent=2)
            file.write("\n")
    from acceptance_metrics import publish
    publish("multinode", [timings], args.output)


if __name__ == "__main__":
    main()
