"""Compose reviewed linux/amd64 development images in an offline OCI archive.

Reads local containerd content by verified digest and never starts a workload
or changes a running cluster. The optional desktop root is a read-only tree
from a verified GoldenHoop desktop bundle. Only packaged display tools and
their runtime dependencies are included, never a home, credentials, devices,
a running root filesystem or kernel state.
"""
import argparse
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import tarfile
import tempfile


MANIFEST = "application/vnd.oci.image.manifest.v1+json"
LAYER = "application/vnd.oci.image.layer.v1.tar+gzip"
CONFIG = "application/vnd.oci.image.config.v1+json"
NAMES = {"python", "rust", "nodejs", "browser", "office", "data-analysis", "vscode", "ai-coding"}
TOOLS = ("Xvfb", "xkbcomp", "xauth", "x11vnc", "xdotool", "xdpyinfo", "xprop", "dbus-daemon",
         "xfdesktop", "xfwm4", "xterm", "mousepad", "xwininfo", "xsetroot", "xmodmap", "xrdb", "chromium",
         "firefox-esr", "xfmenu", "dbus-launch", "gio", "xfconf-query", "dbus-send", "xrandr", "xfce4-about")
TREES = ("etc/fonts", "etc/X11", "etc/xdg", "etc/dbus-1", "etc/chromium.d",
         "usr/lib/x86_64-linux-gnu", "usr/lib/python3/dist-packages", "usr/lib/X11", "usr/lib/xfce4",
         "usr/lib/chromium", "usr/lib/firefox-esr", "usr/lib/dbus-1", "usr/libexec/xfce4",
         "usr/share/X11", "usr/share/fonts", "usr/share/fontconfig", "usr/share/dbus-1", "usr/share/glib-2.0",
         "usr/share/icons", "usr/share/themes", "usr/share/xfce4", "usr/share/xfwm4", "usr/share/xml",
         "usr/share/doc", "usr/share/common-licenses", "usr/share/mime", "usr/share/applications",
         "usr/share/locale/zh_CN", "usr/share/color", "usr/share/gtk-3.0", "usr/share/terminfo",
         "usr/share/desktop-directories", "usr/share/gtksourceview-4", "usr/share/mousepad")


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def encode(obj):
    return json.dumps(obj, sort_keys=True, separators=(",", ":")).encode()


def checksum(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def digest_id(digest):
    require(re.fullmatch(r"sha256:[a-f0-9]{64}", digest or ""), "expected SHA-256 content address")
    return digest[7:]


def add_bytes(archive, path, raw, mode=0o644):
    info = tarfile.TarInfo(path)
    info.size = len(raw)
    info.mode = mode
    archive.addfile(info, io.BytesIO(raw))


def user_files(archive, agent, desktop):
    add_bytes(archive, "etc/goldenhoop/interactive-users", b"v1\n", 0o444)
    add_bytes(archive, "usr/local/bin/goldenhoop-agent", agent.read_bytes(), 0o555)
    if desktop:
        add_bytes(archive, "usr/local/bin/goldenhoop-desktop", desktop.read_bytes(), 0o555)


def display_files(archive, root):
    require(root.is_absolute() and root != Path("/") and root.resolve(strict=True) == root,
            "a separate verified desktop image root is required")
    require(os.statvfs(root).f_flag & os.ST_RDONLY, "the desktop source must be read-only")
    for tool in ("Xvfb", "xkbcomp", "x11vnc", "xfdesktop", "xterm", "xfwm4", "xauth"):
        require((root/"usr/bin"/tool).is_file(), f"missing display program {tool}")

    def add(item):
        # Never enumerate outside the supplied tree or copy device files,
        # local account databases, setuid bits, ACLs or file capabilities.
        name = item.relative_to(root).as_posix()
        if item.is_symlink():
            info = tarfile.TarInfo(name)
            info.type = tarfile.SYMTYPE
            info.linkname = os.readlink(item)
            info.mode = 0o777
            archive.addfile(info)
        elif item.is_dir():
            for child in sorted(item.iterdir()):
                add(child)
        elif item.is_file():
            st = item.stat()
            if not (st.st_mode & stat.S_IROTH):
                return
            info = tarfile.TarInfo(name)
            info.mode = 0o755 if st.st_mode & 0o111 else 0o644
            info.size = st.st_size
            with item.open("rb") as src:
                archive.addfile(info, src)

    for path in (*TREES, *("usr/bin/"+name for name in TOOLS)):
        src = root/path
        if os.path.lexists(src):
            require(src.parent.resolve().is_relative_to(root), "display source escapes root")
            add(src)


def user_database(archive, accounts):
    """Assign names only inside the image, without shadows or host users."""
    passwd = accounts.get("etc/passwd", b"")
    group = accounts.get("etc/group", b"")
    if not passwd or not group:
        raise ValueError("an existing guest account database is required")
    for path, raw in (("etc/passwd", passwd), ("etc/group", group)):
        fields = 7 if path == "etc/passwd" else 4
        require(len(raw)<256*1024 and all(len(line.split(b":")) == fields and line.split(b":")[1] in (b"x",b"*",b"!",b"") for line in raw.splitlines() if line),
                "expected ordinary guest users without embedded passwords")
        rows = [line.split(":") for line in raw.decode().splitlines() if line]
        by_id = {int(entry[2]):entry[0] for entry in rows}
        by_name = {entry[0]:int(entry[2]) for entry in rows}
        values = [raw.rstrip(b"\n")]
        if 1000 not in by_id:
            require("ghworkload" not in by_name, "guest workload name already reserved")
            values.append(b"ghworkload:x:1000:1000:Workspace:/workspace:/bin/sh" if path == "etc/passwd" else b"ghworkload:x:1000:")
        if path == "etc/passwd":
            for number in range(4):
                name, uid = f"ghsession{number}", 23000 + number
                require(uid not in by_id and name not in by_name, "interactive UID range already in use")
                values.append(f"{name}:x:{uid}:1000:Session:/workspace:/bin/sh".encode())
        add_bytes(archive, path, b"\n".join(values)+b"\n")


def write_layer(folder, label, populate):
    raw = folder / (label + ".tar")
    with tarfile.open(raw, "w:", format=tarfile.GNU_FORMAT) as arc:
        populate(arc)
    with raw.open("rb") as src:
        diff_id = "sha256:" + hashlib.file_digest(src, "sha256").hexdigest()
        src.seek(0)
        compressed = folder / (label + ".gz")
        with compressed.open("xb") as sink, gzip.GzipFile(filename="", fileobj=sink, mode="wb", mtime=0, compresslevel=2) as out:
            shutil.copyfileobj(src, out, 1024 * 1024)
    raw.unlink()
    with compressed.open("rb") as f:
        digest = "sha256:" + hashlib.file_digest(f, "sha256").hexdigest()
    return diff_id, {"mediaType": LAYER, "digest": digest, "size": compressed.stat().st_size}, compressed


class Writer:
    def __init__(self, tar, ctr, scratch):
        self.tar, self.ctr, self.scratch = tar, ctr, scratch
        self.known = set()
        self.accounts = {}

    def json(self, digest):
        digest_id(digest)
        data = subprocess.check_output([*self.ctr, "content", "get", digest], timeout=60)
        require(checksum(data) == digest, "image index digest mismatch")
        return json.loads(data)

    def content(self, mime, data):
        digest = checksum(data)
        if digest not in self.known:
            add_bytes(self.tar, "blobs/sha256/"+digest_id(digest), data)
            self.known.add(digest)
        return {"mediaType":mime, "size":len(data), "digest":digest}

    def layer(self, descriptor, source=None):
        digest = descriptor["digest"]
        if digest in self.known:
            return
        path = "blobs/sha256/"+digest_id(digest)
        if source is None:
            source = self.scratch/"input.layer"
            with source.open("xb") as out:
                subprocess.run([*self.ctr, "content", "get", digest], stdout=out, timeout=600, check=True)
        with source.open("rb") as src:
            require(descriptor["size"] == source.stat().st_size and
                    "sha256:"+hashlib.file_digest(src, "sha256").hexdigest() == digest, "layer digest mismatch")
            src.seek(0)
            info = tarfile.TarInfo(path)
            info.size = descriptor["size"]
            self.tar.addfile(info, src)
        if source.name == "input.layer":
            accounts = {}
            with tarfile.open(source,"r:*") as layer:
                for member in layer:
                    filename=member.name.removeprefix("./")
                    if filename in {"etc/passwd","etc/group"}:
                        require(member.isfile() and member.size<256*1024, "invalid image users")
                        accounts[filename]=layer.extractfile(member).read()
                    elif filename in {"etc/.wh.passwd","etc/.wh.group","etc/.wh..wh..opq"}:
                        raise ValueError("cannot add session users to an opaque guest account database")
            self.accounts[digest]=accounts
            source.unlink()
        self.known.add(digest)

    def image(self, name, original, display, tools):
        repo, sep, digest = original.partition("@")
        require(name in NAMES and sep and re.fullmatch("[a-z0-9./:_-]{1,255}", repo), "invalid catalog entry")
        manifest = self.json(digest)
        if "manifests" in manifest:
            match = [v for v in manifest["manifests"] if v.get("platform", {}).get("os") == "linux"
                     and v["platform"].get("architecture") == "amd64"]
            require(len(match)==1, "expected a single linux/amd64 platform")
            manifest = self.json(match[0]["digest"])
        config = self.json(manifest["config"]["digest"])
        require(config["os"]=="linux" and config["architecture"]=="amd64" and
                len(config["rootfs"]["diff_ids"])==len(manifest["layers"]), "invalid environment manifest")
        layers = manifest["layers"]
        accounts={}
        for layer in layers:
            self.layer(layer)
            accounts.update(self.accounts[layer["digest"]])
        users=write_layer(self.scratch,name+"-users",lambda arc:user_database(arc,accounts))
        # Preserve the tools and library versions already shipped in each
        # environment. Only the supervised agent and helper are placed on top.
        for layer, first in ((display, True),(tools, False),(users,False)):
            if layer is None:
                continue
            diff, descriptor, file = layer
            self.layer(descriptor, file)
            layers.insert(0 if first else len(layers), descriptor)
            config["rootfs"]["diff_ids"].insert(0 if first else len(layers), diff)
            history=config.setdefault("history", [])
            history.insert(0 if first else len(history), {"created_by":"GoldenHoop graphical environment" if first else "GoldenHoop supervisor"})
        if config.setdefault("config", {}).get("Labels") is None: config["config"]["Labels"]={}
        labels = config["config"]["Labels"]
        labels["dev.goldenhoop.interactive-users"]="v1"
        if display:
            labels["dev.goldenhoop.desktop"]="xfce"
        config_descriptor = self.content(CONFIG, encode(config))
        desc = self.content(MANIFEST, encode({"schemaVersion":2,"mediaType":MANIFEST,"config":config_descriptor,"layers":layers}))
        ref = repo+"@"+desc["digest"]
        desc.update(annotations={"io.containerd.image.name":ref},platform={"os":"linux","architecture":"amd64"})
        return desc, ref


def build(args):
    refs = json.loads(args.catalog.read_bytes())
    require(isinstance(refs,dict) and refs and refs.keys()<=NAMES and all(isinstance(v,str) for v in refs.values()) and len(set(refs.values()))==len(refs),
            "expected a catalog with unique reviewed images")
    require(not args.desktop_root or args.desktop_helper, "include the bundled desktop helper")
    require(args.agent.is_file() and args.agent.read_bytes()[:4]==b"\x7fELF", "expected the Linux GoldenHoop agent")
    folder=args.output
    folder.mkdir(exist_ok=True)
    require(re.fullmatch(r"[a-z0-9-]{0,40}",args.prefix),"invalid artifact prefix")
    outputs=[args.prefix+suffix for suffix in ("environments.tar","environments.json","desktop-environments.json")]
    require(not any(os.path.lexists(folder/name) for name in outputs),"choose an unused catalog output")
    ctr=[args.ctr,"--address",args.socket,"--namespace","k8s.io"]
    with tempfile.TemporaryDirectory(prefix=".compose-",dir=folder) as scratch:
        tmp=Path(scratch)
        display=write_layer(tmp,"desktop",lambda f:display_files(f,args.desktop_root)) if args.desktop_root else None
        tools=write_layer(tmp,"supervisor",lambda f:user_files(f,args.agent,args.desktop_helper if display else None))
        names,descriptors={},[]
        with tarfile.open(tmp/outputs[0],"x:") as tar:
            writer=Writer(tar,ctr,tmp)
            for name,value in sorted(refs.items()):
                descriptor,names[name]=writer.image(name,value,display,tools)
                descriptors.append(descriptor)
            add_bytes(tar,"oci-layout",encode({"imageLayoutVersion":"1.0.0"}))
            add_bytes(tar,"index.json",encode({"schemaVersion":2,"manifests":descriptors}))
        (tmp/outputs[1]).write_bytes(encode(names))
        (tmp/outputs[2]).write_bytes(encode(sorted(names) if display else []))
        for name in outputs:
            os.link(tmp/name,folder/name)
        print(json.dumps({"environments":sorted(names),"desktop":bool(display),"bytes":(folder/outputs[0]).stat().st_size}))


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    for field in ("catalog","agent","output","desktop-root","desktop-helper"):
        cli.add_argument("--"+field,type=Path,required=field in ("catalog","agent","output"))
    cli.add_argument("--prefix",default="",help="Optional version prefix. Existing outputs are never overwritten.")
    cli.add_argument("--ctr",type=Path,required=True)
    cli.add_argument("--socket",default="/run/k3s/containerd/containerd.sock")
    os.umask(0o077)
    build(cli.parse_args())
