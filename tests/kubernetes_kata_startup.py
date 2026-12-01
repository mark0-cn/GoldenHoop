"""Package the actual guard for an isolated, disposable Kata node."""

import copy
import hashlib
import io
import json
import tarfile


GUARD = "goldenhoop-kata-start-guard"
GUARD_COMMAND = "/goldenhoop-kube-guard"
REPOSITORY = "localhost/goldenhoop/kata-start-guard"
MEDIA_PREFIX = "application/vnd.oci"


def content_json(value):
    return json.dumps(value, separators=(",", ":"), sort_keys=True).encode("utf-8")


def put(archive, path, data, mode=0o644):
    entry = tarfile.TarInfo(path)
    entry.size, entry.mode = len(data), mode
    archive.addfile(entry, io.BytesIO(data))


def import_guard(cluster, copy_to_node, guard):
    binary = guard.read_bytes()
    assert 0 < len(binary) < 1024 * 1024
    return import_oci(cluster, copy_to_node, "startup", REPOSITORY, "65532:65532",
                      [GUARD_COMMAND], {GUARD_COMMAND: binary})


def import_agent(cluster, copy_to_node, agent, probe):
    executable = "/usr/local/bin/goldenhoop-agent"
    binary, helper = agent.read_bytes(), probe.read_bytes()
    assert 0 < len(binary) < 24 * 1024 * 1024 and 0 < len(helper) < 1024 * 1024
    return import_oci(cluster, copy_to_node, "agent", "localhost/goldenhoop/kata-fixture-agent",
                      "0:0", [executable, "serve"], {
                          executable: binary, "/usr/local/bin/kata-fixture-probe": helper,
                      }, directories=("workspace", "run/goldenhoop", "tmp"))


def import_oci(cluster, copy_to_node, name, repository, user, entrypoint, programs, directories=()):
    # No container registry, package downloads or credentials are needed by the guest.
    layer_data = io.BytesIO()
    with tarfile.open(fileobj=layer_data, mode="w") as layer:
        for directory in directories:
            entry = tarfile.TarInfo(directory)
            entry.type, entry.mode = tarfile.DIRTYPE, 0o755
            layer.addfile(entry)
        for path, data in programs.items():
            put(layer, path.removeprefix("/"), data, mode=0o755)

    path = cluster.scratch / f"{name}.oci.tar"
    tag = f"{repository}:fixture"
    with tarfile.open(path, mode="w") as archive:
        def blob(data, media):
            checksum = hashlib.sha256(data).hexdigest()
            put(archive, f"blobs/sha256/{checksum}", data)
            return {"mediaType": f"{MEDIA_PREFIX}.{media}", "size": len(data), "digest": f"sha256:{checksum}"}

        layer = blob(layer_data.getvalue(), "image.layer.v1.tar")
        config = blob(content_json({
            "architecture": "amd64", "os": "linux",
            "config": {"User": user, "Entrypoint": entrypoint},
            "rootfs": {"type": "layers", "diff_ids": [layer["digest"]]},
        }), "image.config.v1+json")
        manifest = blob(content_json({
            "schemaVersion": 2, "mediaType": f"{MEDIA_PREFIX}.image.manifest.v1+json",
            "config": config, "layers": [layer],
        }), "image.manifest.v1+json")
        put(archive, "oci-layout", content_json({"imageLayoutVersion": "1.0.0"}))
        put(archive, "index.json", content_json({
            "schemaVersion": 2, "mediaType": f"{MEDIA_PREFIX}.image.index.v1+json",
            "manifests": [{
                **manifest, "platform": {"architecture": "amd64", "os": "linux"},
                "annotations": {"org.opencontainers.image.ref.name": tag, "io.containerd.image.name": tag},
            }],
        }))

    # Docker's archive copy does not write into the running node's /run tmpfs.
    inside = f"/root/goldenhoop-kata-{name}.oci.tar"
    cluster.node("test", "!", "-e", inside)
    copy_to_node(path, inside)
    cluster.node("ctr", "-n", "k8s.io", "images", "import", "--digests", inside)
    image = f'{repository}@{manifest["digest"]}'
    refs = cluster.node("ctr", "-n", "k8s.io", "images", "ls", "-q").splitlines()
    if image not in refs:
        assert tag in refs, refs
        cluster.node("ctr", "-n", "k8s.io", "images", "tag", tag, image)
    status = json.loads(cluster.node("crictl", "inspecti", image))["status"]
    assert status["id"] == config["digest"], status
    cluster.node("rm", "--", inside)
    path.unlink()
    return image


def guard_pod(pod, image):
    spec = pod["spec"]
    spec["initContainers"] = [{
        "name": GUARD, "image": image, "imagePullPolicy": "Never",
        "command": [GUARD_COMMAND], "args": ["kata-hold"],
        "securityContext": copy.deepcopy(spec["containers"][0]["securityContext"]),
    }]
    return pod
