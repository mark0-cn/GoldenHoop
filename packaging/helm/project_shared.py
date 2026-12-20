#!/usr/bin/env python3
"""Prepare role-specific Secret directories from one reviewed shared installation.

Run offline on the original Linux node. The input root must be a trusted
installer directory. No process arguments, cluster-admin credentials or
private host paths are scraped. No configuration is applied to the cluster.
"""
import argparse
import ipaddress
import json
import os
from pathlib import Path
import re
import stat
import sys
import tempfile
from urllib.parse import urlsplit
from uuid import UUID

import yaml


def require(condition):
    if not condition:
        raise ValueError("invalid or inconsistent private deployment inputs")


def encode(doc):
    return json.dumps(doc, separators=(",", ":")).encode("utf8")


def private_reader(root):
    require(root.is_absolute() and root.resolve(strict=True) == root and root.is_dir())
    owner = os.geteuid()

    def read(name):
        p = Path(name)
        require(p.is_absolute() and p.is_relative_to(root) and p.resolve(strict=True) == p)
        for directory in (root, *p.parents[:len(p.relative_to(root).parts)-1]):
            meta = directory.stat()
            require(meta.st_uid == owner and not meta.st_mode & 0o022)
        meta = p.stat()
        require(stat.S_ISREG(meta.st_mode) and meta.st_uid == owner and not meta.st_mode & 0o022
                and 0 < meta.st_size <= 1024**2)
        return p.read_bytes()

    return read


def project(args, read):
    """Validate all role bindings in memory before writing the first file."""
    roles = {name: {} for name in ("api", "worker", "operator", "s3")}
    api, worker, operator, s3 = roles.values()
    node = args.node_name
    address = ipaddress.IPv4Address(args.node_address)
    require(any(address in ipaddress.ip_network(cidr)
                for cidr in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")))
    require(re.fullmatch("[a-z0-9][a-z0-9.-]{0,62}", node))
    for value in (args.installation, args.node_uid):
        require(str(UUID(value)) == value)
    server = urlsplit(args.api_server)
    require(server.scheme == "https" and server.hostname and server.path in ("", "/")
            and not (server.username or server.password or server.query or server.fragment))
    require(server.hostname not in ("localhost", "127.0.0.1", "::1"))

    def doc(key):
        return json.loads(read(key))

    def metadata(key):
        raw = read(key)
        url = urlsplit(raw.decode().strip())
        require(url.scheme in ("postgres", "postgresql") and url.hostname == "127.0.0.1"
                and url.port == 17432 and url.path.strip("/") and not url.fragment)
        return raw

    service = doc(args.service)
    control = doc(service["controlConfig"])
    fc = doc(service["firecrackerConfig"])
    placement = doc(service["desktopPlacement"])
    run = doc(service["workerConfig"])
    scope = doc(run["scope"])
    op = doc(args.exit_routes)
    require(service["bind"] == "127.0.0.1:17893" and run["isolation"] == "gvisor")
    require(service["s3Endpoint"] == "http://127.0.0.1:17900")
    require(control["installation"] == scope["installationId"] == fc["installation_id"]
            == placement["scope"]["installation"] == args.installation)
    require(placement["node"] == node and placement["scope"]["eligibleNodes"] == {node: args.node_uid})
    require(control["images"]["local-firecracker"] == fc["image"] == "sha256:" + fc["desktop_rootfs_sha256"]
            and re.fullmatch(r"sha256:[0-9a-f]{64}", fc["image"]))
    api["control.json"] = encode(control)
    api["api-token"] = read(service["tokenFile"])
    api["credential-key"] = read(service["credentialKeyFile"])
    require(len(api["credential-key"]) == 32 and len(api["api-token"].strip()) >= 32
            and api["credential-key"] != api["api-token"].strip())
    if "clusterUid" in service:
        require(str(UUID(service["clusterUid"])) == service["clusterUid"])
        api["cluster-uid"] = service["clusterUid"].encode()
        api["workload-namespace"] = scope["namespace"].encode()
    api["metadata-url"] = worker["metadata-url"] = metadata(service["metadataUrlFile"])
    worker["journal-url"] = metadata(run["journalUrlFile"])
    require(worker["journal-url"].strip() != worker["metadata-url"].strip())
    run["journalUrlFile"] = "/private/journal-url"
    worker["scope.json"] = operator["scope.json"] = encode(scope)
    run["scope"] = "/private/scope.json"

    def project_file(dest, cfg, field, filename):
        dest[filename] = read(cfg[field])
        cfg[field] = "/private/" + filename

    def routes(items):
        require(len(items) == 1 and items[0]["node"] == node
                and items[0]["address"] == "127.0.0.1:18443"
                and re.fullmatch("[0-9a-f]{64}", items[0]["certificateSha256"]))
        items[0]["address"] = str(address) + ":18443"
        return items

    for target, cfg in ((worker, run), (operator, op)):
        for field, name in (("nodeCa", "ca.crt"), ("key", "client.key"), ("certificate", "client.crt")):
            project_file(target, cfg, field, name)
    op["routes"] = routes(op["routes"])
    require(routes(doc(run["routes"])) == op["routes"])
    worker["routes.json"] = encode(op["routes"])
    run["routes"] = "/private/routes.json"
    operator["exit-routes.json"] = encode(op)

    tokens = set()

    def kubeconfig(name):
        raw = read(name)
        cfg = yaml.safe_load(raw)
        require(len(cfg["clusters"]) == len(cfg["users"]) == len(cfg["contexts"]) == 1)
        cluster = cfg["clusters"][0]["cluster"]
        user = cfg["users"][0]["user"]
        require(set(cluster) == {"server", "certificate-authority-data"}
                and cluster["server"] == args.api_server and cluster["certificate-authority-data"])
        require(set(user) == {"token"} and user["token"] and user["token"] not in tokens)
        tokens.add(user["token"])
        return raw

    for field, name in (("readerKubeconfig", "reader.kubeconfig"), ("writerKubeconfig", "writer.kubeconfig")):
        worker[name] = kubeconfig(run[field])
        run[field] = "/private/" + name
    operator["operator.kubeconfig"] = kubeconfig(args.operator_kubeconfig)
    worker["worker.json"] = encode(run)
    for field, name in (("s3Endpoint", "endpoint"), ("s3Bucket", "bucket"), ("s3Region", "region")):
        s3[name] = service[field].encode()
    for field, name in (("s3AccessKeyFile", "access-key"), ("s3SecretKeyFile", "secret-key")):
        s3[name] = read(service[field]).strip()
    require(all(s3.values()))

    if "qemuConfig" in service:
        q = doc(service["qemuConfig"])
        require(q["installation"] == args.installation and q["api_server"] == args.api_server
                and q["namespace"] not in (scope["namespace"], placement["scope"]["namespace"]))
        q["root"] = "/registry/data"
        vm = {}
        for field, name in (("token_file", "qemu-token"), ("ca", "qemu-ca.crt"), ("upload_ca", "upload-ca.crt")):
            if q.get(field):
                project_file(vm, q, field, name)
        obj = doc(q["object_storage"])
        require(obj["endpoint"] == service["s3Endpoint"])
        for field, name in (("access_key_file", "object-access"), ("secret_key_file", "object-secret")):
            project_file(vm, obj, field, name)
        q["object_storage"] = "/private/object.json"
        vm.update({"object.json": encode(obj), "qemu.json": encode(q)})
        api.update(vm)
        worker.update(vm)
    return roles


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("private-root", "service", "exit-routes", "operator-kubeconfig", "output"):
        parser.add_argument("--" + name, required=True, type=Path)
    for name in ("installation", "api-server", "node-name", "node-uid", "node-address"):
        parser.add_argument("--" + name, required=True)
    args = parser.parse_args()
    os.umask(0o077)
    try:
        inputs = project(args, private_reader(args.private_root))
        path = args.output
        require(path.is_absolute() and path.parent.resolve(strict=True) == path.parent
                and path.parent.stat().st_uid == os.geteuid() and not path.parent.stat().st_mode & 0o077
                and not os.path.lexists(path))
        with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
            stage = Path(tmp) / "roles"
            stage.mkdir()
            for role, files in inputs.items():
                (stage / role).mkdir()
                require(sum(map(len, files.values())) < 1024**2)
                for name, data in files.items():
                    with (stage / role / name).open("xb") as out:
                        out.write(data)
            stage.rename(path)
    except Exception:
        # YAML and JSON parser errors may include the private input.
        sys.exit("Unable to verify the installation, role credentials, node or private output directory.")
    print("Prepared api, worker, operator and s3. Review the separate transport certificates before deployment.")


if __name__ == "__main__":
    main()
