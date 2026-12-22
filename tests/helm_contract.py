"""Offline validation of both HA and single-replica deployments using Helm 3."""
import json
from pathlib import Path
import subprocess
import sys

import yaml


ROOT = Path(__file__).resolve().parents[1]
CHART = ROOT / "packaging/helm/goldenhoop"
IMAGES = ["--set-string", "image=registry.example/control@sha256:" + "1" * 64,
          "--set-string", "proxyImage=registry.example/proxy@sha256:" + "2" * 64]


def render(*options, valid=True):
    result = subprocess.run(["helm", "template", "trial", str(CHART), "--namespace", "control",
                             *IMAGES, *options], capture_output=True, timeout=30)
    if not valid:
        assert result.returncode != 0, "chart accepted invalid values"
        return {}
    result.check_returncode()
    return {(doc["kind"], doc["metadata"]["name"]): doc for doc in yaml.safe_load_all(result.stdout) if doc}


def main():
    subprocess.run(["helm", "lint", "--strict", str(CHART), *IMAGES], check=True, timeout=30)
    ha = render("--set-string", "traceEndpoint=https://otel.example/v1/traces")
    deployment = ha["Deployment", "trial-gh"]["spec"]
    pdb = ha["PodDisruptionBudget", "trial-gh"]["spec"]
    assert deployment["replicas"] == 2 and deployment["strategy"]["rollingUpdate"]["maxUnavailable"] == 0
    assert pdb["selector"] == deployment["selector"] and pdb["maxUnavailable"] == 1
    pod = deployment["template"]["spec"]
    assert not pod["automountServiceAccountToken"]
    containers = {entry["name"]: entry for entry in pod["containers"]}
    assert ha["ClusterRole", "control-trial-gh-observer"]["rules"] == [
        {"apiGroups":[""], "resources":["nodes"], "verbs":["list"]}]
    assert not any(volume["name"] == "observer" for volume in containers["gateway"]["volumeMounts"])
    assert containers["api"]["readinessProbe"]["httpGet"] == {"scheme": "HTTPS", "port": 9443, "path": "/livez"}
    assert "standby-verified" in containers["worker"]["readinessProbe"]["exec"]["command"][-1]
    assert "--standby" in containers["worker"]["args"]
    for role in ("api", "worker"):
        assert any(e["name"] == "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT" for e in containers[role]["env"])
        assert any(e["name"] == "GOLDENHOOP_NODE_OBSERVER_DIR" for e in containers[role]["env"])
        assert {"name":"observer","mountPath":"/observer","readOnly":True} in containers[role]["volumeMounts"]
    assert containers["gateway"]["readinessProbe"]["httpGet"]["path"] == "/console/"
    assert "verify required" in ha["ConfigMap", "trial-gh-gateway"]["data"]["haproxy.cfg"]
    single = render("--set", "replicas=1,observeNodes=false")
    assert not {kind for kind, _ in single} & {"PodDisruptionBudget", "ClusterRole", "ClusterRoleBinding"}
    assert "OTEL_EXPORTER" not in json.dumps(single["Deployment", "trial-gh"])
    assert "GOLDENHOOP_NODE_OBSERVER_DIR" not in json.dumps(single["Deployment", "trial-gh"])
    assert "/observer" not in json.dumps(single["Deployment", "trial-gh"])
    for invalid in ("replicas=0", "replicas=9", "image=control:latest", "proxyImage=proxy:latest"):
        render("--set-string", invalid, valid=False)
    shared = [
        "--set-string", "shared.nodeName=kvm-test,shared.operatorSecret=operator",
        "--set-string", "shared.nodeUID=bb6311a2-cc6b-420c-a6d7-4ae05e623a78",
        "--set-string", "shared.nodeAddress=10.1.2.3,shared.nodeTLSName=desktop.example.internal",
        "--set-string", "shared.postgresService=postgres.data.svc,shared.s3Service=objects.data.svc",
        "--set-string", "shared.desktopImage=sha256:" + "a" * 64,
        "--set-string", "shared.build=" + "b" * 40,
        "--set", "shared.enabled=true",
    ]
    # A second replica must not resume the same local image transactions.
    render(*shared, valid=False)
    shared += ["--set", "replicas=1"]
    for invalid in ("shared.nodeAddress=10.1.2.999", "shared.nodeAddress=1.2.3.4",
                    "shared.nodeTLSName=invalid:9999", "shared.desktopImage=latest",
                    "shared.operatorSecret=", "shared.s3Service=evil.invalid inject",
                    "shared.registryClaim=../external", "shared.operatorSecret=goldenhoop-api",
                    "shared.nodeTLSName=postgres.data.svc", "shared.nodeName=node..invalid"):
        render(*shared, "--set-string", invalid, valid=False)
    for enable_qemu in (False, True):
        opts = ["--set-string", "shared.registryClaim=registry"] if enable_qemu else []
        objects = render(*shared, *opts)
        assert ("Service", "trial-gh-peer") not in objects
        assert objects["Service", "trial-gh"]["spec"]["type"] == "ClusterIP"
        spec = objects["Deployment", "trial-gh"]["spec"]
        assert spec["strategy"] == {"type": "Recreate"} and spec["replicas"] == 1
        pod = spec["template"]["spec"]
        assert not pod.get("hostNetwork") and all("hostPath" not in v for v in pod["volumes"])
        containers = {v["name"]: v for v in pod["containers"]}
        api = containers["api"]["args"]
        assert "--disable-desktop" not in api and "--control-config" in api
        assert api[api.index("--desktop-rpc-port")+1] == "17894"
        assert "--shared-worker" in containers["worker"]["args"]
        for name in ("worker", "api"):
            c = containers[name]
            assert ("GOLDENHOOP_QEMU_CONFIG" in str(c)) == enable_qemu
            assert any(m["name"] == "registry" for m in c["volumeMounts"]) == enable_qemu
        gateway = objects["ConfigMap", "trial-gh-gateway"]["data"]["haproxy.cfg"]
        assert "bind :8443 ssl" in gateway and gateway.count("verify required") == 4
        assert "bind 127.0.0.1:17894" in gateway and "verifyhost desktop.example.internal" in gateway
        assert all(v["name"] not in ("registry", "worker-config", "api-config")
                   for v in containers["gateway"]["volumeMounts"])
        op = objects["Deployment", "trial-gh-operator"]["spec"]["template"]["spec"]
        assert op["automountServiceAccountToken"] is False
        assert [v["secret"]["secretName"] for v in op["volumes"]] == ["operator"]
    option = ["--set", "shared.diskCopy.enabled=true", "--set-string",
              "shared.diskCopy.namespace=trial-vms,shared.diskCopy.providerAccount=vm-provider,shared.diskCopy.installation=eb6311a2-cc6b-420c-a6d7-4ae05e623a78"]
    render(*shared, *option, valid=False)
    option += ["--set-string", "shared.registryClaim=registry"]
    for bad in ("shared.diskCopy.namespace=control", "shared.diskCopy.providerAccount=default",
                "shared.diskCopy.installation=bad", "shared.diskCopy.namespace=kube-system"):
        render(*shared, *option, "--set-string", bad, valid=False)
    enabled = render(*shared, *option)
    policy = "goldenhoop-copy-eb6311a2cc6b420ca6d74ae05e623a78"
    assert enabled[("ValidatingAdmissionPolicy", policy)]["spec"]["failurePolicy"] == "Fail"
    assert enabled[("ValidatingAdmissionPolicyBinding", policy)]["spec"]["validationActions"] == ["Deny"]
    assert enabled[("ServiceAccount", "gh-system-copy")]["automountServiceAccountToken"] is False
    assert enabled[("NetworkPolicy", "gh-system-copy")]["spec"]["egress"] == []
    assert enabled[("Role", "gh-system-copy")]["rules"] == [
        {"apiGroups":[""], "resources":["pods"], "verbs":["create","get","delete"]}]
    assert enabled[("RoleBinding", "gh-system-copy")]["subjects"][0]["name"] == "vm-provider"
    for container in enabled[("Deployment", "trial-gh")]["spec"]["template"]["spec"]["containers"]:
        helpers = [e["value"] for e in container.get("env",[]) if e["name"] == "GOLDENHOOP_QEMU_COPY_IMAGE"]
        assert helpers == ([container["image"]] if container["name"] in ("api", "worker") else [])
    tools = ["--set", "shared.desktopTools.enabled=true,shared.desktopTools.snapshotMemoryMiB=4096"]
    render(*shared, *tools, valid=False)
    with_registry = [*shared, "--set-string", "shared.registryClaim=registry"]
    for bad in ("-1", "invalid", "0.5"):
        render(*with_registry, *tools, "--set-string", "shared.desktopTools.uploadMiB="+bad, valid=False)
    instance = render(*with_registry, *tools)
    before = render(*with_registry)
    changed = ("Deployment", "trial-gh")
    pod = instance[changed]["spec"]["template"]["spec"]
    api = next(c for c in pod["containers"] if c["name"] == "api")
    name = "GOLDENHOOP_DESKTOP_TOOLS"
    assert [e["value"] for e in api["env"] if e["name"] == name] == ["kvm-test:4096:256"]
    api["env"] = [e for e in api["env"] if e["name"] != name]
    assert instance == before, "desktop tools must not change mounts, privileges or RBAC"
    lifecycle=["--set","shared.desktopTools.screenshots=true,shared.desktopTools.pauseControl=true"]
    render(*shared,*option,*lifecycle,valid=False)
    render(*with_registry,*tools,*lifecycle,valid=False)
    limited=render(*shared,*option,*tools,*lifecycle)
    actions="trial-gh-desktop-actions"
    assert limited[("Role",actions)]["rules"]==[
        {"apiGroups":["subresources.kubevirt.io"],"resources":["virtualmachineinstances/vnc/screenshot"],"verbs":["get"]},
        {"apiGroups":["subresources.kubevirt.io"],"resources":["virtualmachineinstances/pause","virtualmachineinstances/unpause"],"verbs":["update"]}]
    assert limited[("RoleBinding",actions)]["subjects"]==[{"kind":"ServiceAccount","namespace":"trial-vms","name":"vm-provider"}]
    capture=render(*shared,*option,*tools,"--set","shared.desktopTools.screenshots=true")
    assert capture[("Role",actions)]["rules"]==limited[("Role",actions)]["rules"][:1]
    disks=["--set","shared.desktopTools.privateDisks=true"]
    render(*shared,*option,*tools,*disks,valid=False)
    windows=render(*shared,*option,*tools,*lifecycle,*disks)
    assert windows[("Role",actions)]==limited[("Role",actions)]
    for c in windows[changed]["spec"]["template"]["spec"]["containers"]:
        flags={v["name"]:v.get("value") for v in c.get("env",[]) if v["name"].startswith("GOLDENHOOP_")}
        assert ("GOLDENHOOP_WINDOWS_LAYERS" in flags)==(c["name"] in ("api","worker"))
        if "GOLDENHOOP_WINDOWS_LAYERS" in flags:
            assert flags["GOLDENHOOP_DESKTOP_BOOT"]=="1" and flags["GOLDENHOOP_DESKTOP_TOOLS"]=="kvm-test:4096:256"
    alternate = render(*shared, "--set-string", "shared.nodeAddress=10.1.2.4")
    checksum = "checksum/gateway"
    assert alternate["Deployment", "trial-gh"]["spec"]["template"]["metadata"]["annotations"][checksum] != (
        spec["template"]["metadata"]["annotations"][checksum])
    subprocess.run([sys.executable, "-B", str(ROOT / "tests/helm_shared_tools.py")], check=True, timeout=30)
    monitoring = ROOT / "packaging/monitoring"
    alerts = yaml.safe_load((monitoring / "alerts.yaml").read_text())
    rules = alerts["groups"][0]["rules"]
    assert len({rule["alert"] for rule in rules}) == len(rules)
    dashboard = json.loads((monitoring / "grafana.json").read_text())
    assert all(panel["targets"] and all(target["expr"] for target in panel["targets"])
               for panel in dashboard["panels"])
    print("Helm lint, HA, standalone, readiness, rotation inputs and immutable image checks passed")


if __name__ == "__main__":
    main()
