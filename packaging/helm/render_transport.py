#!/usr/bin/env python3
"""Render only public, reviewed transport settings. This command never accesses a cluster.

HAProxy bridges fixed localhost endpoints across pod boundaries. A client
certificate for one link must never authenticate to a different trust domain.
"""
import argparse
import ipaddress
import json
import os
from pathlib import Path
import re

BACKENDS = {"postgres": (5432, 15432, 17432), "s3": (9000, 19000, 17900)}
HEADER = """global
  maxconn 2048
  ssl-default-bind-options ssl-min-ver TLSv1.2
  ssl-default-server-options ssl-min-ver TLSv1.2
defaults
  mode tcp
  timeout connect 5s
  timeout client 1h
  timeout server 1h
  retries 0
"""


def validate_label(s):
    if not re.fullmatch(r"[a-z](?:[a-z0-9-]{0,61}[a-z0-9])?", s):
        raise ValueError("expected a DNS label")
    return s


def private_ip(value):
    ip = ipaddress.IPv4Address(value)
    if not any(ip in ipaddress.ip_network(cidr) for cidr in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")):
        raise ValueError("expected an RFC 1918 address")
    return str(ip)


def settings(args):
    release = validate_label(args.release)
    if len(release) > 44:
        raise ValueError("release name too long for the operator")
    system = validate_label(args.control_namespace)
    data = validate_label(args.data_namespace)
    owner = args.data_instance
    if not re.fullmatch(r"[A-Za-z0-9](?:[A-Za-z0-9_.-]{0,61}[A-Za-z0-9])?", owner):
        raise ValueError("expected the storage instance label")
    if system == data:
        raise ValueError("control and data must use separate namespaces")
    cluster = ".".join(validate_label(part) for part in args.cluster_domain.split("."))
    node = private_ip(args.node_address)
    resolver = private_ip(args.dns)
    if node == resolver or not re.fullmatch(r"[a-z0-9.-]+(?::[0-9]{1,5})?/[a-z0-9._/-]+@sha256:[0-9a-f]{64}", args.proxy_image):
        raise ValueError("separate node and DNS addresses and pin the proxy image")
    suffix = f"{data}.svc.{cluster}"
    hosts = {k: f"{k}-private.{suffix}" for k in BACKENDS}
    hosts["api"] = f"{release}-gh.{system}.svc.{cluster}"
    hosts["desktop"] = "desktop.gh.internal"
    if max(map(len, hosts.values())) > 253:
        raise ValueError("DNS name too long")
    return system, data, owner, node, resolver, hosts


def server(name, host, port, ca, client):
    return (f"  server {name} {host}:{port} resolvers cluster init-addr none resolve-prefer ipv4 "
            f"ssl verify required ca-file {ca} crt {client} verifyhost {host} sni str({host})\n")


def objects(args):
    system, data, owner, node, resolver, hosts = settings(args)
    host = HEADER + f"""resolvers cluster
  nameserver dns {resolver}:53
  hold valid 5s
listen workbench
  bind 127.0.0.1:17893
"""
    host += server("api", hosts["api"], 443, "ingress-ca.crt", "ingress-client.pem")
    host += f"""listen desktop
  bind {node}:18444 ssl crt desktop.pem ca-file desktop-ca.crt verify required
  server worker 127.0.0.1:17894
"""
    outputs = {}
    services = []
    for role, (local, port, frontend) in BACKENDS.items():
        host += f"listen {role}\n  bind 127.0.0.1:{frontend}\n"
        host += server(role, hosts[role], port, "storage-ca.crt", "host-storage-client.pem")
        outputs[role + ".cfg"] = HEADER + f"""listen local-{role}
  bind :{port} ssl crt /private/server.pem ca-file /private/storage-ca.crt verify required
  server database 127.0.0.1:{local}
"""
        name = role + "-private"
        labels = {"app.kubernetes.io/instance": owner, "app.kubernetes.io/name": role}
        meta = {"name": name, "namespace": data}
        services.extend([
            {"apiVersion": "v1", "kind": "Service", "metadata": meta,
             "spec": {"type": "ClusterIP", "selector": labels, "ports": [
                 {"name": "tls", "protocol": "TCP", "port": port, "targetPort": port}]}},
            {"apiVersion": "networking.k8s.io/v1", "kind": "NetworkPolicy", "metadata": meta,
             "spec": {"podSelector": {"matchLabels": labels}, "policyTypes": ["Ingress"],
                      "ingress": [{"from": [
                          {"namespaceSelector": {"matchLabels": {"kubernetes.io/metadata.name": system}},
                           "podSelector": {"matchLabels": {"app.kubernetes.io/instance": args.release + "-gh"}}},
                          {"ipBlock": {"cidr": node + "/32"}}],
                          "ports": [{"protocol": "TCP", "port": port}]}]}},
        ])
        container = {
            "name": "private-transport", "image": args.proxy_image,
            "command": ["haproxy", "-W", "-db", "-f", "/private/link.cfg"],
            "securityContext": {"allowPrivilegeEscalation": False, "capabilities": {"drop": ["ALL"]},
                                "readOnlyRootFilesystem": True, "runAsNonRoot": True, "runAsUser": 65532,
                                "runAsGroup": 65532, "seccompProfile": {"type": "RuntimeDefault"}},
            "ports": [{"containerPort": port, "name": "private-tls"}],
            "resources": {"requests": {"cpu": "10m", "memory": "16Mi"}},
            "volumeMounts": [{"name": "private-transport", "mountPath": "/private", "readOnly": True}],
        }
        # The volume is only mounted by the unprivileged sidecar. No fsGroup
        # mutation of a pre-existing PostgreSQL data volume is needed.
        outputs[role + ".patch.json"] = json.dumps({"spec": {"template": {"spec": {
            "containers": [container], "volumes": [{"name": "private-transport", "secret": {
                "secretName": name + "-tls", "defaultMode": 0o444}}]}}}}, indent=2)
    outputs["host.cfg"] = host
    outputs["transport.json"] = json.dumps({"apiVersion": "v1", "kind": "List", "items": services}, indent=2)
    outputs["names.json"] = json.dumps(hosts, indent=2)
    return outputs


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("release", "control-namespace", "data-namespace", "data-instance", "node-address", "dns", "proxy-image"):
        parser.add_argument("--" + key, required=True)
    parser.add_argument("--cluster-domain", default="cluster.local")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    data = objects(args)
    os.umask(0o077)
    args.output.mkdir()
    for name, text in data.items():
        (args.output / name).write_text(text, encoding="ascii", newline="\n")


if __name__ == "__main__":
    main()
