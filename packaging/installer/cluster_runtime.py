"""Verify the local CRI and import the exact agent, guard and storage images."""

import hashlib
import io
import json
from pathlib import Path
import re
import shutil
import tarfile
import tempfile

from bootstrap import ROOT, digest_file, output, require, run, serial


K3S_SOCKET = "/run/k3s/containerd/containerd.sock"
K3S_HOME = ROOT / "k3s"
IMAGE_DIGEST = re.compile(r"sha256:[0-9a-f]{64}")


class Runtime:
    def __init__(self, mode, endpoint):
        self.endpoint = endpoint
        require(Path(endpoint).is_socket(), "指定的本机 containerd CRI socket 不存在。")
        if mode == "k3s" or endpoint == K3S_SOCKET and (K3S_HOME / "crictl").is_file():
            self.ctr = [str(K3S_HOME / "ctr")]
            self.cri = [str(K3S_HOME / "crictl")]
        else:
            k3s = shutil.which("k3s")
            if endpoint == K3S_SOCKET and k3s:
                self.ctr, self.cri = [k3s, "ctr"], [k3s, "crictl"]
            else:
                require(shutil.which("ctr") and shutil.which("crictl"), "已有节点需要本机 ctr 和 crictl。")
                self.ctr, self.cri = ["ctr"], ["crictl"]
        self.ctr += ["--address", endpoint, "--namespace", "k8s.io"]
        self.cri += ["--runtime-endpoint", f"unix://{endpoint}", "--image-endpoint", f"unix://{endpoint}"]

    def check(self):
        info = json.loads(output([*self.cri, "info"]))
        entry = info["config"]["containerd"]["runtimes"].get("runsc-loopback", {})
        require(entry.get("runtimeType") == "io.containerd.runsc.v1", "目标 containerd 未注册 runsc-loopback。")

    def target(self, name):
        rows = output([*self.ctr, "images", "ls"]).splitlines()[1:]
        matches = [fields[2] for row in rows if len(fields := row.split()) >= 3 and fields[0] == name]
        require(len(matches) <= 1 and all(IMAGE_DIGEST.fullmatch(x) for x in matches), "无法读取镜像 manifest 摘要。")
        return matches[0] if matches else None

    def config_digest(self, manifest):
        image = json.loads(output([*self.ctr, "content", "get", manifest]))
        if "manifests" in image:
            match = [x["digest"] for x in image["manifests"] if x.get("platform", {}).get("os") == "linux"
                     and x.get("platform", {}).get("architecture") == "amd64"]
            require(len(match) == 1 and IMAGE_DIGEST.fullmatch(match[0]), "镜像缺少唯一的 Linux x86-64 manifest。")
            image = json.loads(output([*self.ctr, "content", "get", match[0]]))
        return image["config"]["digest"]

    def import_pinned(self, path, tag, config, manifest=None):
        existing = self.target(tag)
        if not existing:
            run([*self.ctr, "images", "import", "--platform", "linux/amd64", str(path)], timeout=210)
        actual = self.target(tag)
        require(actual and (not manifest or actual == manifest) and self.config_digest(actual) == config,
                "containerd 导入的镜像与已验内容不一致。")
        alias = tag.rsplit(":", 1)[0] + "@" + actual
        if not self.target(alias):
            run([*self.ctr, "images", "tag", tag, alias])
        require(self.target(alias) == actual and json.loads(output([*self.cri, "inspecti", alias]))["status"]["id"] == config,
                "CRI 未读到固定摘要引用。")
        return alias

    def import_environments(self, path, images):
        """Only import manifests explicitly authorized by the reviewed plan."""
        if not all(self.target(ref) == ref.partition("@")[2] for ref in images.values()):
            require(path.resolve(strict=True)==path and path.is_file() and path.stat().st_uid==0
                    and not path.stat().st_mode & 0o022, "Unsafe supervised image archive")
            with tarfile.open(path, "r:") as bundle:
                index = json.load(bundle.extractfile("index.json"))
                descriptors = index["manifests"]
                expected = {ref.partition("@")[2] for ref in images.values()}
                require({item["digest"] for item in descriptors} == expected and all(
                    item.get("annotations", {}).get("io.containerd.image.name") in images.values()
                    for item in descriptors), "Unexpected image in supervised archive")
            run([*self.ctr, "images", "import", "--platform", "linux/amd64", str(path)], timeout=900)
        for ref in images.values():
            manifest = ref.partition("@")[2]
            require(self.target(ref) == manifest and
                    json.loads(output([*self.cri, "inspecti", ref]))["status"]["id"] == self.config_digest(manifest),
                    "CRI did not confirm supervised environment image")

    def import_storage(self, path, reference):
        if not self.target(reference):
            run([*self.ctr, "images", "import", "--platform", "linux/amd64", str(path)], timeout=240)
        digest = reference.partition("@")[2]
        require(self.target(reference) == digest and
                json.loads(output([*self.cri, "inspecti", reference]))["status"]["id"] == self.config_digest(digest),
                f"CRI 未读到离线存储镜像 {reference}。")


def guard_oci(binary, tar_path, name):
    def member(tar, path, data, mode=0o644):
        meta = tarfile.TarInfo(path)
        meta.size, meta.mode = len(data), mode
        tar.addfile(meta, io.BytesIO(data))

    layer = io.BytesIO()
    with tarfile.open(fileobj=layer, mode="w", format=tarfile.USTAR_FORMAT) as tar:
        member(tar, "goldenhoop-kube-guard", binary.read_bytes(), 0o555)
    layer = layer.getvalue()

    def descriptor(content, mime):
        return {"size": len(content), "digest": "sha256:" + hashlib.sha256(content).hexdigest(), "mediaType": mime}

    root = "application/vnd.oci.image."
    fs = descriptor(layer, root + "layer.v1.tar")
    config = serial({"architecture": "amd64", "os": "linux", "config": {"Entrypoint": ["/goldenhoop-kube-guard"]},
                     "rootfs": {"type": "layers", "diff_ids": [fs["digest"]]}})
    image = descriptor(config, root + "config.v1+json")
    manifest = serial({"schemaVersion": 2, "mediaType": root + "manifest.v1+json", "config": image, "layers": [fs]})
    index = descriptor(manifest, root + "manifest.v1+json")
    index.update(annotations={"io.containerd.image.name": name, "org.opencontainers.image.ref.name": name})
    with tarfile.open(tar_path, "w", format=tarfile.USTAR_FORMAT) as tar:
        member(tar, "oci-layout", b'{"imageLayoutVersion":"1.0.0"}')
        member(tar, "index.json", serial({"schemaVersion": 2, "manifests": [index]}))
        for content, info in ((layer, fs), (config, image), (manifest, index)):
            member(tar, "blobs/sha256/" + info["digest"].split(":")[1], content)
    return image["digest"], index["digest"]


def use_images(runtime, bundle, assets):
    archive = assets / "goldenhoop-agent-linux-amd64.tar.gz"
    receipt = json.loads((assets / "GOLDENHOOP-DISTRIBUTION.json").read_bytes())
    with tarfile.open(archive, "r:gz") as tar:
        entries = json.load(tar.extractfile("manifest.json"))
    tag, = entries[0]["RepoTags"]
    require(len(entries) == 1 and re.fullmatch(r"goldenhoop-(?:host-install|agent-release)[a-z-]*:[a-z0-9.-]+", tag)
            and IMAGE_DIGEST.fullmatch(receipt["image_id"]), "已验 Agent 归档包含未知标签。")
    agent = runtime.import_pinned(archive, "docker.io/library/" + tag, receipt["image_id"])
    guard_file = bundle / "bin/goldenhoop-kube-guard"
    tag = "docker.io/library/goldenhoop-guard:" + digest_file(guard_file)[:24]
    with tempfile.TemporaryDirectory(dir=ROOT, prefix=".guard-") as temp:
        tar_path = Path(temp) / "guard.oci.tar"
        config, manifest = guard_oci(guard_file, tar_path, tag)
        guard = runtime.import_pinned(tar_path, tag, config, manifest)
    return agent, guard
