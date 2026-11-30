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
    # An OCI archive avoids publishing an image or pulling test workloads.
    binary = guard.read_bytes()
    assert 0 < len(binary) < 1024 * 1024
    layer_data = io.BytesIO()
    with tarfile.open(fileobj=layer_data, mode="w") as layer:
        put(layer, GUARD_COMMAND[1:], binary, mode=0o755)

    path = cluster.scratch / "startup-guard.oci.tar"
    tag = f"{REPOSITORY}:fixture"
    with tarfile.open(path, mode="w") as archive:
        def blob(data, media):
            checksum = hashlib.sha256(data).hexdigest()
            put(archive, f"blobs/sha256/{checksum}", data)
            return {"mediaType": f"{MEDIA_PREFIX}.{media}", "size": len(data), "digest": f"sha256:{checksum}"}

        layer = blob(layer_data.getvalue(), "image.layer.v1.tar")
        config = blob(content_json({
            "architecture": "amd64", "os": "linux",
            "config": {"User": "65532:65532", "Entrypoint": [GUARD_COMMAND]},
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
    inside = "/root/goldenhoop-kata-startup.oci.tar"
    cluster.node("test", "!", "-e", inside)
    copy_to_node(path, inside)
    cluster.node("ctr", "-n", "k8s.io", "images", "import", "--digests", inside)
    image = f'{REPOSITORY}@{manifest["digest"]}'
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
