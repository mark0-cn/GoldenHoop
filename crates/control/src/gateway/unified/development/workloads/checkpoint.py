"""One-shot transfer inside the disposable workload, even when its tmpfs is full."""
import hashlib
import os
import socket
import subprocess
import sys

port, token = sys.argv[1:]
args = ["tar", "--exclude=*.sock", "-czf", "-", "project", ".dev-cache"]
for name in ("project", ".dev-cache"):
    if not os.path.isdir(name) or os.path.islink(name):
        raise SystemExit(2)
with socket.socket() as listener:
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind(("127.0.0.1", int(port)))
    listener.settimeout(35)
    listener.listen(1)
    conn, _ = listener.accept()
    with conn:
        conn.settimeout(30)
        with conn.makefile("rb") as reader:
            if reader.readline(80).rstrip() != token.encode():
                raise SystemExit(3)
            sha = hashlib.sha256()
            with subprocess.Popen(args, stdout=subprocess.PIPE) as child:
                while data := child.stdout.read(65536):
                    sha.update(data)
                    conn.sendall(data)
                if child.wait():
                    raise SystemExit(4)
            conn.sendall(b"GHWS1" + sha.digest())
