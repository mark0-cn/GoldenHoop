"""Private Kubernetes API/worker service configuration and foreground supervision.

All configuration is provisioned by the administrator. This module writes no user
credentials, never accepts a kubeconfig for cluster admin, and does not deploy a
database, object store, CNI, CRI, or remote daemon.
"""
import datetime
import hashlib
import hmac
import http.client
import ipaddress
import json
import os
from pathlib import Path
import re
import signal
import socket
import ssl
import subprocess
import struct
import time
from urllib.parse import parse_qs, unquote, urlsplit
from uuid import UUID, uuid4


FIELDS = {"bind", "metadataUrlFile", "tokenFile", "workerConfig", "s3Endpoint", "s3Bucket", "s3Region",
          "s3AccessKeyFile", "s3SecretKeyFile"}
WORKER = {"scope", "isolation", "writerKubeconfig", "readerKubeconfig", "journalUrlFile", "routes",
          "nodeCa", "certificate", "key"}
SHARED_FILES = {"controlConfig", "desktopAssets", "desktopPlacement", "firecrackerConfig"}
BIND_KEY = "installer_kubernetes_service_v1"


def address(c, raw, *, local=False):
    u = urlsplit("//" + raw)
    addr = ipaddress.ip_address(u.hostname)
    c.require(not u.path and not u.query and not u.fragment and not u.username and not u.password and
              u.port and (addr.is_loopback if local else (addr.is_private or addr.is_loopback))
              and not (addr.is_unspecified or addr.is_multicast or addr.is_link_local),
              "Use a literal loopback API address or a private node route, with an explicit port")
    return str(addr), u.port


def literal_loopback(host):
    try:
        return ipaddress.ip_address(host).is_loopback
    except ValueError:
        return False


def private_text(c, p):
    path = Path(c.protected_file(p, private=True))
    c.require(path.stat().st_size <= 8192, "Provision bounded private credentials")
    s = path.read_text(encoding="utf-8").strip()
    c.require(bool(s) and s.isprintable(), "Invalid private credential value")
    return s


def database(c, url):
    u = urlsplit(url)
    qs = parse_qs(u.query, strict_parsing=True)
    c.require(u.scheme in ("postgres", "postgresql") and u.hostname and u.username and not u.fragment and
              re.fullmatch(r"/[a-zA-Z0-9_-]+", u.path) and set(qs) <= {"sslmode", "sslrootcert"} and
              all(len(v) == 1 for v in qs.values()) and
              (qs.get("sslmode") == ["verify-full"] or literal_loopback(u.hostname) and
               qs.get("sslmode") in (None, ["disable"])), "Use a dedicated PostgreSQL URL, verified TLS off loopback")
    return u.hostname, u.port or 5432, u.path


def sql(c, url, statement):
    # libpq's PGDATABASE environment value is a database name, not an expanded
    # connection URI. Keep all private connection fields out of argv.
    database(c,url)
    parsed=urlsplit(url)
    query=parse_qs(parsed.query)
    env = {k: v for k, v in os.environ.items() if not k.startswith("PG")}
    env.update(PGHOST=parsed.hostname,PGPORT=str(parsed.port or 5432),PGUSER=unquote(parsed.username),
               PGDATABASE=unquote(parsed.path[1:]),PGCONNECT_TIMEOUT="7",PGOPTIONS="-c statement_timeout=12000 -c lock_timeout=5000")
    if parsed.password is not None:
        env["PGPASSWORD"]=unquote(parsed.password)
    for key,field in (("sslmode","PGSSLMODE"),("sslrootcert","PGSSLROOTCERT")):
        if key in query:env[field]=query[key][0]
    try:
        proc = subprocess.run(["psql", "-XAtqw", "-v", "ON_ERROR_STOP=1", "-f", "-"], env=env,
                              input=(statement.rstrip().removesuffix(";") + ";\n").encode(),
                              capture_output=True, timeout=20)
    except (OSError, subprocess.TimeoutExpired):
        raise c.Refused("PostgreSQL preflight needs psql and a reachable, prepared database") from None
    c.require(proc.returncode == 0, "PostgreSQL identity, binding or schema check failed")
    return proc.stdout.decode().strip()


def check_bucket(c, spec, access, secret, *, provision=False):
    u = urlsplit(spec["s3Endpoint"])
    bucket, region = spec["s3Bucket"], spec["s3Region"]
    c.require(u.hostname and (u.scheme == "https" or u.scheme == "http" and literal_loopback(u.hostname)) and
              u.path in ("", "/") and not (u.query or u.fragment or u.username or u.password) and
              re.fullmatch(r"[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]", bucket) and ".." not in bucket and
              re.fullmatch(r"[a-z0-9-]{1,64}", region), "Provide a private, certificate-verified S3 endpoint and bucket")
    if provision:
        c.require(u.scheme == "http" and literal_loopback(u.hostname), "Only the private managed S3 service can create a bucket")
    status = bucket_request(u, bucket, region, access, secret, "HEAD")
    if provision and status == 404:
        c.require(bucket_request(u, bucket, region, access, secret, "PUT") == 200, "Could not create the private S3 bucket")
        status = bucket_request(u, bucket, region, access, secret, "HEAD")
    c.require(status == 200, "Authenticated S3 HeadBucket failed")


def bucket_request(u, bucket, region, access, secret, method):
    now = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    day, uri = now[:8], "/" + bucket
    empty = hashlib.sha256(b"").hexdigest()
    names = "host;x-amz-content-sha256;x-amz-date"
    headers = {"host":u.netloc, "x-amz-content-sha256":empty, "x-amz-date":now}
    canonical_headers = "".join(k + ":" + headers[k] + "\n" for k in names.split(";"))
    canonical = "\n".join((method,uri,"",canonical_headers,names,empty))
    scope = day + "/" + region + "/s3/aws4_request"
    to_sign = "\n".join(("AWS4-HMAC-SHA256",now,scope,hashlib.sha256(canonical.encode()).hexdigest()))
    key = ("AWS4" + secret).encode()
    for term in (day,region,"s3","aws4_request"):
        key = hmac.digest(key,term.encode(),"sha256")
    headers["Authorization"] = ("AWS4-HMAC-SHA256 Credential=" + access + "/" + scope + ", SignedHeaders=" + names +
                                ", Signature=" + hmac.new(key,to_sign.encode(),"sha256").hexdigest())
    conn = (http.client.HTTPSConnection if u.scheme == "https" else http.client.HTTPConnection)(u.hostname,u.port,timeout=8)
    try:
        conn.request(method,uri,body=b"" if method == "PUT" else None,headers=headers)
        response = conn.getresponse()
        response.read(65536)
        return response.status
    except (OSError, http.client.HTTPException):
        return 0
    finally:
        conn.close()


def kube(c, path, plan, account):
    base = ["kubectl","--kubeconfig",path,"--request-timeout=15s"]
    def get(*args):
        return json.loads(c.invoke(base + list(args)))
    cluster = get("config","view","--minify","-o","json")["clusters"]
    c.require(len(cluster) == 1 and cluster[0]["cluster"]["server"].startswith("https://") and
              not cluster[0]["cluster"].get("insecure-skip-tls-verify"), "Both scoped kubeconfigs must verify TLS")
    subject = "system:serviceaccount:" + plan["namespace"] + ":goldenhoop-" + account + "-" + UUID(plan["installation_id"]).hex
    user = get("auth","whoami","-o","json")["status"]["userInfo"]
    c.require(user["username"] == subject and "system:masters" not in user.get("groups", []), "Wrong scoped Kubernetes account")
    ns = get("get","namespace",plan["namespace"],"-o","json")["metadata"]
    c.require(ns["uid"] == plan["namespace_uid"] and not ns.get("deletionTimestamp") and
              ns["labels"].get("pod-security.kubernetes.io/enforce") == plan["pod_security_enforce"], "Scoped account resolves a different namespace")
    # An explicitly confirmed SelfSubjectAccessReview must deny secret access: a
    # transport failure or a failure to resolve credentials is not a denial.
    for verb, resource in (("get","secrets"),("create","clusterrolebindings.rbac.authorization.k8s.io")):
        review = {"apiVersion":"authorization.k8s.io/v1","kind":"SelfSubjectAccessReview",
                  "spec":{"resourceAttributes":{"verb":verb,"resource":resource.split(".")[0],
                  **({"namespace":plan["namespace"]} if resource == "secrets" else {"group":"rbac.authorization.k8s.io"})}}}
        result = json.loads(c.invoke(base + ["create","--raw","/apis/authorization.k8s.io/v1/selfsubjectaccessreviews",
                                            "-f","-"],c.canonical(review)))["status"]
        c.require(result.get("allowed") is False and not result.get("evaluationError"), "Kubernetes service account has excessive permissions")


def node_routes(c, worker, scope):
    routes = json.loads(Path(worker["routes"]).read_bytes())
    c.require(isinstance(routes,list) and 0 < len(routes) <= 128, "Provide the explicit prepared node routes")
    context = ssl.create_default_context(cafile=worker["nodeCa"])
    context.set_alpn_protocols(["h2"])
    context.load_cert_chain(worker["certificate"],worker["key"])
    nodes = set()
    for route in routes:
        c.require(set(route) == {"node","address","tlsName","certificateSha256"} and
                  re.fullmatch(r"[0-9a-f]{64}",route["certificateSha256"]), "Invalid node route/pin")
        name = c.dns(route["node"],"node",dotted=True)
        c.require(name not in nodes,"Duplicate node route")
        nodes.add(name)
        addr = address(c,route["address"])
        with socket.create_connection(addr,timeout=5) as tcp:
            with context.wrap_socket(tcp,server_hostname=c.dns(route["tlsName"],"TLS name",dotted=True)) as tls:
                c.require(hashlib.sha256(tls.getpeercert(binary_form=True)).hexdigest() == route["certificateSha256"] and
                          tls.selected_alpn_protocol() == "h2","Node route did not prove its pinned gRPC identity")
                # TLS 1.3 may deliver a rejected client-certificate alert after
                # wrap_socket() returns. Wait for the authenticated HTTP/2 peer.
                tls.sendall(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n" + bytes.fromhex("000000040000000000"))
                header = bytearray()
                while len(header) < 9:
                    part = tls.recv(9-len(header))
                    c.require(part, "Node rejected the configured controller identity")
                    header.extend(part)
                c.require(header[3] == 4 and header[4] == 0 and header[5:] == bytes(4),
                          "Node did not accept the authenticated HTTP/2 connection")
    c.require("eligibleNodes" not in scope or nodes == set(scope["eligibleNodes"]), "Routes must exactly cover the Firecracker pool")
    return len(nodes)


def reserve_port(c, addr):
    with socket.socket(socket.AF_INET6 if ":" in addr[0] else socket.AF_INET) as probe:
        try:
            # The retired bootstrap listener may still have TIME_WAIT replies.
            # Match the daemon's listener semantics; a live listener still fails.
            probe.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
            probe.bind(addr)
            probe.listen(1)
        except OSError:
            raise c.Refused("Selected loopback API port is occupied; use a separate endpoint") from None


def postgres(c, meta, journal, plan, api_bind):
    # A DB name identifies neither a PostgreSQL server nor a service instance.
    # Resolve each schema through its provisioned credentials and require its
    # actual operations. Metadata and placement may be in the same database.
    database(c,meta)
    database(c,journal)
    instance=sql(c,meta,"SELECT installation_id::text FROM goldenhoop_control.metadata WHERE singleton")
    c.require(instance==plan["installation_id"]==sql(c,meta,"SELECT value FROM goldenhoop_control.meta WHERE key='installation_id'"),
              "Metadata installation UUID must match the reviewed scope")
    def permissions(url, tables, verbs):
        checks=["has_table_privilege(current_user,to_regclass('"+table+"'),'"+verb+"') IS TRUE"
                for table in tables for verb in verbs]
        c.require(sql(c,url,"SELECT "+" AND ".join(checks))=="t","Provision the schema and its required table permissions")
    permissions(meta,["goldenhoop_control.meta"],["SELECT","INSERT"])
    tables=(["goldenhoop_kube_firecracker_boots_v1","goldenhoop_kube_firecracker_requests_v1","goldenhoop_kube_firecracker_request_gates_v1"]
            if plan["backend"]=="firecracker" else ["goldenhoop_kube_allocations_v1","goldenhoop_kube_allocation_gates_v1"])
    permissions(journal,tables,["SELECT","INSERT","UPDATE"])
    binding=c.digest([instance,plan["backend"],plan["namespace_uid"],api_bind])
    existing=sql(c,meta,"SELECT value FROM goldenhoop_control.meta WHERE key='"+BIND_KEY+"'")
    c.require(existing in ("",binding),"This installation metadata is already bound to another backend, namespace or endpoint")
    return binding,tables


def observer_environment(c, spec, plan):
    """Only forward an explicitly configured, private observer to the API."""
    if "nodeObserverDir" not in spec:
        return {}
    folder = Path(spec["nodeObserverDir"])
    for item in ("token", "ca.crt"):
        c.protected_file(str(folder/item), private=True)
    endpoint = urlsplit(plan["server"])
    c.require(endpoint.scheme == "https" and endpoint.hostname and endpoint.path in ("", "/")
              and not (endpoint.username or endpoint.password or endpoint.query or endpoint.fragment),
              "Expected the reviewed Kubernetes API server")
    extra = {}
    if "storagePlanFile" in spec:
        source = Path(c.protected_file(spec["storagePlanFile"],private=True))
        storage = json.loads(source.read_bytes())
        c.require(set(storage) == {"postgres_mib","object_mib","shared_local_path"} and
                  type(storage["shared_local_path"]) is bool and
                  all(type(storage[k]) is int and 0 < storage[k] <= 2**30 for k in ("postgres_mib","object_mib")),
                  "Invalid data volume plan")
        extra["GOLDENHOOP_STORAGE_PLAN"] = c.canonical(storage).decode("ascii")
    if "command_placement" in plan:
        extra["GOLDENHOOP_COMMAND_PLACEMENT"] = c.canonical(plan["command_placement"]).decode("ascii")
    return {**extra,"GOLDENHOOP_NODE_OBSERVER_DIR":str(folder),
            "GOLDENHOOP_NODE_OBSERVER_URL":plan["server"],
            "GOLDENHOOP_NODE_OBSERVER_CLUSTER_UID":str(UUID(spec["clusterUid"])),
            "GOLDENHOOP_NODE_OBSERVER_NAMESPACE":plan["namespace"]}


def shared_control(c, spec, plan):
    """Bind the two execution roles to one API, installation and pinned inventory."""
    if not SHARED_FILES.intersection(spec):
        return {}
    c.require(SHARED_FILES.issubset(spec) and plan["backend"] == "gvisor",
              "Shared control requires gVisor, the desktop assets and both node configuration files")
    paths = {name: Path(c.protected_file(spec[name], private=name != "desktopAssets"))
             for name in SHARED_FILES}
    if "qemuConfig" in spec:
        disk = Path(c.protected_file(spec["qemuConfig"], private=True))
        q = json.loads(disk.read_bytes())
        c.require(q["installation"] == plan["installation_id"] and q["namespace"] != plan["namespace"]
                  and str(UUID(q["namespace_uid"])) == q["namespace_uid"]
                  and urlsplit(q["api_server"]).scheme == "https" and Path(q["root"]).is_absolute(),
                  "QEMU requires a separate namespace and matching installation")
        for name in ("ca", "token_file", "upload_ca", "object_storage"):
            if q.get(name):
                c.protected_file(q[name], private=name in ("token_file", "object_storage"))
        paths["qemuConfig"] = disk
    c.require(len(set(paths.values())) == len(paths), "Shared configuration files must be distinct")
    cfg = json.loads(paths["controlConfig"].read_bytes())
    vm = json.loads(paths["firecrackerConfig"].read_bytes())
    placement = json.loads(paths["desktopPlacement"].read_bytes())
    expected = plan["installation_id"]
    approved=cfg.get("desktop_environments",[])
    c.require(isinstance(approved,list) and all(isinstance(n,str) and n in cfg.get("catalog",{}) for n in approved)
              and len(approved)==len(set(approved)), "Graphical catalog does not match configured images")
    c.require(cfg["installation"] == expected == vm["installation_id"] == placement["scope"]["installation"],
              "The API, KVM manager and reservation namespace must belong to the same installation")
    c.require(placement["scope"]["eligibleNodes"].get(placement["node"])
              and cfg["images"]["local-firecracker"] == vm["image"]
              and vm["image"] == "sha256:" + vm["desktop_rootfs_sha256"],
              "Desktop image or Kubernetes node identity differs from the control inventory")
    if "storagePlanFile" in spec:
        paths["storagePlanFile"] = Path(c.protected_file(spec["storagePlanFile"],private=True))
    if "credentialKeyFile" in spec:
        vault = Path(c.protected_file(spec["credentialKeyFile"], private=True))
        c.require(vault.stat().st_size == 32 and all(vault != p for p in paths.values())
                  and all(spec["credentialKeyFile"] != spec.get(k) for k in FIELDS),
                  "Service connection vault requires its own private 32-byte key")
        paths["credentialKeyFile"] = vault
    return {"control_plane": "shared", "control_files": {
        name: c.file_digest(path) for name, path in paths.items()}}


def inspect(c, path, scope, plan, *, port_check=True):
    spec = json.loads(Path(c.protected_file(str(path),private=True)).read_bytes())
    choices = [FIELDS, FIELDS | SHARED_FILES, FIELDS | SHARED_FILES | {"credentialKeyFile"}]
    choices += [base | {"qemuConfig"} for base in choices if SHARED_FILES.issubset(base)]
    choices += [base | {"storagePlanFile"} for base in choices if SHARED_FILES.issubset(base)]
    c.require(isinstance(spec,dict) and any(set(spec) in (base,base | {"nodeObserverDir","clusterUid"}) for base in choices)
              and all(isinstance(s,str) and s.isprintable() for s in spec.values()),
              "Service JSON requires precisely: " + ", ".join(sorted(FIELDS)))
    observer_environment(c, spec, plan)
    addr = address(c,spec["bind"],local=True)
    if port_check:
        reserve_port(c, addr)
    for f in ("metadataUrlFile","tokenFile","workerConfig","s3AccessKeyFile","s3SecretKeyFile"):
        c.protected_file(spec[f],private=True)
    c.require(len(private_text(c,spec["tokenFile"])) >= 32,"Provision a private API bearer with at least 32 characters")
    worker = json.loads(Path(spec["workerConfig"]).read_bytes())
    backend = plan["backend"]
    extra = {"podPidLimit"} if backend == "gvisor" else {"image","maxResources","maxTtlSeconds"} if backend == "firecracker" else set()
    c.require(set(worker) == WORKER | extra and worker["isolation"] == backend, "Worker must select only the reviewed backend and fixed configuration")
    for f in WORKER - {"isolation"}:
        c.protected_file(worker[f],private=f in {"writerKubeconfig","readerKubeconfig","journalUrlFile","key"})
    c.require(json.loads(Path(worker["scope"]).read_bytes()) == scope and
              worker["writerKubeconfig"] != worker["readerKubeconfig"], "Worker scope or credential separation differs")
    if backend == "gvisor":
        c.require(type(worker["podPidLimit"]) is int and 0 < worker["podPidLimit"] <= 2**32-1,"Invalid fixed kubelet PID limit")
    if backend == "firecracker":
        limits=worker["maxResources"]
        c.require(re.fullmatch(r"sha256:[0-9a-f]{64}",worker["image"]) and set(limits) == {"cpu_millis","memory_bytes","pids"} and
                  all(type(x) is int and x>0 for x in limits.values()) and type(worker["maxTtlSeconds"]) is int and
                  0 < worker["maxTtlSeconds"] <= 86400,"Invalid Firecracker image, limits or TTL")
    meta, journal = private_text(c,spec["metadataUrlFile"]),private_text(c,worker["journalUrlFile"])
    binding,tables=postgres(c,meta,journal,plan,spec["bind"])
    kube(c,worker["writerKubeconfig"],plan,"vm-writer" if backend=="firecracker" else "control")
    kube(c,worker["readerKubeconfig"],plan,"vm-reader" if backend=="firecracker" else "node-reader")
    count = node_routes(c,worker,scope)
    access, secret = private_text(c,spec["s3AccessKeyFile"]),private_text(c,spec["s3SecretKeyFile"])
    check_bucket(c,spec,access,secret)
    reviewed = {"private_api_bind":spec["bind"],"metadata_identity_verified":True,"metadata_binding":binding,
                "metadata_action":"claim one backend/namespace/API endpoint (insert-once key "+BIND_KEY+")",
                "scoped_service_accounts_verified":True,"placement_tables":tables,"authenticated_node_routes":count,
                "bucket_head_verified":True,"worker_configuration_sha256":c.digest(worker),
                "routes_sha256":c.file_digest(Path(worker["routes"])), "service_spec_sha256":c.digest(spec)}
    reviewed.update(shared_control(c, spec, plan))
    return reviewed,spec,meta


def bind(c, url, expected):
    c.require(re.fullmatch("[0-9a-f]{64}",expected),"Invalid metadata binding")
    sql(c,url,"INSERT INTO goldenhoop_control.meta (key,value) VALUES ('"+BIND_KEY+"','"+expected+"') ON CONFLICT (key) DO NOTHING")
    c.require(sql(c,url,"SELECT value FROM goldenhoop_control.meta WHERE key='"+BIND_KEY+"'") == expected,
              "Another service won the metadata binding; refusing to start")


def commands(binary,spec):
    base=[str(binary),"--postgres-url-file",spec["metadataUrlFile"]]
    api=base+["api","--bind",spec["bind"],"--token-file",spec["tokenFile"]]
    worker=base+["worker","--runtime","kubernetes","--kubernetes-config",spec["workerConfig"]]
    if "controlConfig" in spec:
        control=json.loads(Path(spec["controlConfig"]).read_bytes())
        api+=["--control-config",spec["controlConfig"],"--desktop-assets",spec["desktopAssets"],
              "--desktop-origin","http://"+spec["bind"],"--desktop-image",control["images"]["local-firecracker"]]
        if "credentialKeyFile" in spec:
            api += ["--credential-key-file", spec["credentialKeyFile"]]
        worker.append("--shared-worker")
    return api,worker


def node_command(binary,spec):
    return [str(binary),"--postgres-url-file",spec["metadataUrlFile"],"worker","--shared-worker",
            "--runtime","firecracker","--firecracker-config",spec["firecrackerConfig"]]


def owns_listener(pid, addr):
    # Check Linux socket ownership before sending the bootstrap bearer to the
    # connected loopback peer; a port preflight by itself cannot close the race.
    packed=ipaddress.ip_address(addr[0]).packed
    ip="".join(format(v[0],"08X") for v in struct.iter_unpack("=I",packed))
    endpoint=f"{ip}:{addr[1]:04X}"
    proc=Path("/proc")/str(pid)
    try:
        rows=(proc/"net"/("tcp6" if len(packed)==16 else "tcp")).read_text().splitlines()[1:]
        inodes={"socket:["+row[9]+"]" for line in rows if len(row:=line.split())>9 and row[1]==endpoint and row[3]=="0A"}
        for fd in (proc/"fd").iterdir():
            try:
                if os.readlink(fd) in inodes:return True
            except FileNotFoundError:pass
    except OSError:pass
    return False


def fetch(addr, token, route, pid):
    conn=http.client.HTTPConnection(*addr,timeout=3)
    try:
        conn.connect()
        if not owns_listener(pid,addr):
            return None
        conn.request("GET",route,headers={"Authorization":"Bearer "+token})
        resp=conn.getresponse()
        if resp.status==200:
            return json.loads(resp.read(256*1024))
    except (OSError,http.client.HTTPException,ValueError):
        pass
    finally:
        conn.close()
    return None


def run(c, folder, plan, scope, path, *, check=False):
    binary=folder/"component"/"goldenhoopd"
    c.require(plan["component"]["binary"]=="goldenhoopd" and not binary.is_symlink() and
              c.file_digest(binary)==plan["component"]["sha256"],"Staged API/worker binary changed")
    reviewed,spec,url=inspect(c,path,scope,plan)
    c.require(plan["service"]==reviewed and sql(c,url,"SELECT value FROM goldenhoop_control.meta WHERE key='"+BIND_KEY+"'")==reviewed["metadata_binding"],
              "Service identity or reviewed dependencies changed")
    if check:
        print(json.dumps({"service_configuration_verified":True,"service_started":False,"runtime_verified":False}))
        return
    api,worker=commands(binary,spec)
    # This role has no implicit desktop, runc, storage, bootstrap or worker settings.
    base={k:v for k,v in os.environ.items() if not k.startswith("GOLDENHOOP_")}
    artifacts={"GOLDENHOOP_ARTIFACT_BACKEND":"s3","GOLDENHOOP_ARTIFACT_ENDPOINT":spec["s3Endpoint"],
               "GOLDENHOOP_ARTIFACT_BUCKET":spec["s3Bucket"],"GOLDENHOOP_ARTIFACT_REGION":spec["s3Region"],
               "GOLDENHOOP_ARTIFACT_ACCESS_KEY":private_text(c,spec["s3AccessKeyFile"]),
               "GOLDENHOOP_ARTIFACT_SECRET_KEY":private_text(c,spec["s3SecretKeyFile"])}
    addr,token=address(c,spec["bind"],local=True),private_text(c,spec["tokenFile"])
    children=[]
    def start(cmd,env):
        children.append(subprocess.Popen(cmd,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,env=env))
    def await_state(read, limit, message):
        until=time.monotonic()+limit
        while time.monotonic()<until:
            c.require(all(p.poll() is None for p in children),"An owned API/worker process exited before readiness")
            result=read()
            if result is not None:
                return result
            time.sleep(.5)
        raise c.Refused(message)
    def stop(_sig,_stack):
        raise KeyboardInterrupt()
    signals={s:signal.signal(s,stop) for s in (signal.SIGINT,signal.SIGTERM)}
    try:
        vm = {"GOLDENHOOP_QEMU_CONFIG":spec["qemuConfig"]} if "qemuConfig" in spec else {}
        start(api,{**base, **observer_environment(c, spec, plan), **vm})
        health=await_state(lambda: fetch(addr,token,"/healthz",children[0].pid),30,"Owned API did not report its identity")
        c.require(health["installation_id"]==plan["installation_id"] and health["worker_ready"] is False,
                  "Metadata identity changed or another worker is already registered")
        start(worker,{**base,**artifacts,**vm})
        expected={"kubernetes-"+plan["backend"]}
        if vm:
            c.require(health.get("qemu") == 1, "The API did not load the QEMU provider")
            expected.update(("kubernetes-qemu","kubernetes-qemu-console"))
        if "controlConfig" in spec:
            c.require(health.get("shared_control") is True,"Shared API did not confirm its control mode")
            expected.add("local-firecracker")
            start(node_command(binary,spec),{**base,**artifacts,"GOLDENHOOP_DESKTOP_PLACEMENT":spec["desktopPlacement"]})
        def available():
            h=fetch(addr,token,"/healthz",children[0].pid)
            if not h or h.get("installation_id")!=plan["installation_id"] or h.get("worker_ready") is not True:
                return None
            profiles=fetch(addr,token,"/v1/profiles",children[0].pid)
            if (isinstance(profiles,list) and len(profiles)==len(expected)
                    and {p.get("id") for p in profiles if p.get("availability")=="available"}==expected):
                return True
            return None
        # The KVM node performs a full capture and restore before registration.
        await_state(available,900 if "controlConfig" in spec else 420,
                    "Worker did not publish the selected available runtime profile")
        receipt={"installation_id":plan["installation_id"],"namespace_uid":plan["namespace_uid"],"backend":plan["backend"],
                 "plan_sha256":c.digest(plan),"api_identity_verified":True,"private_api_bind":spec["bind"],
                 "worker_ready":True,"available_profile":"kubernetes-"+plan["backend"],"public_workload_probe":"not_run",
                 "observed_at":datetime.datetime.now(datetime.timezone.utc).isoformat()}
        if "controlConfig" in spec:
            receipt.update(control_plane="shared", available_profiles=sorted(expected))
        name="service-observation-"+str(uuid4())+".json"
        c.save(folder/name,receipt)
        print(json.dumps({"observation":name,**receipt}),flush=True)
        while all(p.poll() is None for p in children): time.sleep(.5)
        raise c.Refused("An owned API/worker process stopped")
    except KeyboardInterrupt:
        return
    finally:
        for p in reversed(children):
            if p.poll() is None: p.send_signal(signal.SIGINT)
            try: p.wait(timeout=20)
            except subprocess.TimeoutExpired:
                p.kill(); p.wait(timeout=5)
        for s,prev in signals.items(): signal.signal(s,prev)
