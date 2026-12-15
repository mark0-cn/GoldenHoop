"""Workload-only launcher for isolated GoldenHoop development commands.

The sandbox has no external network interface. Both sockets stay on loopback.
Only the authenticated gateway decides which destinations are eligible.
"""
import errno
import os
import time
import select
import socket
import sys
import threading


def listener(port):
    sock = socket.socket()
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    sock.bind(("127.0.0.1", port))
    sock.listen(24)
    return sock


def forward(left, right):
    with left, right:
        try:
            for sock in (left, right):
                sock.settimeout(60)
            while True:
                readable = select.select([left, right], [], [], 120)[0]
                if not readable:
                    return
                for src in readable:
                    data = src.recv(65536)
                    if not data:
                        return
                    (right if src is left else left).sendall(data)
        except OSError:
            pass


def serve(app, control):
    with app, control:
        while True:
            gateway, _ = control.accept()
            while True:
                ready = select.select([app, gateway], [], [], 10)[0]
                if gateway in ready:
                    gateway.close()
                    break
                if app in ready:
                    local, _ = app.accept()
                    threading.Thread(target=forward, args=(local, gateway), daemon=True).start()
                    break
                if os.getppid() == 1:
                    return


if __name__ == "__main__":
    for name in ("HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"):
        os.environ[name] = "http://127.0.0.1:31808"
    for name in ("NO_PROXY", "no_proxy"):
        os.environ[name] = "localhost,127.0.0.1,::1"
    # Concurrent terminals in the same sandbox share the same workspace
    # policy. Each process group can take the relay over after the first exits.
    def bind_pair():
        app = listener(31808)
        try:
            return app, listener(31809)
        except BaseException:
            app.close()
            raise

    try:
        pair = bind_pair()
    except OSError as e:
        if e.errno != errno.EADDRINUSE:
            raise
        pair = None
    if os.fork() == 0:
        try:
            while pair is None and os.getppid() != 1:
                try:
                    pair = bind_pair()
                except OSError as e:
                    if e.errno != errno.EADDRINUSE:
                        raise
                    time.sleep(.15)
            if pair is not None:
                serve(*pair)
        finally:
            os._exit(0)
    if pair is not None:
        for sock in pair:
            sock.close()
    os.execvp(sys.argv[1], sys.argv[1:])
