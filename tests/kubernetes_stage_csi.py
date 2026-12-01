"""Install the pinned single-node CSI hostpath fixture, only in the owned stage cluster."""
import json
from pathlib import Path
import re
import tarfile
import tempfile
import time
from hashlib import file_digest, sha256

from artifact_contract import docker


MANIFESTS = {
    "driver.yaml": "464307265464b77189bd4b339774cd2de69589458a62a740028b248f248c7e9a",
    "plugin.yaml": "3a5458f8d81856de6e33f92f4998273c5e4dfbdf24a2b30a266090795e594740",
    "provisioner.yaml": "703cf589dbc799e8495b7a5ed3855d4804876055fae7933a84656d41e47f7507",
}
CSI_IMAGES = {
    "hostpath": ("registry.k8s.io/sig-storage/hostpathplugin:v1.16.1",
                 "sha256:65192845eeac8e24a708f865911776a0d8490ab886e78dad17e80ae1870e7410"),
    "csi-provisioner": ("registry.k8s.io/sig-storage/csi-provisioner:v5.2.0",
                        "sha256:d5e46da8aff7d73d6f00c761dae94472bcda6e78f4f17b3802dc89d44de0111b"),
    "node-driver-registrar": ("registry.k8s.io/sig-storage/csi-node-driver-registrar:v2.13.0",
                              "sha256:d7138bcc3aa5f267403d45ad4292c95397e421ea17a0035888850f424c7de25d"),
}
DRIVER = "hostpath.csi.k8s.io"
NAMESPACE = "gh-fixture-csi"
STATEFULSET = "csi-hostpathplugin"


def manifest_objects(output):
    """kubectl renders multi-document create operands as consecutive JSON values."""
    decoder = json.JSONDecoder()
    items = []
    remaining = output.lstrip()
    while remaining:
        obj, offset = decoder.raw_decode(remaining)
        assert isinstance(obj, dict) and obj.get("kind")
        items.extend(obj["items"] if obj["kind"] == "List" else [obj])
        remaining = remaining[offset:].lstrip()
    assert items
    return items


def prepare(cluster, folder):
    def read(name):
        path = folder / name
        with path.open("rb") as stream:
            assert file_digest(stream, "sha256").hexdigest() == MANIFESTS[name], f"{name} fingerprint differs"
        return manifest_objects(cluster.kubectl("create", "--dry-run=client", "-f", path, "-o", "json"))

    driver, = read("driver.yaml")
    assert driver["kind"] == "CSIDriver" and driver["metadata"]["name"] == DRIVER
    assert "Persistent" in driver["spec"]["volumeLifecycleModes"]
    # The single-node hostpath volumes are published by the kubelet. This
    # fixture runs no external attacher, so make that choice explicit.
    driver["spec"]["attachRequired"] = False
    plugin = read("plugin.yaml")
    app, = [item for item in plugin if item["kind"] == "StatefulSet"]
    assert app["metadata"]["name"] == STATEFULSET and app["spec"]["replicas"] == 1
    pod = app["spec"]["template"]["spec"]
    pod["nodeSelector"] = {"kubernetes.io/hostname": cluster.node}
    backing, = [volume["hostPath"] for volume in pod["volumes"] if volume["name"] == "csi-data-dir"]
    # The original backing path is also inspected independently from the
    # reclaim status by the Rust contract.
    backing.update(path="/var/lib/csi-hostpath-data", type="DirectoryOrCreate")
    wanted = {spec["name"]: spec for spec in pod["containers"] if spec["name"] in CSI_IMAGES}
    assert set(wanted) == set(CSI_IMAGES)
    pod["containers"] = list(wanted.values())
    # The health endpoint belongs to a sidecar outside the fixture's scope.
    assert wanted["hostpath"].pop("livenessProbe")["httpGet"]["path"] == "/healthz"
    args = wanted["csi-provisioner"]["args"]
    assert all("HonorPVReclaimPolicy" not in arg for arg in args)
    args.append("--feature-gates=HonorPVReclaimPolicy=true")
    for name, (tag, _) in CSI_IMAGES.items():
        wanted[name]["image"] = tag
        wanted[name]["imagePullPolicy"] = "Never"

    roles = {"external-provisioner-runner", "external-provisioner-cfg"}
    identity, = [item for item in plugin if item["kind"] == "ServiceAccount"]
    assert identity["metadata"]["name"] == pod["serviceAccountName"]
    bindings = [item for item in plugin if item.get("roleRef", {}).get("name") in roles]
    assert {item["kind"] for item in bindings} == {"ClusterRoleBinding", "RoleBinding"}
    granted = [item for item in read("provisioner.yaml")
               if item["kind"] in ("Role", "ClusterRole") and item["metadata"]["name"] in roles]
    assert {item["metadata"]["name"] for item in granted} == roles
    for obj in [identity, app, *bindings, *granted]:
        if obj["kind"] in ("ServiceAccount", "StatefulSet", "Role", "RoleBinding"):
            obj["metadata"]["namespace"] = NAMESPACE
        for subject in obj.get("subjects", []):
            assert subject["kind"] == "ServiceAccount" and subject["name"] == pod["serviceAccountName"]
            subject["namespace"] = NAMESPACE
    return {"apiVersion": "v1", "kind": "List", "items": [driver, identity, *granted, *bindings, app]}


def install_images(cluster):
    image_observations = {}
    for name, (tag, expected) in CSI_IMAGES.items():
        original, = json.loads(docker("image", "inspect", tag))
        repository_digests = {value.rsplit("@", 1)[-1] for value in original["RepoDigests"] or []}
        assert expected in {original["Id"], *repository_digests}, f"unverified CSI fixture image {tag}"
        # Kind documents targeted platform archives for Docker's containerd image store.
        # Use one archive per image to preserve each tag and prove its actual config in CRI.
        with tempfile.TemporaryDirectory(prefix="csi-image-", dir=cluster.root) as folder:
            path = Path(folder) / f"{name}.tar"
            docker("image", "save", "--platform", "linux/amd64", "--output", str(path), tag)
            with tarfile.open(path, "r:") as archive:
                with archive.extractfile("manifest.json") as file:
                    entry, = json.load(file)
                assert entry["RepoTags"] == [tag], f"CSI archive is missing its exact tag: {tag}"
                assert re.fullmatch(r"(?:blobs/sha256/)?[0-9a-f]{64}(?:\.json)?", entry["Config"])
                with archive.extractfile(entry["Config"]) as file:
                    raw = file.read()
                config = json.loads(raw)
                assert (config["os"], config["architecture"]) == ("linux", "amd64")
                config_id = "sha256:" + sha256(raw).hexdigest()
            cluster.load_image_archive(path)
        assert not path.exists()
        observed = json.loads(cluster.on_node("crictl", "inspecti", tag))["status"]
        assert observed["id"] == config_id and tag in observed["repoTags"], f"CSI image differs on node: {tag}"
        image_observations[tag] = {"expected": expected, "host_image_id": original["Id"],
                                   "archive_config_id": config_id, "node_image_id": observed["id"]}
    return image_observations


def install(cluster, folder):
    assert not cluster.kubectl("get", "csidriver", DRIVER, "--ignore-not-found")
    assert cluster.kubectl("get", "nodes", "-o", "name") == f"node/{cluster.node}"
    manifest = prepare(cluster, folder)
    image_observations = install_images(cluster)
    cluster.kubectl("create", "namespace", NAMESPACE)
    cluster.kubectl("create", "-f", "-", data=json.dumps(manifest).encode())
    cluster.kubectl("-n", NAMESPACE, "rollout", "status", f"statefulset/{STATEFULSET}",
                   "--timeout=95s", timeout=105)
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        registration = json.loads(cluster.kubectl("get", "csinode", cluster.node, "-o", "json"))
        drivers = registration["spec"].get("drivers")
        if drivers is None:
            drivers = []
        assert isinstance(drivers, list), "unexpected CSI node registration shape"
        if any(item["name"] == DRIVER and item["nodeID"] == cluster.node for item in drivers):
            break
        time.sleep(.4)
    else:
        logs = cluster.kubectl("-n", NAMESPACE, "logs", f"statefulset/{STATEFULSET}",
                              "-c", "node-driver-registrar", "--tail=18")
        raise RuntimeError("the original CSI driver did not register on its owned kubelet: " + logs[-2400:])
    original = json.loads(cluster.kubectl("get", "csidriver", DRIVER, "-o", "json"))
    assert original["metadata"]["uid"] and original["spec"]["attachRequired"] is False
    return {"driver": DRIVER, "registered_uid": original["metadata"]["uid"],
            "node_registration": True, "honor_pv_reclaim_policy": True,
            "images": image_observations, "upstream_manifest_sha256": MANIFESTS}
