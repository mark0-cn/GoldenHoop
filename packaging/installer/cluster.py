#!/usr/bin/env python3
"""Plan and install one backend's administrative scope on an existing Kubernetes cluster."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import socket
import stat
import ipaddress
import shutil
import subprocess
import sys
import tempfile
import types
from urllib.parse import urlsplit
from uuid import UUID


BACKENDS = {
    "gvisor": ("pod", "baseline", "gvisorLoopback", "runsc-loopback"),
    "kata": ("pod", "baseline", "kataDetached", "kata-qemu-runtime-rs"),
    "firecracker": ("firecracker", "restricted", None, None),
}
POOL_LABEL = "goldenhoop.io.node-restriction.kubernetes.io/firecracker-pool"
OWNER = "goldenhoop.io/installer-scope"
NAMESPACED = {"NetworkPolicy", "ServiceAccount", "Role", "RoleBinding"}
CLUSTER = {"ClusterRole", "ClusterRoleBinding", "ValidatingAdmissionPolicy", "ValidatingAdmissionPolicyBinding"}
WORKLOADS = "pods,replicationcontrollers,deployments.apps,replicasets.apps,statefulsets.apps,daemonsets.apps,jobs.batch,cronjobs.batch"
PREREQUISITES = {
    "gvisor": "Prepared runsc loopback nodes, marker and fixed kubelet PID limit; established PodAllocation CRD.",
    "kata": "Prepared KVM/QEMU nodes, detached Kata CNI, pinned supervisor and task limit; established PodAllocation CRD.",
    "firecracker": "Prepared KVM nodes with NodeRestriction-protected pool labels, trusted node manager, fixed guest assets and mTLS routes.",
}


class Refused(ValueError):
    pass


def require(condition, message):
    if not condition:
        raise Refused(message)


def canonical(obj):
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode("ascii")


def digest(obj):
    return hashlib.sha256(canonical(obj)).hexdigest()


def save(path, obj):
    # Never follow/replace a pre-existing plan, scope, manifest or receipt.
    with path.open("x", encoding="utf-8") as f:
        json.dump(obj, f, indent=2, sort_keys=True)
        f.write("\n")


def request(value, prompt):
    if value is None:
        require(sys.stdin.isatty(), "Missing input: " + prompt)
        value = input(prompt + ": ").strip()
    require(isinstance(value, str) and 0 < len(value) <= 4096 and all(ch.isprintable() for ch in value),
            "Empty or invalid " + prompt)
    return value


def dns(name, field, *, dotted=False):
    limit = 253 if dotted else 63
    require(isinstance(name, str) and len(name) <= limit and
            all(re.fullmatch(r"[a-z0-9](?:[-a-z0-9]{0,61}[a-z0-9])?", p)
                for p in (name.split(".") if dotted else [name])), "Invalid " + field)
    return name


def uid(value):
    try:
        parsed = UUID(value)
        require(parsed.int and value == str(parsed), "Expected a canonical nonzero UUID")
        return value
    except (ValueError, TypeError, AttributeError):
        raise Refused("Expected a canonical nonzero UUID") from None


def image(value):
    require(isinstance(value, str) and re.fullmatch(r"[a-z0-9][a-z0-9._/:-]*@sha256:[0-9a-f]{64}", value),
            "Supply an approved image pinned by digest (name@sha256:...)")
    return value


def invoke(argv, data=None):
    # External errors (especially credential plugins) may contain secrets. Only show the action.
    action = " ".join(str(x) for x in argv[:1]) if Path(argv[0]).name != "kubectl" else "kubectl"
    try:
        res = subprocess.run(argv, input=data, capture_output=True, timeout=65)
    except (OSError, subprocess.TimeoutExpired):
        raise Refused(action + " unavailable or timed out") from None
    if res.returncode:
        # Only expose recognized diagnostics from the signed operator; never forward arbitrary stderr.
        reason = next((s for s in ("PodAllocation CRD not established", "unexpected network policies",
                                   "Pod Security label", "UID, handler or node pool", "pool label or Node",
                                   "Forbidden", "NotFound", "Conflict", "AlreadyExists")
                       if s in res.stderr.decode(errors="replace")), None)
        raise Refused(action + " failed" + (": " + reason if reason else " (check permissions and prerequisites)"))
    return res.stdout


def objects(resource):
    if not resource:
        return []
    if resource.get("kind") == "List":
        return resource["items"]
    return [resource]


def key(item):
    m = item["metadata"]
    return "/".join((item["kind"], m.get("namespace") or "(cluster)", m["name"]))


def includes(live, wanted):
    if isinstance(wanted, dict):
        return isinstance(live, dict) and all(includes(live.get(k), v) for k, v in wanted.items())
    if isinstance(wanted, list):
        return isinstance(live, list) and len(live) == len(wanted) and all(map(includes, live, wanted))
    return live == wanted


def file_digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def service_helper():
    here = Path(__file__).resolve()
    path = here.with_name("goldenhoop-cluster-service.py" if here.name == "goldenhoop-cluster.py" else "cluster_service.py")
    require(path.is_file() and not path.is_symlink(), "Missing service module in verified Kubernetes bundle")
    # Run the exact source in the verified bundle, never a separately cached
    # .pyc; the service host may keep this installation read-only.
    mod = types.ModuleType("goldenhoop_cluster_service")
    exec(compile(path.read_bytes(), str(path), "exec"), mod.__dict__)
    return mod


class Wizard:
    def __init__(self, backend, config, context, namespace, operator, run=invoke, *, role="scope", node=None, service_files=None):
        self.backend, self.config, self.context, self.ns = backend, config, context, dns(namespace, "namespace")
        require(self.ns not in ("default", "kube-system", "kube-public", "kube-node-lease"),
                "Select a dedicated, prepared workload namespace")
        self.profile, self.psa, self.section, self.handler = BACKENDS[backend]
        self.run, self.operator = run, operator
        self.role, self.node = role, node
        self.service_files = service_files
        require((role == "service") == bool(service_files), "Only the service role requires --service-files (private JSON)")
        require(role in ("scope", "operator", "node", "service") and not (backend == "firecracker" and role == "operator"),
                "Firecracker uses a trusted node manager; there is no Pod operator")
        require((role == "node") == bool(node), "Node role requires exactly one explicit --node")
        if node:
            dns(node, "node", dotted=True)

    def k(self, *args, data=None):
        return self.run(["kubectl", "--kubeconfig", str(self.config), "--context", self.context,
                         "--request-timeout=45s", *args], data)

    def get(self, *args):
        return json.loads(self.k("get", *args, "-o", "json"))

    def identity(self):
        cfg = json.loads(self.k("config", "view", "--minify", "-o", "json"))
        require(len(cfg["clusters"]) == 1 and len(cfg["contexts"]) == 1 and
                cfg["contexts"][0]["name"] == self.context, "Context was not resolved exactly")
        cluster = cfg["clusters"][0]["cluster"]
        server = cluster["server"]
        url = urlsplit(server)
        require(url.scheme == "https" and url.hostname and not (url.username or url.password or url.query or url.fragment)
                and not cluster.get("insecure-skip-tls-verify"), "Require certificate-verified HTTPS kubeconfig")
        who = json.loads(self.k("auth", "whoami", "-o", "json"))["status"]["userInfo"]["username"]
        require(isinstance(who, str) and who and who != "system:anonymous" and who.isprintable(),
                "Cannot verify authenticated Kubernetes identity")
        return {"context": self.context, "server": server, "user": who, "namespace": self.ns,
                "namespace_uid": self.namespace_uid(), "pod_security_enforce": self.psa}

    def namespace_uid(self):
        m = self.get("namespace", self.ns)["metadata"]
        require(m["name"] == self.ns and not m.get("deletionTimestamp") and
                m.get("labels", {}).get("pod-security.kubernetes.io/enforce") == self.psa,
                f"Prepare a dedicated existing namespace with Pod Security enforce={self.psa}")
        return uid(m["uid"])

    def scope(self, identity):
        instance = uid(request(None, "Existing GoldenHoop API installation UUID (from authenticated /healthz)"))
        s = {"namespace": self.ns, "namespaceUid": identity["namespace_uid"]}
        if self.backend == "firecracker":
            pool = request(None, "Prepared Firecracker pool label value")
            members = request(None, "Explicit comma-separated eligible node names").split(",")
            nodes = {}
            for name in members:
                name = dns(name.strip(), "node name", dotted=True)
                obj = self.get("node", name)["metadata"]
                require(name not in nodes and obj.get("labels", {}).get(POOL_LABEL) == pool and
                        not obj.get("deletionTimestamp"), "Node not in chosen pool, deleting, or repeated")
                nodes[name] = uid(obj["uid"])
            s.update(installation=instance, pool=pool, eligibleNodes=nodes,
                     reservationImage=image(request(None, "Inert reservation image digest")))
        else:
            name = dns(request(None, "Prepared RuntimeClass name"), "RuntimeClass", dotted=True)
            obj = self.get("runtimeclass", name)
            require(obj["handler"] == self.handler and not obj["metadata"].get("deletionTimestamp"),
                    "Unexpected RuntimeClass handler; require " + self.handler)
            guard = image(request(None, "Trusted guard image digest"))
            agent = image(request(None, "Trusted supervised guest image digest"))
            s.update(installationId=instance, runtimeClasses={name: uid(obj["metadata"]["uid"])})
            s[self.section] = {"runtimeClass": name, "guardImage": guard}
            if self.backend == "gvisor":
                s["agentImage"] = agent
            else:
                s[self.section]["agent"] = {"image": agent, "guestTaskLimit": int(request(None, "Guest task limit"))}
        return s

    def validate_scope(self, s, ident):
        require(s.get("namespace") == self.ns and s.get("namespaceUid") == ident["namespace_uid"],
                "Scope and live namespace identity differ")
        if self.backend == "firecracker":
            require(set(s) == {"namespace", "namespaceUid", "installation", "eligibleNodes", "pool", "reservationImage"},
                    "Provide one Firecracker scope; unexpected settings")
            image(s["reservationImage"])
            require(s["pool"] and isinstance(s["eligibleNodes"], dict) and s["eligibleNodes"],
                    "Select the prepared pool and individual eligible nodes")
            for name, node_uid in s["eligibleNodes"].items():
                dns(name, "node name", dotted=True)
                uid(node_uid)
            return uid(s["installation"])
        expected = {"namespace", "namespaceUid", "installationId", "runtimeClasses", self.section}
        if self.backend == "gvisor":
            expected.add("agentImage")
            if "environments" in s:
                expected.add("environments")
                allowed = {"python", "nodejs", "rust", "browser", "office", "ai-coding", "data-analysis", "vscode"}
                require(type(s["environments"]) is dict and set(s["environments"]) <= allowed,
                        "Unrecognized supervised environment")
                for value in s["environments"].values():
                    image(value)
        require(set(s) == expected, "Select a single supervised backend; mixed or advanced scopes require the operator guide")
        spec = s[self.section]
        name = dns(spec["runtimeClass"], "RuntimeClass", dotted=True)
        require(set(s["runtimeClasses"]) == {name}, "Pin only the selected RuntimeClass")
        uid(s["runtimeClasses"][name])
        require(set(spec) == ({"runtimeClass", "guardImage"} if self.backend == "gvisor" else
                              {"runtimeClass", "guardImage", "agent"}), "Unexpected backend scope fields")
        image(spec["guardImage"])
        if self.backend == "gvisor":
            image(s["agentImage"])
        else:
            require(set(spec["agent"]) == {"image", "guestTaskLimit"}, "Unexpected Kata agent fields")
            image(spec["agent"]["image"])
            require(type(spec["agent"]["guestTaskLimit"]) is int and spec["agent"]["guestTaskLimit"] > 0,
                    "Provide a positive Kata guest task limit")
        return uid(s["installationId"])

    def component(self, scope):
        if self.role == "scope":
            return None
        if self.role == "service":
            src = Path(self.operator).with_name("goldenhoopd")
            require(src.is_file() and not src.is_symlink(), "Missing signed Kubernetes API/worker executable")
            return {"binary":"goldenhoopd","sha256":file_digest(src),"node":None,"node_uid":None,
                    "dependencies":["existing complete scope and node routes", "prepared PostgreSQL control and placement schemas",
                                    "authenticated S3 bucket", "distinct scoped worker identities", "unoccupied loopback API endpoint"],
                    "roles":["api", "worker --runtime kubernetes"]}
        common = ["external API and Kubernetes worker", "external placement PostgreSQL and artifact S3",
                  "private service credentials supplied by local files; no credentials generated"]
        if self.role == "operator":
            binary = "goldenhoop-kube-operator"
            argv = ["run", "--scope", "<scope.json>", "--kubeconfig", "<operator-kubeconfig>",
                    "--exit-routes", "<private-routes.json>"]
            deps = ["established PodAllocation CRD", "scoped operator identity", "node mTLS routes"]
            node_id = None
        else:
            data = self.get("node", self.node)
            meta = data["metadata"]
            require(meta["name"] == self.node and not meta.get("deletionTimestamp") and
                    meta.get("labels", {}).get("kubernetes.io/os") == "linux" and
                    meta.get("labels", {}).get("kubernetes.io/arch") == "amd64",
                    "Node role requires the selected live Linux amd64 Node")
            node_id = uid(meta["uid"])
            tls = ["--listen", "<private-address:port>", "--controller-ca", "<controller-ca-file>",
                   "--controller-certificate-sha256", "<controller-leaf-sha256>",
                   "--certificate", "<node-certificate-file>", "--key", "<node-private-key-file>"]
            deps = ["scoped node reader", "pinned controller leaf", "private node mTLS listener"]
            if self.backend == "firecracker":
                require(scope["eligibleNodes"].get(self.node) == node_id and
                        meta.get("labels", {}).get(POOL_LABEL) == scope["pool"], "Node outside selected Firecracker pool")
                binary = "goldenhoop-kube-firecracker-node"
                argv = ["--node", self.node, "--node-uid", node_id, "--scope", "<scope.json>",
                        "--kubernetes-reader-kubeconfig", "<reader-kubeconfig>", "--firecracker-config",
                        "<runtime-config-file>", "--postgres-url-file", "<placement-credentials-file>", *tls]
                deps.extend(["KVM, Firecracker binary and verified guest disk", "provisioned node journal schema"])
            else:
                binary = "goldenhoop-kube-node-route"
                argv = ["--scope", "<scope.json>", "--kubeconfig", "<reader-kubeconfig>", "serve", "--node", self.node, *tls]
                deps.append("trusted local containerd CRI socket and prepared " + self.handler + " handler")
                if self.backend == "kata":
                    argv += ["--kata-config", "<trusted-kata-config>"]
                    deps.append("KVM/QEMU, shim, guest image and detached CNI")
        source = Path(self.operator).with_name(binary)
        require(source.is_file() and not source.is_symlink(), "Missing role executable in the verified Kubernetes bundle")
        return {"binary":binary, "sha256":file_digest(source), "node":self.node, "node_uid":node_id,
                "command_argv":[binary, *argv], "dependencies":deps + common}

    def selected_role_object(self, item, instance):
        if self.role in ("scope", "service"):
            return True
        name = item["metadata"]["name"]
        tag = UUID(instance).hex
        if self.role == "node":
            return name == ("goldenhoop-vm-reader-" if self.backend == "firecracker" else "goldenhoop-node-reader-") + tag
        # Guard before granting the operator its writers. The control and node service accounts are independent roles.
        return item["kind"] in {"NetworkPolicy", "ValidatingAdmissionPolicy", "ValidatingAdmissionPolicyBinding"} or (
            name == "goldenhoop-reservations-" + tag)

    def plan(self, scope_path):
        ident = self.identity()
        scope = json.loads(scope_path.read_bytes())
        instance = self.validate_scope(scope, ident)
        require(self.role in ("node", "service") or not self.k("get", WORKLOADS, "--namespace", self.ns, "-o", "name").strip(),
                "Namespace contains workloads; refusing to install default-deny and workload admission")
        rendered = json.loads(self.run([str(self.operator), "installation-manifests", "--profile", self.profile,
                                        "--scope", str(scope_path), "--kubeconfig", str(self.config),
                                        "--context", self.context]))
        require(rendered.get("kind") == "List" and rendered.get("apiVersion") == "v1" and rendered["items"],
                "Operator did not produce installation declarations")
        owner = digest([self.backend, self.ns, ident["namespace_uid"], instance])
        ids = set()
        for item in rendered["items"]:
            kind, m = item["kind"], item["metadata"]
            ns, name = m.get("namespace"), m["name"]
            require((kind in NAMESPACED and ns == self.ns or kind in CLUSTER and ns is None) and
                    (kind == "NetworkPolicy" and name == "goldenhoop-default-deny" or
                     name.startswith("goldenhoop-") and UUID(instance).hex in name) and key(item) not in ids,
                    "Operator rendered an unexpected target outside the selected scope")
            ids.add(key(item))
            m.setdefault("annotations", {})[OWNER] = owner
        rendered["items"] = [item for item in rendered["items"] if self.selected_role_object(item, instance)]
        require(rendered["items"], "Operator did not render the selected role")
        # A single inert object name per API installation prevents even different
        # namespaces / concurrent plans from claiming different backends on this cluster.
        # No subjects, bindings, API verbs or aggregation labels are created for it.
        marker = {"apiVersion": "rbac.authorization.k8s.io/v1", "kind": "ClusterRole",
                  "metadata": {"name": "goldenhoop-instance-" + UUID(instance).hex,
                               "annotations": {OWNER: owner, "goldenhoop.io/backend": self.backend,
                                               "goldenhoop.io/namespace-uid": ident["namespace_uid"]}}}
        rendered["items"].insert(0, marker)
        ids = {key(i) for i in rendered["items"]}
        component = self.component(scope)
        live = self.read_back(rendered)
        require(live.keys() <= ids, "Received unrelated objects")
        actions = []
        for item in rendered["items"]:
            name = key(item)
            existing = live.get(name)
            if existing is not None:
                m = existing["metadata"]
                if name == key(marker):
                    require(not existing.get("rules") and not existing.get("aggregationRule") and
                            not m.get("labels"), "Instance binding must grant no permissions")
                require(m.get("annotations", {}).get(OWNER) == owner and not m.get("deletionTimestamp") and
                        includes(existing, item), "Existing object is unowned or differs; inspect " + name)
            actions.append({"object": name, "action": "keep" if existing else "create",
                            "uid": uid(existing["metadata"]["uid"]) if existing else None})
        plan = {"backend": self.backend, "role": self.role, "component": component, **ident, "installation_id": instance, "scope_sha256": digest(scope),
                "manifest_sha256": digest(rendered), "actions": actions,
                "readiness": {"cluster_prerequisites_observed": True, "node_runtime_prepared": "unverified",
                              "scope_objects_observed": False, "service_started": False, "runtime_probe": "not_run"}}
        if self.role == "service":
            require(all(a["action"] == "keep" for a in actions), "First install the complete scope; service does not create Kubernetes permissions")
            reviewed, spec, _ = service_helper().inspect(sys.modules[__name__], self.service_files, scope, plan)
            plan["service"] = reviewed
            if reviewed.get("control_plane")=="shared":
                component["roles"]=["api", "worker --runtime kubernetes --shared-worker",
                                    "worker --runtime firecracker --shared-worker"]
            if self.backend == "gvisor" and "nodeObserverDir" in spec and reviewed["authenticated_node_routes"] > 1:
                plan["command_placement"] = self.command_placement(scope, spec, reviewed)
        return plan, rendered

    def command_placement(self, scope, spec, reviewed):
        """Record only authenticated node names and the constraints used by Kubernetes."""
        worker = json.loads(Path(spec["workerConfig"]).read_bytes())
        require(digest(worker) == reviewed["worker_configuration_sha256"], "Worker changed after route verification")
        raw = Path(worker["routes"]).read_bytes()
        require(hashlib.sha256(raw).hexdigest() == reviewed["routes_sha256"], "Node routes changed after verification")
        routes = json.loads(raw)
        require(len(routes) == reviewed["authenticated_node_routes"], "Incomplete node route inventory")
        runtime = scope["gvisorLoopback"]["runtimeClass"]
        cls = self.get("runtimeclass", runtime)
        require(cls["metadata"]["uid"] == scope["runtimeClasses"][runtime] and
                not cls["metadata"].get("deletionTimestamp") and cls["handler"] == self.handler,
                "Command RuntimeClass no longer matches the approved installation")
        selector = (cls.get("scheduling") or {}).get("nodeSelector") or {}
        nodes = {}
        for route in routes:
            name = dns(route["node"], "node", dotted=True)
            meta = self.get("node", name)["metadata"]
            require(meta["name"] == name and name not in nodes and not meta.get("deletionTimestamp"),
                    "Missing or replaced command node")
            nodes[name] = uid(meta["uid"])
        mapping = {"nodes":nodes, "selector":selector}
        require(len(canonical(mapping)) < 65536, "Command placement inventory exceeds the service limit")
        return mapping

    def read_back(self, manifest):
        raw = self.k("get", "--ignore-not-found=true", "-f", "-", "-o", "json", data=canonical(manifest))
        items = objects(json.loads(raw)) if raw.strip() else []
        found = {key(x): x for x in items}
        require(len(found) == len(items), "Kubernetes returned duplicate object identities")
        return found

    def apply(self, approved, scope_path, folder):
        plan, manifest = self.plan(scope_path)
        require(digest(plan) == approved, "Live plan changed or confirmation mismatched; review a new plan")
        for action, item in zip(plan["actions"], manifest["items"]):
            if action["action"] == "create":
                require(self.namespace_uid() == plan["namespace_uid"], "Namespace changed during installation")
                # CREATE refuses races on an occupied name. Never take over/relabel an existing object.
                self.k("create", "--field-manager=goldenhoop-installer", "-f", "-", "-o", "name", data=canonical(item))
        live = self.read_back(manifest)
        require(set(live) == {a["object"] for a in plan["actions"]}, "Incomplete installation; review the saved plan")
        observed = {}
        for item, action in zip(manifest["items"], plan["actions"]):
            actual = live[key(item)]
            object_uid = uid(actual["metadata"]["uid"])
            require(includes(actual, item) and not actual["metadata"].get("deletionTimestamp") and
                    (not action["uid"] or object_uid == action["uid"]), "Installed object verification failed")
            observed[key(item)] = object_uid
        require(self.namespace_uid() == plan["namespace_uid"], "Namespace changed during verification")
        receipt = {"plan_sha256": approved, "backend": self.backend, "namespace_uid": plan["namespace_uid"],
                   "objects": observed, "scope_verified": True, "runtime_verified": False, "desktop_supported": False}
        receipt.update(role=self.role, installation_id=plan["installation_id"],
                       readiness={**plan["readiness"], "scope_objects_observed": True},
                       authorization="one backend per installation; separate API metadata, endpoint and credentials for another backend")
        if plan["component"]:
            component = plan["component"]
            component_path = folder / "component"
            component_path.mkdir(mode=0o700)
            src = Path(self.operator).with_name(component["binary"])
            dest = component_path / component["binary"]
            with src.open("rb") as f, dest.open("xb") as out:
                shutil.copyfileobj(f, out)
            require(file_digest(dest) == component["sha256"], "Staged role binary changed after approval")
            dest.chmod(0o755)
            require(os.access(dest, os.X_OK), "Stage the approved component on a private filesystem that permits execution")
            save(component_path / "service.json", component)
            receipt["component"] = {"binary": component["binary"], "sha256": component["sha256"], "node_uid": component["node_uid"],
                                    "staged_on_installer_host": True, "service_started": False,
                                    "requires_private_configuration_and_supervisor": True}
        if self.role == "service":
            helper = service_helper()
            reviewed, _, db = helper.inspect(sys.modules[__name__], self.service_files, json.loads(scope_path.read_bytes()), plan)
            require(reviewed == plan["service"], "Prepared service inputs changed during installation")
            helper.bind(sys.modules[__name__], db, reviewed["metadata_binding"])
            receipt["metadata_bound"] = True
            if reviewed.get("control_plane")=="shared":
                receipt.update(control_plane="shared",desktop_supported=True,
                               authorization="one PostgreSQL authority for gVisor and the scheduled KVM node")
        save(folder / "receipt.json", receipt)
        return receipt


def protected_file(raw, *, private=False):
    # Credentials stay in separately provisioned files. Never embed their contents in a plan / receipt.
    p = Path(raw)
    require(p.is_absolute() and p.is_file() and p.resolve(strict=True) == p, "Expected an absolute regular file without symlinks")
    if private:
        st = p.stat()
        require(os.name == "posix" and st.st_uid in {0, os.geteuid()} and not stat.S_IMODE(st.st_mode) & 0o077,
                "Private configuration must be owned by this account or root, mode 0600 or stricter")
    return str(p)


def approved_role(folder):
    require(os.name == "posix" and not folder.is_symlink(), "Run components only from a private Linux role directory")
    folder = folder.resolve(strict=True)
    paths = [folder, folder/"plan.json", folder/"scope.json", folder/"receipt.json", folder/"component"]
    for p in paths:
        st = p.stat()
        require(not p.is_symlink() and st.st_uid in {0, os.geteuid()} and not stat.S_IMODE(st.st_mode) & 0o022,
                "Service plan files must be owned by this account or root and not writable by others")
    plan = json.loads((folder / "plan.json").read_bytes())
    receipt = json.loads((folder / "receipt.json").read_bytes())
    scope_path = folder / "scope.json"
    scope = json.loads(scope_path.read_bytes())
    require(receipt["plan_sha256"] == digest(plan) and digest(scope) == plan["scope_sha256"] and
            receipt["scope_verified"] is True and plan["role"] in ("operator", "node", "service") and
            receipt["role"] == plan["role"], "A verified component role installation is required")
    return folder, plan, scope


def service_command(folder, spec_path, run=invoke, hostname=None):
    """Resolve a staged role and privately provisioned dependencies; never guess cluster identity."""
    folder, plan, _ = approved_role(folder)
    require(plan["role"] != "service", "Use the API/worker pair supervisor")
    scope_path = folder / "scope.json"
    component = plan["component"]
    config = json.loads(Path(protected_file(str(spec_path.absolute()), private=True)).read_bytes())
    binary = folder / "component" / component["binary"]
    require(component["binary"] in {"goldenhoop-kube-operator","goldenhoop-kube-node-route","goldenhoop-kube-firecracker-node"}
            and binary.is_file() and not binary.is_symlink() and file_digest(binary) == component["sha256"],
            "Staged executable does not match the reviewed plan")
    args = []
    expected = {a[1:-1] for a in component["command_argv"] if a.startswith("<")} - {"scope.json"}
    require(isinstance(config, dict) and set(config) == expected, "Service configuration must supply precisely: " + ", ".join(sorted(expected)))
    for arg in component["command_argv"][1:]:
        if arg == "<scope.json>":
            args.append(str(scope_path))
        elif arg.startswith("<"):
            field = arg[1:-1]
            v = config[field]
            require(isinstance(v, str) and v and v.isprintable(), "Invalid service configuration field")
            if field == "controller-leaf-sha256":
                require(re.fullmatch(r"[0-9a-f]{64}", v), "Invalid controller certificate digest")
            elif field == "private-address:port":
                host, sep, port = v.rpartition(":")
                address = ipaddress.ip_address(host.strip("[]"))
                require(sep and port.isdecimal() and 0 < int(port) < 65536 and
                        (address.is_private or address.is_loopback) and
                        not (address.is_unspecified or address.is_multicast or address.is_link_local),
                        "Bind the node listener to an explicit private interface")
            else:
                protected_file(v, private=field in {"operator-kubeconfig","reader-kubeconfig","node-private-key-file","placement-credentials-file"})
            args.append(v)
        else:
            args.append(arg)
    if plan["role"] == "node":
        require((hostname or socket.gethostname()).lower().rstrip(".") == component["node"].lower(),
                "Start the node service on the selected Node host with its exact hostname")
    cred = config["operator-kubeconfig" if plan["role"] == "operator" else "reader-kubeconfig"]
    k = ["kubectl", "--kubeconfig", cred, "--request-timeout=20s"]
    view = json.loads(run(k + ["config","view","--minify","-o","json"]))["clusters"]
    require(len(view) == 1 and view[0]["cluster"]["server"].startswith("https://") and
            not view[0]["cluster"].get("insecure-skip-tls-verify"), "Service kubeconfig must verify TLS")
    subject = "goldenhoop-" + ("reservations" if plan["role"] == "operator" else
                               "vm-reader" if plan["backend"] == "firecracker" else "node-reader") + "-" + UUID(plan["installation_id"]).hex
    user = json.loads(run(k + ["auth","whoami","-o","json"]))["status"]["userInfo"]["username"]
    require(user == "system:serviceaccount:" + plan["namespace"] + ":" + subject,
            "Service kubeconfig is not the selected installation's scoped service account")
    ns = json.loads(run(k + ["get","namespace",plan["namespace"],"-o","json"]))["metadata"]
    require(not ns.get("deletionTimestamp") and ns["uid"] == plan["namespace_uid"] and
            ns.get("labels", {}).get("pod-security.kubernetes.io/enforce") == plan["pod_security_enforce"],
            "Service kubeconfig no longer identifies the original namespace")
    return [str(binary), *args]


def serve(argv):
    p = argparse.ArgumentParser(description="Run a staged Kubernetes service in the foreground under your supervisor")
    p.add_argument("--serve-from", type=Path, required=True)
    p.add_argument("--service-files", type=Path, required=True, help="Mode-0600 JSON mapping service.json placeholders to provisioned files/values")
    p.add_argument("--check-service", action="store_true", help="Verify dependencies and scoped identity without starting")
    a = p.parse_args(argv)
    folder, plan, scope = approved_role(a.serve_from)
    if plan["role"] == "service":
        return service_helper().run(sys.modules[__name__], folder, plan, scope, a.service_files, check=a.check_service)
    cmd = service_command(a.serve_from, a.service_files)
    if a.check_service:
        print(json.dumps({"service_configuration_verified":True,"service_started":False,"runtime_verified":False}))
    else:
        # Keep foreground supervision and signal semantics. An exec handoff is not a runtime readiness receipt.
        os.execv(cmd[0], cmd)


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    if "--serve-from" in argv:
        return serve(argv)
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--backend", required=True, choices=BACKENDS)
    p.add_argument("--role", choices=["scope", "operator", "node", "service"], default="scope",
                   help="Install complete administrative scope, or stage one component and its scoped permissions")
    p.add_argument("--node", help="Single prepared Kubernetes Node to stage the node role for")
    p.add_argument("--service-files", type=Path, help="Private API/worker JSON (service role only; requires psql)")
    p.add_argument("--scope", type=Path, help="Existing single-backend scope; otherwise prompt for its inputs")
    p.add_argument("--kubeconfig", type=Path)
    p.add_argument("--context")
    p.add_argument("--namespace")
    p.add_argument("--output", type=Path, help="New plan directory, or the previously reviewed directory with --confirm-plan")
    opts = p.add_mutually_exclusive_group()
    opts.add_argument("--plan-only", action="store_true")
    opts.add_argument("--confirm-plan", metavar="SHA256")
    a = p.parse_args(argv)
    print(PREREQUISITES[a.backend], file=sys.stderr)
    print("One Kubernetes backend per installation. For another backend, provision an independent metadata database, API endpoint, scope and credentials, then rerun.", file=sys.stderr)
    print("Use an exclusive workload namespace and a CNI enforcing both directions. Shared desktops require a registered KVM node.", file=sys.stderr)
    if a.role == "service":
        print("Review the external API/worker pair, private loopback endpoint and one metadata binding. "
              "After applying, run --serve-from DIR --service-files FILE under your supervisor. "
              "A ready worker profile and a caller's create/exec/delete test have separate evidence.",file=sys.stderr)
    else:
        print("This role prepares scope or stages one component. Starting the service and testing a real guest are separate steps.",file=sys.stderr)
    config = Path(request(str(a.kubeconfig) if a.kubeconfig else None, "Trusted kubeconfig path")).expanduser().resolve(strict=True)
    context = request(a.context, "Exact kubeconfig context")
    ns = request(a.namespace, "Prepared workload namespace")
    node = request(a.node, "Exact eligible Kubernetes Node name") if a.role == "node" else a.node
    service = Path(request(str(a.service_files) if a.service_files else None, "Absolute path to private API/worker service JSON")) if a.role == "service" else a.service_files
    wizard = Wizard(a.backend, config, context, ns, Path(__file__).resolve().with_name("goldenhoop-kube-operator"),
                    role=a.role, node=node, service_files=service)
    if a.confirm_plan:
        require(a.output and re.fullmatch(r"[a-f0-9]{64}", a.confirm_plan), "--confirm-plan requires the reviewed hash and --output")
        folder = a.output.resolve(strict=True)
        require(not (folder / "receipt.json").exists(), "Receipt already exists; review a new plan before reapplying")
        require(digest(json.loads((folder / "plan.json").read_bytes())) == a.confirm_plan, "Saved plan does not match approval")
        require(a.scope is None or json.loads(a.scope.read_bytes()) == json.loads((folder / "scope.json").read_bytes()),
                "Supplied scope differs from reviewed scope")
        receipt = wizard.apply(a.confirm_plan, folder / "scope.json", folder)
        print(json.dumps(receipt))
        return
    if a.output:
        folder = a.output.expanduser().absolute()
        folder.mkdir(mode=0o700, exist_ok=False)
    else:
        folder = Path(tempfile.mkdtemp(prefix="goldenhoop-cluster-", dir=os.getcwd()))
    print("Plan artifacts: " + str(folder), file=sys.stderr)
    scope = json.loads(a.scope.read_bytes()) if a.scope else wizard.scope(wizard.identity())
    wizard.validate_scope(scope, wizard.identity())  # Reject unexpected/credential fields before persisting any user input.
    save(folder / "scope.json", scope)
    plan, manifest = wizard.plan(folder / "scope.json")
    save(folder / "plan.json", plan)
    save(folder / "manifest.json", manifest)
    fingerprint = digest(plan)
    print(json.dumps({"plan_sha256": fingerprint, "plan": plan}, indent=2), flush=True)
    if a.plan_only:
        return
    require(sys.stdin.isatty(), "Use --plan-only, then --confirm-plan after reviewing its objects")
    answer = input("Review manifest.json and plan.json. Type the displayed plan SHA256 to apply, or Enter to cancel: ").strip()
    if not answer:
        print("Canceled. No cluster objects were written.")
        return
    require(answer == fingerprint, "Approval did not match; no cluster changes")
    print(json.dumps(wizard.apply(answer, folder / "scope.json", folder)))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, EOFError) as exc:
        print("Installation stopped: " + (str(exc) if isinstance(exc, (Refused, OSError)) else "invalid configuration or input"),
              file=sys.stderr)
        sys.exit(1)
