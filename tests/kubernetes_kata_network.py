"""Network checks for the disposable Kata RuntimeClass fixture."""

from base64 import b64encode
from ipaddress import IPv4Address, IPv4Network
import json
import re
from uuid import uuid4


CNI_DIR = "/etc/cni/goldenhoop-kata-detached"
CNI_NAME = "goldenhoop-kata-detached"
CNI_IPAM = "/var/lib/cni/goldenhoop-kata-detached"
CNI_PLUGIN = "/opt/cni/bin/dummy"
SUBNET = IPv4Network("198.18.13.0/24")
FIXTURE_MAP = "goldenhoop-kata-net-probe"
PROBE = "/probe/net-probe"


def install_dummy(cluster, copy_to_node, dummy, probe, namespace, config):
    assert config["cniVersion"] == "1.0.0" and config["name"] == CNI_NAME
    (plugin,) = config["plugins"]
    assert plugin["type"] == "dummy"
    assert plugin["ipam"] == {"type": "host-local", "subnet": str(SUBNET), "dataDir": CNI_IPAM}
    assert cluster.node("sh", "-ec", 'if test -e "$1"; then printf present; fi', "check", CNI_PLUGIN) == ""
    copy_to_node(dummy, CNI_PLUGIN)
    cluster.node("chmod", "0755", CNI_PLUGIN)
    data = probe.read_bytes()
    assert 0 < len(data) < 1024 * 1024
    cluster.create({
        "apiVersion": "v1", "kind": "ConfigMap",
        "metadata": {"name": FIXTURE_MAP, "namespace": namespace}, "immutable": True,
        "binaryData": {"net-probe": b64encode(data).decode("ascii")},
    })
    cluster.node("install", "-d", "-m", "0755", CNI_DIR)
    cluster.node(
        "sh", "-ec", 'umask 022; cat > "$1"', "cni", f"{CNI_DIR}/10-detached.conflist",
        stdin=json.dumps(config),
    )


def net_pod(pod, marker, isolated):
    spec = pod["spec"]
    if not isolated:
        spec.pop("runtimeClassName")
    spec["volumes"] = [{"name": "probe", "configMap": {"name": FIXTURE_MAP, "defaultMode": 0o555}}]
    container = spec["containers"][0]
    container["volumeMounts"] = [{"name": "probe", "mountPath": "/probe", "readOnly": True}]
    container["command"] = [PROBE, "listen", marker]
    # A Kata probe is via CRI exec because no NIC exists in the VM.
    container["readinessProbe"] = {
        "exec": {"command": [PROBE, "ready", marker]}, "periodSeconds": 1, "timeoutSeconds": 3,
    }
    return pod


def verify_boundary(cluster, namespace, name, sandbox, evidence, control_a, control_b, marker):
    node, kubectl = cluster.node, cluster.kubectl

    def exec_probe(pod, *args):
        return kubectl("-n", namespace, "exec", pod, "--", PROBE, *args)

    def pod_ip(pod):
        ip = kubectl("-n", namespace, "get", "pod", pod, "-o", "jsonpath={.status.podIP}")
        return IPv4Address(ip)

    normal_name, normal_marker = control_a
    peer_name, _ = control_b
    normal_ip, peer_ip, isolated_ip = (pod_ip(p) for p in (normal_name, peer_name, name))
    assert ordinary_ips(normal_ip, peer_ip) and isolated_ip in SUBNET

    status = json.loads(node("crictl", "inspectp", sandbox))
    (netns,) = [
        entry["path"] for entry in status["info"]["runtimeSpec"]["linux"]["namespaces"]
        if entry["type"] == "network"
    ]
    assert re.fullmatch(r"/(?:var/)?run/netns/cni-[0-9a-f-]+", netns), netns
    command = ("nsenter", f"--net={netns}", "--", "ip")
    host_links = json.loads(node(*command, "-details", "-json", "link", "show"))
    assert {link["ifname"] for link in host_links} == {"lo", "eth0"}, host_links
    (dummy,) = [link for link in host_links if link["ifname"] == "eth0"]
    assert dummy["linkinfo"]["info_kind"] == "dummy" and "link_index" not in dummy, dummy
    (addresses,) = json.loads(node(*command, "-json", "-4", "addr", "show", "dev", "eth0"))
    assert [a["local"] for a in addresses["addr_info"]] == [str(isolated_ip)]

    args = set(node(
        "sh", "-ec", 'tr "\\000" "\\n" < "/proc/$1/cmdline"', "cmdline", str(evidence["qemuPid"]),
    ).splitlines())
    assert {"-nodefaults", "-no-user-config"} <= args
    assert not ({"-net", "-netdev", "-nic"} & args)
    assert not any(arg.startswith(("virtio-net", "vhost-net")) for arg in args)
    assert exec_probe(name, "interfaces").splitlines() == ["lo"]
    assert exec_probe(peer_name, "dial", str(normal_ip), normal_marker) == "connected"
    assert exec_probe(name, "dial", "127.0.0.1", marker) == "connected"
    assert exec_probe(name, "dial", str(normal_ip), normal_marker) == "blocked"
    assert exec_probe(peer_name, "dial", str(isolated_ip), marker) == "blocked"

    ipam = f"{CNI_IPAM}/{CNI_NAME}/{isolated_ip}"
    node("test", "-e", ipam)
    return {
        "cniDummyAddress": str(isolated_ip), "guestInterfaces": ["lo"],
        "qemuNetdevAbsent": True, "routedPeersConnected": True, "guestLoopbackConnected": True,
        "guestToRoutedPeerBlocked": True, "routedPeerToGuestBlocked": True,
    }, netns, ipam


def ordinary_ips(a, b):
    return a not in SUBNET and b not in SUBNET and a != b and not (a.is_loopback or b.is_loopback)


def new_markers():
    return tuple(uuid4().hex for _ in range(3))
