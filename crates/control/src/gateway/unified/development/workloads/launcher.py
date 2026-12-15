"""Workload-only launcher for isolated GoldenHoop development commands.

The sandbox has no external network interface. Both sockets stay on loopback.
Only the authenticated gateway decides which destinations are eligible.
"""
import os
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
    app_socket = listener(31808)
    control_socket = listener(31809)
    if os.fork() == 0:
        try:
            serve(app_socket, control_socket)
        finally:
            os._exit(0)
    app_socket.close()
    control_socket.close()
    os.execvp(sys.argv[1], sys.argv[1:])
