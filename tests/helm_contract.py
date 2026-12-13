"""Offline validation of both HA and single-replica deployments using Helm 3."""
import json
from pathlib import Path
import subprocess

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
