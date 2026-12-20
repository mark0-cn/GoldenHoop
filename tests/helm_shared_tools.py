"""Offline contracts for the shared workbench packaging tools. Never contact a cluster."""
from argparse import Namespace
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import tempfile
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1] / "packaging" / "helm"


def script(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / (name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def rejected(call, *args):
    try:
        call(*args)
    except ValueError:
        return
    raise AssertionError("accepted a mismatched deployment input")


def links():
    renderer = script("render_transport")
    args = dict(release="trial", control_namespace="control", data_namespace="data",
                data_instance="gh-data", node_address="10.1.2.3", dns="10.43.0.10",
                cluster_domain="example.internal", proxy_image="registry.test:5000/relay@sha256:" + "c"*64)
    settings = renderer.objects(Namespace(**args))
    assert json.loads(settings["names.json"])["api"] == "trial-gh.control.svc.example.internal"
    host = settings["host.cfg"]
    assert "bind 10.1.2.3:18444 ssl" in host and host.count("verify required") == 4
    assert "bind 127.0.0.1:17893" in host and "init-addr none" in host
    for k in ("postgres", "s3"):
        assert "ca-file /private/storage-ca.crt verify required" in settings[k + ".cfg"]
        patch = json.loads(settings[k + ".patch.json"])["spec"]["template"]["spec"]
        assert set(patch) == {"containers", "volumes"}
        assert patch["containers"][0]["securityContext"]["capabilities"]["drop"] == ["ALL"]
        assert patch["volumes"][0]["secret"]["secretName"] == k + "-private-tls"
    resources = json.loads(settings["transport.json"])["items"]
    assert len(resources) == 4
    for item in resources:
        assert item["metadata"]["namespace"] == "data"
        if item["kind"] == "Service":
            assert item["spec"]["type"] == "ClusterIP"
            continue
        allow, = item["spec"]["ingress"]
        pods, node = allow["from"]
        assert node == {"ipBlock": {"cidr": "10.1.2.3/32"}}
        assert pods["podSelector"]["matchLabels"]["app.kubernetes.io/instance"] == "trial-gh"
        assert pods["namespaceSelector"]["matchLabels"]["kubernetes.io/metadata.name"] == "control"
    for key, bad in (("release", "bad\nbind :80"), ("cluster_domain", "bad..suffix"),
                     ("node_address", "127.0.0.1"), ("dns", "10.1.2.3"), ("dns", "8.8.8.8"),
                     ("proxy_image", "image:latest"), ("control_namespace", "data")):
        rejected(renderer.objects, Namespace(**{**args, key: bad}))


def recipe():
    builder = script("build_shared_images")
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        binary = b"test fixture"
        sha = hashlib.sha256(binary).hexdigest()
        name = "goldenhoop-linux-x86_64-" + sha
        files = sorted(builder.REQUIRED) + [name]
        for file in files:
            (root/file).write_bytes(binary)
            (root/file).chmod(0o600)
        manifest = root/"SHA256SUMS"
        original = "".join(sha + "  " + file + "\n" for file in files)
        manifest.write_text(original)
        assert sorted(builder.reviewed(root)) == sorted(files)
        for wrong in (original + sha + "  ../api-token\n", original + original,
                      original.replace(name, name + ".exe"), original.replace(name, "api-token")):
            manifest.write_text(wrong)
            rejected(builder.reviewed, root)
        manifest.write_text(original)
        (root/name).write_bytes(b"changed")
        rejected(builder.reviewed, root)


def projections():
    projector = script("project_shared")
    args = Namespace(node_name="node", node_address="10.1.2.3", node_uid=str(uuid4()),
                     installation=str(uuid4()), api_server="https://10.1.2.3:6443",
                     service="service", exit_routes="exits", operator_kubeconfig="op")
    installation = args.installation
    service = dict(bind="127.0.0.1:17893", controlConfig="control", firecrackerConfig="fc",
                   desktopPlacement="placement", workerConfig="worker", s3Endpoint="http://127.0.0.1:17900",
                   clusterUid=str(uuid4()), tokenFile="bootstrap", credentialKeyFile="key",
                   metadataUrlFile="db", s3Bucket="fixtures", s3Region="us-test", s3AccessKeyFile="access",
                   s3SecretKeyFile="secret")
    digest = "a"*64
    route = [dict(node="node", certificateSha256=digest, address="127.0.0.1:18443", tlsName="node.private")]
    tls = dict(certificate="crt", key="client", nodeCa="ca")
    inventory = dict(service=service, scope=dict(installationId=installation, namespace="workloads"),
                     worker=dict(scope="scope", isolation="gvisor", journalUrlFile="journal", routes="routes",
                                 readerKubeconfig="reader", writerKubeconfig="writer", **tls),
                     fc=dict(installation_id=installation, image="sha256:"+digest, desktop_rootfs_sha256=digest),
                     control=dict(installation=installation, images={"local-firecracker": "sha256:"+digest}),
                     placement=dict(node="node", scope=dict(installation=installation, namespace="desktops",
                                                            eligibleNodes={"node": args.node_uid})),
                     exits=dict(routes=route, **tls), routes=route)
    for key in ("reader", "writer", "op"):
        inventory[key] = dict(contexts=[{}], users=[dict(user=dict(token=key))],
                              clusters=[dict(cluster={"server": args.api_server, "certificate-authority-data": "ca"})])
    raw = dict(bootstrap=b"1"*64, key=b"x"*32, client=b"client", ca=b"ca", crt=b"crt",
               db=b"postgresql://127.0.0.1:17432/db", journal=b"postgresql://127.0.0.1:17432/journal",
               access=b"access\n", secret=b"secret\n")

    def read(key):
        return raw[key] if key in raw else json.dumps(inventory[key]).encode()

    result = projector.project(args, read)
    api, worker, op, s3 = (result[k] for k in ("api", "worker", "operator", "s3"))
    assert api["credential-key"] == raw["key"] and api["metadata-url"] == worker["metadata-url"]
    assert "api-token" not in worker and "client.key" not in api and "metadata-url" not in op
    assert json.loads(worker["routes.json"])[0]["address"] == "10.1.2.3:18443"
    assert json.loads(op["exit-routes.json"])["routes"] == json.loads(worker["routes.json"])
    assert s3["access-key"] == b"access" and "qemu.json" not in worker
    service["qemuConfig"] = "vm"
    inventory["vm"] = dict(installation=installation, api_server=args.api_server, namespace="vm",
                           object_storage="objects", token_file="vm-token", ca="ca", upload_ca="crt")
    inventory["objects"] = dict(endpoint=service["s3Endpoint"], access_key_file="access", secret_key_file="secret")
    raw["vm-token"] = b"private"
    result = projector.project(args, read)
    assert result["api"]["qemu.json"] == result["worker"]["qemu.json"]
    vm = json.loads(result["api"]["qemu.json"])
    assert vm["root"] == "/registry/data" and vm["upload_ca"] == "/private/upload-ca.crt"
    assert "qemu-token" not in result["operator"]
    for doc, key, value in ((inventory["vm"], "installation", str(uuid4())), (route[0], "node", "other"),
                            (inventory["worker"], "writerKubeconfig", "reader"), (service, "bind", "0.0.0.0:80"),
                            (inventory["fc"], "desktop_rootfs_sha256", "b"*64),
                            (inventory["op"]["users"][0]["user"], "token", "reader")):
        old = doc[key]
        doc[key] = value
        rejected(projector.project, args, read)
        doc[key] = old
    if os.name == "posix":
        with tempfile.TemporaryDirectory() as path:
            base = Path(path).resolve()
            (base/"file").write_bytes(b"fixture")
            (base/"file").chmod(0o600)
            (base/"link").symlink_to(base/"file")
            read_private = projector.private_reader(base)
            assert read_private(base/"file") == b"fixture"
            rejected(read_private, base/"link")
            rejected(read_private, Path(__file__).resolve())
            (base/"file").chmod(0o666)
            rejected(read_private, base/"file")


def verify():
    links()
    recipe()
    projections()


if __name__ == "__main__":
    verify()
    print("Shared transport, offline image manifest and role separation checks passed")
