#!/usr/bin/python3
"""Run the optional guest-local Xfce workload and observe its open Mousepad buffer."""

import argparse
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import socket
import subprocess
import sys
import time


SESSION = Path("/tmp/goldenhoop-desktop")
DISPLAY = ":1"


class EditorBufferPending(RuntimeError):
    """AT-SPI has no visible editor buffer matching the current X11 title yet."""


def output(*args):
    return subprocess.check_output(args, text=True, timeout=5).strip()


def window():
    # Only the mapped toplevel has both the Mousepad class and the editor PID.
    windows = output("xdotool", "search", "--onlyvisible", "--class", "^Mousepad$").splitlines()
    if len(windows) != 1:
        raise RuntimeError(f"expected one visible Mousepad window, found {windows}")
    return int(windows[0])


def banner():
    # Bookworm's LibVNCServer has a separate IPv6 listener, independent of x11vnc's -no6.
    listeners = []
    for table in (Path("/proc/net/tcp"), Path("/proc/net/tcp6")):
        if table.exists():
            for row in table.read_text().splitlines()[1:]:
                _, local, _, state, *_ = row.split()
                if state == "0A" and local.endswith(":170C"):  # TCP_LISTEN, port 5900
                    listeners.append(local)
    if listeners != ["0100007F:170C"]:
        raise RuntimeError(f"expected VNC only on 127.0.0.1:5900, found {listeners}")
    with socket.create_connection(("127.0.0.1", 5900), timeout=2) as stream:
        with stream.makefile("rb") as reader:
            data = reader.read(12)
    if not re.fullmatch(rb"RFB [0-9]{3}\.[0-9]{3}\n", data):
        raise RuntimeError("guest VNC server did not send its RFB greeting")
    return data.decode("ascii").rstrip()


def editor_text(pid, title):
    # Read the live GTK text view. An old clipboard or a saved document cannot satisfy this probe.
    import gi
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi

    def children(node):
        return (node.get_child_at_index(i) for i in range(node.get_child_count()))

    def buffer(node):
        states = node.get_state_set()
        if (states.contains(Atspi.StateType.EDITABLE) and states.contains(Atspi.StateType.MULTI_LINE)
                and states.contains(Atspi.StateType.SHOWING)):
            yield node.get_text(0, -1)
        else:
            for child in children(node):
                if child is not None:
                    yield from buffer(child)

    texts = [text for app in children(Atspi.get_desktop(0)) if app.get_process_id() == pid
             for frame in children(app) if frame.get_name() == title
             for text in buffer(frame)]
    if not texts:
        raise EditorBufferPending(f"no visible AT-SPI editor buffer for PID {pid}, title {title!r}")
    if len(texts) != 1:
        raise RuntimeError(f"expected one accessible editor buffer, found {len(texts)}")
    return texts[0]


def observe(original=None):
    xid = window()
    pid = int(output("xdotool", "getwindowpid", str(xid)))
    if original and (xid != original["window_id"] or pid != original["pid"]):
        raise RuntimeError("editor changed while typing")
    proc = Path("/proc") / str(pid)
    if proc.stat().st_uid != os.getuid() or (proc / "exe").resolve() != Path("/usr/bin/mousepad"):
        raise RuntimeError("window owner is not the non-root Mousepad process")
    title = output("xdotool", "getwindowname", str(xid))
    start_ticks = int((proc / "stat").read_text().rsplit(")", 1)[1].split()[19])
    if original and start_ticks != original["start_ticks"]:
        raise RuntimeError("editor process restarted while typing")
    return dict(window_id=xid, pid=pid, uid=proc.stat().st_uid, title=title, start_ticks=start_ticks,
                display=DISPLAY, text=editor_text(pid, title), rfb_banner=banner())


def edit(action, text):
    if not re.fullmatch(r"[a-zA-Z0-9_.:-]{1,128}", text):
        raise ValueError("use a 1–128 character ASCII marker (letters, digits, _, ., :, -)")
    before = observe()
    if action == "seed" and before["text"]:
        raise RuntimeError("seed requires an empty editor")
    xid = str(before["window_id"])
    output("xdotool", "windowactivate", "--sync", xid)
    output("xdotool", "key", "--clearmodifiers", "ctrl+End")
    output("xdotool", "type", "--clearmodifiers", "--", text)
    until = time.monotonic() + 5
    detail = "typed text or unsaved title did not appear"
    while time.monotonic() < until:
        try:
            after = observe(original=before)
            if after["text"] == before["text"] + text and "*" in after["title"]:
                return after
            detail = "typed text or unsaved title did not appear"
        except EditorBufferPending as error:
            # GTK and X11 publish the new unsaved title independently.
            detail = str(error)
        time.sleep(min(.1, max(0, until - time.monotonic())))
    raise RuntimeError(f"timed out reading back the edit after 5 seconds: {detail}")


def serve():
    SESSION.mkdir(mode=0o700)
    processes = []
    try:
        with (SESSION / "services.log").open("w") as log:
            def launch(*args):
                processes.append(subprocess.Popen(args, stdout=log, stderr=log))

            def check_services():
                for child in processes:
                    if child.poll() is not None:
                        raise RuntimeError(f"{child.args[0]} exited with {child.returncode}")

            def wait_for(probe):
                until = time.monotonic() + 25
                while True:
                    check_services()
                    try:
                        return probe()
                    except (OSError, RuntimeError, subprocess.SubprocessError):
                        if time.monotonic() > until:
                            raise
                        time.sleep(.2)

            auth = SESSION / "Xauthority"
            auth.touch(mode=0o600)
            output("xauth", "-f", str(auth), "add", DISPLAY, ".", secrets.token_hex(16))
            launch("dbus-daemon", "--session", "--nofork", "--nopidfile",
                   "--address=" + os.environ["DBUS_SESSION_BUS_ADDRESS"])
            launch("Xvfb", DISPLAY, "-screen", "0", "1024x768x24", "-nolisten", "tcp",
                   "-noreset", "-auth", str(auth), "-extension", "MIT-SHM")
            wait_for(lambda: output("xdpyinfo", "-display", DISPLAY))
            launch("xfwm4", "--compositor=off")
            wait_for(wm_ready)
            launch("xfdesktop")
            launch("mousepad", "--disable-server")
            launch("x11vnc", "-display", DISPLAY, "-auth", str(auth), "-listen", "127.0.0.1",
                   "-no6", "-rfbportv6", "0", "-rfbport", "5900", "-noshm", "-nopw", "-forever", "-shared",
                   "-noremote", "-novncconnect", "-noclipboard")
            wait_for(observe)
            print(json.dumps({"ready": True}), flush=True)
            while not (SESSION / "stop").exists():
                check_services()
                time.sleep(.2)
    except Exception:
        log_path = SESSION / "services.log"
        if log_path.exists():
            print(log_path.read_bytes()[-4000:].decode(errors="replace"), file=sys.stderr)
        raise
    finally:
        for child in reversed(processes):
            child.terminate()
            try:
                child.wait(timeout=2)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
        shutil.rmtree(SESSION)
    print(json.dumps({"stopped": True}), flush=True)


def wm_ready():
    value = output("xprop", "-root", "_NET_SUPPORTING_WM_CHECK")
    if "window id" not in value:
        raise RuntimeError("Xfce window manager has not claimed the display")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="action", required=True)
    for name in ("serve", "observe", "stop"):
        modes.add_parser(name)
    for name in ("seed", "append"):
        modes.add_parser(name).add_argument("text")
    args = parser.parse_args()
    if os.getuid() != 1000 or os.geteuid() != 1000:
        parser.error("run as the guest workload user (UID 1000)")
    os.umask(0o077)
    os.environ.update(DISPLAY=DISPLAY, HOME=str(SESSION), XDG_RUNTIME_DIR=str(SESSION),
                      XAUTHORITY=str(SESSION / "Xauthority"), GSETTINGS_BACKEND="memory",
                      DBUS_SESSION_BUS_ADDRESS=f"unix:path={SESSION}/bus", LANG="C.UTF-8")
    if args.action == "serve":
        serve()
    elif args.action == "stop":
        (SESSION / "stop").touch(exist_ok=False)
    elif args.action == "observe":
        print(json.dumps(observe()))
    else:
        print(json.dumps(edit(args.action, args.text)))


if __name__ == "__main__":
    main()
