"""Plan and publish a single systemd-managed TLS frontend for local GoldenHoop APIs."""
import argparse
import hashlib
import http.client
import ipaddress
import json
import os
from pathlib import Path
import re
import secrets
import uuid
import shutil
import socket
import ssl
import stat
import subprocess
import tarfile
import tempfile
import time

ROOT = Path("/opt/goldenhoop-access")
UNIT = Path("/etc/systemd/system/goldenhoop-access.service")
NETS = [ipaddress.IPv4Network(n) for n in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")]
PRODUCT = "goldenhoop-console-gateway-v1"


def need(condition, message):
    if not condition:
        raise ValueError(message)


def call(*args, timeout=45):
    return subprocess.run(list(map(str, args)), check=True, text=True, stdout=subprocess.PIPE,
                          timeout=timeout).stdout.strip()


def protected(path, *, folder=False):
    st = path.lstat()
    need(path.is_absolute() and path.resolve() == path and st.st_uid == 0 and st.st_mode & 0o022 == 0 and
         (stat.S_ISDIR(st.st_mode) if folder else stat.S_ISREG(st.st_mode) and st.st_nlink == 1),
         f"Unsafe gateway path: {path}")
    return st


def atomic(path, content, mode):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as out:
        tmp = Path(out.name)
        try:
            out.write(content)
            out.flush()
            os.fsync(out.fileno())
            os.fchmod(out.fileno(), mode)
            os.replace(tmp, path)
        finally:
            tmp.unlink(missing_ok=True)


def sha(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1024*1024), b""):
            h.update(block)
    return h.hexdigest()


def private_network(value):
    net = ipaddress.IPv4Network(value)
    need(any(net.subnet_of(group) for group in NETS), "Expected a private IPv4 address or network")
    return net


def addresses():
    result = []
    for nic in json.loads(call("ip", "-j", "-4", "addr", "show", "up")):
        for a in nic["addr_info"]:
            if a["scope"] != "global":
                continue
            addr = ipaddress.IPv4Address(a["local"])
            if any(addr in group for group in NETS):
                result.append((str(addr), nic["ifname"], str(ipaddress.IPv4Network(
                    (addr, a["prefixlen"]), strict=False))))
    return result


def instances(values):
    out = []
    seen = set()
    for item in values:
        kind, raw = item.split(":", 1)
        port = int(raw)
        need(kind in ("desktop", "cluster", "sandbox", "control") and 1024 <= port <= 65535 and port not in seen,
             "Expected distinct local service ports")
        seen.add(port)
        out.append(dict(kind=kind, port=port))
    need(1 <= len(out) <= 32, "No verified local service")
    need(len(out)==1 or not any(i["kind"]=="control" for i in out),
         "The shared control API must be the only HTTPS target")
    return sorted(out, key=lambda i: ({"control":0,"cluster":0, "sandbox":1, "desktop":2}[i["kind"]], i["port"]))


def url(bind):
    return "https://" + bind.removesuffix(":443")


def ports(addr, current):
    for port in (443, 8443, 9443):
        if current == f"{addr}:{port}":
            return port
    for port in (443, 8443, 9443):
        with socket.socket() as sock:
            try:
                sock.bind((addr, port))
                return port
            except OSError:
                pass
    raise ValueError("HTTPS ports 443, 8443 and 9443 are occupied")


def unit(folder, *, legacy=False):
    state=""
    group = read_config(folder).get("unified") if (folder/"access.json").is_file() else None
    if group and (not legacy or group.get("kubernetes_only")):
        state=("StateDirectory=goldenhoop-console\nStateDirectoryMode=0700\n"
               "Environment=GOLDENHOOP_DATABASE=/var/lib/goldenhoop-console/routing.db\n")
    return f"""[Unit]
Description=GoldenHoop HTTPS console
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
DynamicUser=yes
{state}LoadCredential=tls.key:{folder}/key.pem
LoadCredential=tls.crt:{folder}/cert.pem
LoadCredential=access.json:{folder}/access.json
ExecStart={folder}/goldenhoopd console-gateway --config ${{CREDENTIALS_DIRECTORY}}/access.json --certificate ${{CREDENTIALS_DIRECTORY}}/tls.crt --key-file ${{CREDENTIALS_DIRECTORY}}/tls.key
Restart=on-failure
RestartSec=5s
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
AmbientCapabilities=CAP_NET_BIND_SERVICE
NoNewPrivileges=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectSystem=strict
ProtectHome=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictAddressFamilies=AF_INET AF_UNIX
LimitCORE=0
UMask=0077

[Install]
WantedBy=multi-user.target
""".encode()


def state():
    if not os.path.lexists(ROOT / "owner.json"):
        need(not os.path.lexists(UNIT), "Refusing to replace an unmanaged systemd unit")
        return None
    protected(ROOT, folder=True)
    protected(ROOT / "owner.json")
    saved = json.loads((ROOT / "owner.json").read_bytes())
    need(saved["product"] == PRODUCT and re.fullmatch(r"version-[a-z0-9_]{8}", saved["active"]),
         "Unrecognized HTTPS configuration")
    folder = ROOT / saved["active"]
    protected(folder, folder=True)
    protected(UNIT)
    need(UNIT.read_bytes() in (unit(folder),unit(folder,legacy=True)), "The installed unit differs from the managed unit")
    for file in ("access.json", "cert.pem", "key.pem", "goldenhoopd"):
        protected(folder / file)
        need(sha(folder / file) == saved["files"][file], f"Managed gateway file changed: {file}")
    return folder


def read_config(folder):
    return json.loads((folder / "access.json").read_bytes())


def certificate(folder, addr, cert, key, previous):
    pem, secret = folder / "cert.pem", folder / "key.pem"
    if cert == "keep":
        need(previous is not None and not key, "No existing certificate")
        cert, key = str(previous / "cert.pem"), str(previous / "key.pem")
    if cert == "new":
        need(not key, "Unexpected key")
        call("openssl", "req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
             "-x509", "-nodes", "-config", "/dev/null", "-sha256", "-days", "365", "-subj", f"/CN={addr}",
             "-addext", f"subjectAltName=IP:{addr}", "-addext", "basicConstraints=critical,CA:FALSE",
             "-addext", "extendedKeyUsage=serverAuth", "-addext", "keyUsage=critical,digitalSignature",
             "-keyout", secret, "-out", pem)
    else:
        need(cert and key, "Specify PEM certificate and key files")
        for src, dst in ((Path(cert),pem),(Path(key),secret)):
            need(protected(src).st_size <= 1024**2, "PEM file too large")
            if dst == secret:
                need(src.stat().st_mode & 0o077 == 0, "The private key must be root-only")
            shutil.copyfile(src,dst)
    secret.chmod(0o600)
    pem.chmod(0o600)
    need(b"PRIVATE KEY" not in pem.read_bytes(), "Certificate must not contain a private key")
    call("openssl","x509","-in",pem,"-noout","-checkend","86400")
    need("does match" in call("openssl","x509","-in",pem,"-noout","-checkip",addr),
         "Certificate IP does not match")
    der = ssl.PEM_cert_to_DER_cert(pem.read_text().split("-----END CERTIFICATE-----")[0] + "-----END CERTIFICATE-----")
    return der


def binary(source, folder):
    # The shell validates the complete archive against its embedded release pin.
    output = folder / "goldenhoopd"
    with tarfile.open(source,"r|gz") as tar:
        for item in tar:
            if item.name not in ("./bin/goldenhoopd","bin/goldenhoopd","goldenhoop-desktop/bin/goldenhoopd"):
                continue
            need(item.isfile() and 0 < item.size <= 512 * 1024**2, "Invalid gateway binary")
            with tar.extractfile(item) as src, output.open("xb") as dst:
                shutil.copyfileobj(src,dst,1024*1024)
            output.chmod(0o755)
    need(output.exists(), "No gateway in release archive")
    return output


def local_token(path):
    meta = protected(path)
    need(not meta.st_mode & 0o077 and meta.st_size <= 65536, "Expected a private API token file")
    token = path.read_text().strip()
    if path.name == ".env":
        rows = [line.split("=",1)[1].strip() for line in token.splitlines() if line.startswith("GOLDENHOOP_API_TOKEN=")]
        need(len(rows)==1,"Expected a single Docker token")
        token = rows[0]
    need(re.fullmatch(r"[!-~]{32,512}",token), "Invalid API token format")
    return token


def bind_member(port, token):
    def read(path, installation=None):
        con = http.client.HTTPConnection("127.0.0.1",port,timeout=8)
        try:
            headers = {"Authorization":"Bearer "+token}
            if installation:
                headers["x-goldenhoop-installation"]=installation
            con.request("GET",path,headers=headers)
            response=con.getresponse()
            need(response.status==200, f"Could not verify local API on port {port}")
            if installation:
                need(response.getheader("x-goldenhoop-installation")==installation,"API identity mismatch")
            return json.loads(response.read(1024*1024))
        finally:
            con.close()
    health=read("/healthz")
    ident=str(uuid.UUID(health["installation_id"]))
    profiles=[p["id"] for p in read("/v1/profiles",ident)]
    need(health["worker_ready"] and profiles,f"Local worker not ready on port {port}")
    return dict(port=port,installation=ident,profiles=profiles,authorization=token)


def registered_images(member, token_path):
    """Only return the pinned reference that belongs to this installation."""
    if token_path.name == "api-token" and "kubernetes-gvisor" in member["profiles"]:
        receipt=token_path.parent/"installed.json"
        protected(receipt)
        config=json.loads(receipt.read_bytes())
        image=config.get("agent","")
        need(config.get("installation_id")==member["installation"] and
             config.get("token_file")==str(token_path) and
             re.fullmatch(r"[a-z0-9.:_/-]+@sha256:[a-f0-9]{64}",image),
             "Cluster image receipt differs from installation")
        return {"kubernetes-gvisor":image}
    if token_path.name == ".env" and "local-gvisor" in member["profiles"]:
        receipt=token_path.parent/"receipt"
        protected(receipt)
        data=json.loads(receipt.read_bytes())
        image=data.get("workload_image","")
        if data.get("profile")=="local-gvisor" and re.fullmatch("sha256:[0-9a-f]{64}",image):
            return {"local-gvisor":image}
    return {}


RECIPES = ("python", "nodejs", "rust", "browser", "office", "ai-coding", "data-analysis", "vscode")


def catalog_images():
    """Keep a digest per known, owner-labelled local toolchain. Never trust a UI-supplied tag."""
    images = {}
    for name in RECIPES:
        image = f"goldenhoop-env/{name}:1"
        result = subprocess.run(
            ["docker", "--host", "unix:///var/run/docker.sock", "image", "inspect", "--format",
             '{{.Os}}/{{.Architecture}} {{.Id}} {{index .Config.Labels "dev.goldenhoop.owner"}}', image],
            text=True, capture_output=True, timeout=15, env={"PATH": "/usr/sbin:/usr/bin:/sbin:/bin"})
        match = re.fullmatch(r"linux/amd64 (sha256:[0-9a-f]{64}) environment-catalog", result.stdout.strip())
        if result.returncode == 0 and match:
            images[name] = match[1]
    return images


def unified(endpoints, services, tokens, previous, *, retain_admin=False):
    need(len(tokens)==len(services),"Supply a token file per local API")
    mapping={int(s.split(":")[1]):path for s,path in zip(services,tokens)}
    members=[bind_member(i["port"],local_token(Path(mapping[i["port"]]))) for i in endpoints]
    for member in members:
        member["images"]=registered_images(member,Path(mapping[member["port"]]))
        if "local-gvisor" in member["profiles"] and shutil.which("docker"):
            member["catalog"]=catalog_images()
    ids={m["installation"] for m in members}
    need(len(ids)==len(members),"Duplicate installation ID")
    need(len({m["authorization"] for m in members})==len(members),"Each installation must have its own credential")
    old=read_config(previous).get("unified") if previous else None
    # Extending the same login is opt-in. Do not transfer an administrator
    # grant across replacements, moved ports or removed installations.
    if retain_admin:
        need(old and all(any(m["installation"] == prior["installation"] and
                             m["port"] == prior["port"] and
                             m["authorization"] == prior["authorization"]
                             for m in members) for prior in old["members"]),
             "Cannot retain administrator login across an installation change")
    if old and (retain_admin or ids=={m["installation"] for m in old["members"]}):
        return dict(id=old["id"],auth=old["auth"],members=members)
    return dict(id=str(uuid.uuid4()),auth=secrets.token_hex(32),members=members)


def cluster_mode(group, inventory):
    """Require a verified cluster API and, when selected, a bound KVM worker."""
    if isinstance(inventory, Path):
        protected(inventory)
        need(inventory.stat().st_mode & 0o077 == 0 and inventory.stat().st_size < 1024*1024,
             "Expected a private Kubernetes inventory")
        snapshot=json.loads(inventory.read_bytes())
    else:
        snapshot=inventory
    cluster=snapshot["cluster"]
    need(cluster["worker_ready"] and cluster["runtime_handler"]=="runsc-loopback" and
         cluster["public_workload_probe"]["cleanup"]=="complete", "Unverified Kubernetes sandbox service")
    for member in group["members"]:
        if member["installation"]==cluster["installation_id"]:
            need(member["profiles"]==["kubernetes-gvisor"], "Unverified Kubernetes profile")
            member["catalog"]=cluster.get("environments",{})
            member["images"]={"kubernetes-gvisor":cluster["agent"]}
        else:
            placement=snapshot["desktop"]
            need(member["profiles"]==["local-firecracker"] and
                 placement["scope"]["installation"]==member["installation"] and
                 placement["scope"]["eligibleNodes"].get(placement["node"]) and
                 placement["node"]==cluster["node"], "Desktop scheduling scope does not match the node")
            member["scheduled"]=True
    group["kubernetes_only"]=True


def verify(folder):
    c = read_config(folder)
    addr, port = c["bind"].split(":")
    context = ssl.create_default_context(cafile=str(folder / "cert.pem"))
    context.verify_flags |= getattr(ssl,"VERIFY_X509_PARTIAL_CHAIN",0)
    last = None
    for _ in range(20):
        try:
            for instance in c["instances"]:
                con = http.client.HTTPSConnection(addr, int(port), context=context, timeout=4)
                try:
                    con.request("GET","/livez" if instance["kind"]=="control" else f"/i/{instance['port']}/livez")
                    resp = con.getresponse()
                    need(resp.status == 204, "HTTPS service did not pass the liveness check")
                finally:
                    con.close()
            if "unified" in c:
                con = http.client.HTTPSConnection(addr,int(port),context=context,timeout=15)
                try:
                    con.request("GET","/healthz",headers={"Authorization":"Bearer "+c["unified"]["auth"]})
                    response=con.getresponse()
                    need(response.status==200,"Unified login failed")
                    health=json.loads(response.read(65536))
                    need(health["installation_id"]==c["unified"]["id"] and
                         len(health["instances"])==len(c["instances"]) and
                         all(item["worker_ready"] for item in health["instances"]),"A backend did not confirm its identity")
                finally:
                    con.close()
            return
        except (OSError, ValueError, http.client.HTTPException) as error:
            last = error
            time.sleep(.4)
    raise ValueError(f"HTTPS verification failed: {last}")


def configure(args):
    import fcntl
    addr = str(private_network(args.address).network_address)
    need(addr == args.address and addr in {x[0] for x in addresses()}, "Choose a local private address")
    client = str(private_network(args.client))
    need(args.port in (443,8443,9443), "Unsupported HTTPS port")
    endpoints = instances(args.services)
    if endpoints[0]["kind"]=="control":
        need(not args.tokens and not args.kubernetes_inventory and not args.retain_admin,
             "Configure the shared administrator login on the control API only")
    need(not args.retain_admin or args.tokens, "Retaining a login requires unified mode")
    protected(ROOT.parent,folder=True)
    protected(UNIT.parent,folder=True)
    if not os.path.lexists(ROOT):
        ROOT.mkdir(mode=0o755)
        ROOT.chmod(0o755)
    protected(ROOT,folder=True)
    need(ROOT.stat().st_mode & 0o001, "Gateway service cannot traverse the managed directory")
    with os.fdopen(os.open(ROOT / ".lock",os.O_WRONLY|os.O_CREAT|os.O_NOFOLLOW,0o600),"wb") as lock:
        fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        previous=state()
        old=read_config(previous)["bind"] if previous else None
        need(ports(addr,old)==args.port,"HTTPS port changed, review again")
        if not previous:
            need(call("systemctl","show",UNIT.name,"-p","LoadState","--value")=="not-found","Existing service")
        target=Path(tempfile.mkdtemp(prefix="version-",dir=ROOT))
        target.chmod(0o755)
        activated=False
        enabled = previous and subprocess.run(["systemctl","is-enabled","--quiet",UNIT.name]).returncode==0
        running = previous and subprocess.run(["systemctl","is-active","--quiet",UNIT.name]).returncode==0
        try:
            der=certificate(target,addr,args.cert,args.key,previous)
            config=dict(bind=f"{addr}:{args.port}", clients=sorted({client,addr+"/32"}), instances=endpoints)
            if args.tokens:
                config["unified"]=unified(endpoints,args.services,args.tokens,previous,retain_admin=args.retain_admin)
            if args.tokens and not args.kubernetes_inventory and len(args.tokens)==2:
                # A managed same-host cluster can enroll directly from its
                # checked installation receipts. Forwarded hosts supply theirs explicitly.
                services={s.split(":")[0]:Path(p) for s,p in zip(args.services,args.tokens)}
                if set(services)=={"cluster","desktop"} and services["desktop"]==Path("/etc/goldenhoop-desktop/token"):
                    placement=services["desktop"].with_name("kubernetes.json")
                    if placement.exists():
                        protected(placement)
                        source=services["cluster"].with_name("installed.json")
                        protected(source)
                        cluster_mode(config["unified"],dict(cluster=json.loads(source.read_bytes()),
                            desktop=json.loads(placement.read_bytes())))
            if args.kubernetes_inventory:
                need(args.tokens, "Kubernetes mode requires unified authentication")
                cluster_mode(config["unified"],args.kubernetes_inventory)
            atomic(target/"access.json",json.dumps(config).encode(),0o600)
            tool=binary(args.source,target)
            call(tool,"console-gateway","--config",target/"access.json","--certificate",target/"cert.pem",
                 "--key-file",target/"key.pem","--check")
            record=dict(product=PRODUCT, active=target.name, files={name:sha(target/name) for name in
                        ("access.json","cert.pem","key.pem","goldenhoopd")})
            if "unified" in config:
                group = config["unified"]
                record["recovery"] = {"gateway": group["id"],
                    "members": sorted(m["installation"] for m in group["members"]),
                    "sqlite": "/var/lib/goldenhoop-console/routing.db"}
            try:
                atomic(UNIT,unit(target),0o644)
                call("systemctl","daemon-reload")
                call("systemctl","enable",UNIT.name)
                call("systemctl","restart",UNIT.name)
                verify(target)
                atomic(ROOT/"server.cer",der,0o644)
                if "unified" in config:
                    atomic(ROOT/"admin-token",(config["unified"]["auth"]+"\n").encode(),0o600)
                atomic(ROOT/"owner.json",json.dumps(record).encode(),0o600)
            except BaseException:
                # A rejected unit may have no running process to stop.
                if not enabled:
                    subprocess.run(["systemctl","disable",UNIT.name], timeout=30, check=False)
                subprocess.run(["systemctl","stop",UNIT.name], timeout=30, check=False)
                if previous:
                    atomic(UNIT,unit(previous),0o644)
                else:
                    UNIT.unlink(missing_ok=True)
                call("systemctl","daemon-reload")
                if running:
                    call("systemctl","start",UNIT.name)
                raise
            activated=True
        finally:
            if not activated and target.parent==ROOT and not target.is_symlink():
                shutil.rmtree(target)
        if "unified" not in config:
            (ROOT/"admin-token").unlink(missing_ok=True)
        if previous:
            names={"access.json","cert.pem","key.pem","goldenhoopd"}
            if {item.name for item in previous.iterdir()} == names:
                for name in names:
                    (previous/name).unlink()
                previous.rmdir()
        print(url(config["bind"]))
        print("SHA256",hashlib.sha256(der).hexdigest())


def peer():
    parts=os.environ.get("SSH_CONNECTION","").split()
    try:
        return str(private_network(parts[0])) if parts else ""
    except ValueError:
        return ""


def report(folder):
    config=read_config(folder)
    origin=url(config["bind"])
    print(origin + "/")
    print("SHA256",sha(ROOT/"server.cer"))
    if "unified" in config:
        print("admin",ROOT/"admin-token")
    for instance in config["instances"]:
        port=instance["port"]
        if instance["kind"]=="control":
            print("control",origin+"/console/")
            continue
        print(instance["kind"],f"{origin}/i/{port}/console/" + ("#workspaces" if instance["kind"]=="desktop" else ""))


def main():
    os.umask(0o077)
    parser=argparse.ArgumentParser()
    parser.add_argument("action", choices=("addresses","peer","port","status","enable","disable","configure"))
    parser.add_argument("--address")
    parser.add_argument("--client")
    parser.add_argument("--port",type=int)
    parser.add_argument("--cert",default="new")
    parser.add_argument("--key")
    parser.add_argument("--source",type=Path)
    parser.add_argument("--services",nargs="+")
    parser.add_argument("--tokens",nargs="+")
    parser.add_argument("--retain-admin",action="store_true")
    parser.add_argument("--kubernetes-inventory",type=Path)
    args=parser.parse_args()
    if args.action=="addresses":
        for ip,name,net in addresses():
            print(ip,name,net)
        return
    if args.action=="peer":
        print(peer())
        return
    need(os.geteuid()==0,"Requires root")
    if args.action=="configure":
        configure(args)
        return
    folder=state()
    if args.action=="port":
        print(ports(args.address,read_config(folder)["bind"] if folder else None))
        return
    need(folder is not None,"No managed HTTPS entry")
    if args.action=="disable":
        call("systemctl","disable","--now",UNIT.name)
        return
    if args.action=="enable":
        call("systemctl","enable","--now",UNIT.name)
        verify(folder)
    call("systemctl","is-active","--quiet",UNIT.name)
    report(folder)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, TypeError, KeyError, tarfile.TarError, subprocess.SubprocessError) as exc:
        raise SystemExit(f"GoldenHoop HTTPS: {exc}") from None
