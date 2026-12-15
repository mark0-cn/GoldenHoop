#!/usr/bin/python3
"""Run the guest-local Xfce desktop. Applications start on explicit request."""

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
# The supervised development image assigns each interactive session a
# separate process owner. Only the workspace group spans those users.
SHARED_DISPLAY = Path("/etc/goldenhoop/interactive-users").is_file()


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
    with socket.create_connection(("127.0.0.1", 5900), timeout=12 if SHARED_DISPLAY else 2) as stream:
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


APPLICATIONS = {
    "mousepad": ("/usr/bin/mousepad", "--disable-server"),
    "xterm": ("/usr/bin/xterm",),
    "chromium": ("/usr/bin/chromium", "--no-first-run", "--disable-background-networking",
                 "--disable-extensions", "--disable-component-update", "--disable-sync",
                 "--remote-debugging-port=0", "--user-data-dir=" + str(SESSION / "chromium"),
                 "--proxy-server=socks5://127.0.0.1:1080",
                 "--disable-dev-shm-usage", "--disable-gpu", "about:blank"),
    "firefox": ("/usr/bin/firefox-esr", "--no-remote", "-profile", str(SESSION / "firefox"), "about:blank"),
}
SCREENS = ("1024x768", "1280x720", "1600x900")
KEY = re.compile(r"[a-zA-Z0-9]|F(?:[1-9]|1[0-2])|Return|Escape|Tab|BackSpace|Delete|Insert|Home|End|Left|Right|Up|Down|Page_Up|Page_Down|space")


def take_screenshot(region):
    import gi
    gi.require_version("Gdk", "3.0")
    from gi.repository import Gdk

    root = Gdk.get_default_root_window()
    if root is None:
        raise RuntimeError("no X11 root window")
    width, height = root.get_width(), root.get_height()
    if f"{width}x{height}" not in SCREENS:
        raise RuntimeError("unexpected desktop geometry")
    x, y, w, h = region or (0, 0, width, height)
    if min(x, y) < 0 or min(w, h) < 1 or x + w > width or y + h > height:
        raise ValueError("capture rectangle outside active display")
    pixels = Gdk.pixbuf_get_from_window(root, x, y, w, h)
    if pixels is None:
        raise RuntimeError("cannot read X11 framebuffer")
    ok, png = pixels.save_to_bufferv("png", [], [])
    if not ok or not 0 < len(png) <= 4 * 1024 * 1024:
        raise RuntimeError("could not encode bounded screenshot")
    sys.stdout.buffer.write(png)


def send_input(args):
    if args.action == "key":
        keys = args.chord.split("+")
        mods = [key.lower() for key in keys[:-1]]
        if (len(keys) > 4 or len(set(mods)) != len(mods) or
                any(key not in {"ctrl", "alt", "shift", "super"} for key in mods)
                or not KEY.fullmatch(keys[-1])):
            raise ValueError("invalid key combination")
        output("xdotool", "key", "--clearmodifiers", "+".join([*mods, keys[-1]]))
    elif args.action in ("type", "write"):
        controls = "\n\t" if args.action == "write" else ""
        if (not 0 < len(args.text.encode("utf-8")) <= 1024 or
                any((ord(c) < 32 and c not in controls) or 127 <= ord(c) <= 159 for c in args.text)):
            raise ValueError("invalid text or more than 1024 UTF-8 bytes")
        # xdotool type silently drops line breaks on Xfce. Send those positions
        # as key presses, keeping all literal text out of the shell.
        end = time.monotonic() + 10
        for chunk in re.findall(r"[^\n\t]+|[\n\t]+", args.text):
            if chunk[0] in "\n\t":
                keys = ["Return" if c == "\n" else "Tab" for c in chunk]
                cmd = ["xdotool", "key", "--clearmodifiers", "--delay", "1", *keys]
            else:
                cmd = ["xdotool", "type", "--clearmodifiers", "--delay", "1", "--", chunk]
            subprocess.run(cmd, check=True, timeout=max(.001, end - time.monotonic()))
    elif args.action == "scroll":
        if not 1 <= abs(args.steps) <= 100:
            raise ValueError("expected 1 to 100 wheel steps")
        output("xdotool", "click", "--repeat", str(abs(args.steps)), "--delay", "25",
               "4" if args.steps > 0 else "5")
    else:
        width, height = map(int, output("xdotool", "getdisplaygeometry").split())
        points = [(args.x, args.y)]
        if args.action == "drag":
            points.append((args.end_x, args.end_y))
        if any(not (0 <= x < width and 0 <= y < height) for x, y in points):
            raise ValueError("pointer outside active display")
        output("xdotool", "mousemove", str(args.x), str(args.y))
        if args.action == "drag":
            try:
                output("xdotool", "mousedown", "1", "sleep", "0.1",
                       "mousemove", str(args.end_x), str(args.end_y), "sleep", "0.1")
            finally:
                output("xdotool", "mouseup", "1")
        elif args.action != "move":
            output("xdotool", "click", "--repeat", "2" if args.action == "double" else "1",
                   "--delay", "90", str(args.button))


def request_application(name):
    # The long-lived service owns the application. The short SDK command may
    # exit (and have its own process group collected) without killing the app.
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
        conn.settimeout(11 if name == "chromium" else 8)
        conn.connect(str(SESSION / "applications.sock"))
        conn.sendall(name.encode("ascii") + b"\n")
        conn.shutdown(socket.SHUT_WR)
        with conn.makefile("rb") as reply:
            if reply.readline(8) != b"ok\n":
                raise RuntimeError(f"could not open {name}")


def service_application(listener, apps, log):
    try:
        conn, _ = listener.accept()
    except TimeoutError:
        return
    with conn:
        conn.settimeout(1)
        try:
            with conn.makefile("rb") as request:
                name = request.readline(16).removesuffix(b"\n").decode("ascii")
            if name not in APPLICATIONS:
                return
            child = apps.get(name)
            if child is None or child.poll() is not None:
                if name == "firefox":
                    profile = SESSION / "firefox"
                    profile.mkdir(mode=0o700, exist_ok=True)
                    (profile / "user.js").write_text(
                        'user_pref("network.proxy.type", 1);\n'
                        'user_pref("network.proxy.socks", "127.0.0.1");\n'
                        'user_pref("network.proxy.socks_port", 1080);\n'
                        'user_pref("network.proxy.socks_version", 5);\n'
                        'user_pref("network.proxy.socks_remote_dns", true);\n'
                    )
                child = apps[name] = subprocess.Popen(APPLICATIONS[name], stdout=log, stderr=log)
            until = time.monotonic() + (8 if name == "chromium" else 4)
            while time.monotonic() < until and child.poll() is None:
                match = subprocess.run(["xdotool", "search", "--onlyvisible", "--pid", str(child.pid)],
                                       stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=1)
                if match.returncode == 0 and match.stdout.splitlines():
                    xid = str(int(match.stdout.splitlines()[-1]))
                    output("xdotool", "windowactivate", "--sync", xid)
                    conn.sendall(b"ok\n")
                    return
                time.sleep(.05)
        except (OSError, UnicodeError, ValueError, subprocess.SubprocessError):
            return


def serve(size):
    SESSION.mkdir(mode=0o700)
    if SHARED_DISPLAY:
        SESSION.chmod(0o2750)
        # gVisor's empty /tmp does not have the system X11 sockets directory.
        x11 = Path("/tmp/.X11-unix")
        x11.mkdir(exist_ok=True)
        if x11.is_symlink() or x11.stat().st_uid != os.getuid():
            raise RuntimeError("untrusted display directory")
        x11.chmod(0o1777)
    processes = []
    apps = {}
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
            if SHARED_DISPLAY:
                auth.chmod(0o640)
            launch("dbus-daemon", "--session", "--nofork", "--nopidfile",
                   "--address=" + os.environ["DBUS_SESSION_BUS_ADDRESS"])
            launch("Xvfb", DISPLAY, "-screen", "0", size + "x24", "-nolisten", "tcp",
                   "-noreset", "-auth", str(auth), "-extension", "MIT-SHM")
            wait_for(lambda: output("xdpyinfo", "-display", DISPLAY))
            launch("xfwm4", "--compositor=off")
            wait_for(wm_ready)
            launch("xfdesktop")
            # SDK actions move the X pointer independently of x11vnc. A browser
            # click at its previous coordinates must land there, not at the SDK's last position.
            launch("x11vnc", "-display", DISPLAY, "-auth", str(auth), "-listen", "127.0.0.1",
                   "-no6", "-rfbportv6", "0", "-rfbport", "5900", "-noshm", "-nopw", "-forever", "-shared",
                   "-noremote", "-novncconnect", "-noclipboard", "-always_inject")
            # Desktop readiness is independent of any user application.
            wait_for(banner)
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
                listener.bind(str(SESSION / "applications.sock"))
                if SHARED_DISPLAY:
                    (SESSION / "applications.sock").chmod(0o660)
                listener.listen(4)
                listener.settimeout(.2)
                print(json.dumps({"ready": True}), flush=True)
                while not (SESSION / "stop").exists():
                    check_services()
                    service_application(listener, apps, log)
    except Exception:
        log_path = SESSION / "services.log"
        if log_path.exists():
            print(log_path.read_bytes()[-4000:].decode(errors="replace"), file=sys.stderr)
        raise
    finally:
        for child in [*apps.values(), *reversed(processes)]:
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


def browser_action(request):
    """Attach only to Chromium's local page. No CDP socket leaves the VM."""
    import base64
    import http.client
    from urllib.parse import urlsplit
    import websocket

    action = request["action"]
    if action not in {"goto", "text", "click", "fill", "snapshot", "screenshot"}:
        raise ValueError("unsupported browser action")
    # Share the SDK command's budget between opening the first window,
    # discovering the page and executing one operation. Never replay an action.
    deadline = time.monotonic() + 25
    request_application("chromium")
    while True:
        try:
            port = int((SESSION / "chromium/DevToolsActivePort").read_text().splitlines()[0])
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
            try:
                conn.request("GET", "/json/list")
                pages = json.loads(conn.getresponse().read(1024 * 1024))
            finally:
                conn.close()
            target = next(page["id"] for page in pages if page["type"] == "page")
            if not re.fullmatch("[a-zA-Z0-9_-]{1,128}", target):
                raise ValueError("invalid Chromium page identity")
            break
        except (OSError, StopIteration, IndexError, http.client.HTTPException):
            if time.monotonic() > deadline:
                raise
            time.sleep(.1)

    ws = websocket.create_connection(f"ws://127.0.0.1:{port}/devtools/page/{target}",
                                     timeout=8, suppress_origin=True)
    sequence = 0

    def call(method, **params):
        nonlocal sequence
        sequence += 1
        ws.send(json.dumps({"id": sequence, "method": method, "params": params}))
        while time.monotonic() <= deadline:
            ws.settimeout(max(.01, deadline - time.monotonic()))
            reply = json.loads(ws.recv())
            if reply.get("id") == sequence:
                if "error" in reply or "exceptionDetails" in reply.get("result", {}):
                    raise RuntimeError("Chromium rejected the browser operation")
                return reply["result"]
        raise TimeoutError("Chromium did not reply")

    def evaluate(expression):
        return call("Runtime.evaluate", expression=expression, returnByValue=True,
                    userGesture=True)["result"].get("value")

    try:
        if action == "goto":
            url = request["url"]
            parsed = urlsplit(url)
            if parsed.scheme not in {"http", "https"} or not parsed.hostname or parsed.username is not None:
                raise ValueError("expected an HTTP(S) URL without credentials")
            call("Page.enable")
            page = call("Page.navigate", url=url)
            if page.get("errorText"):
                raise RuntimeError("navigation failed")
            if "loaderId" in page:
                while True:
                    frame = call("Page.getFrameTree")["frameTree"]["frame"]
                    if frame.get("loaderId") == page["loaderId"] and evaluate("document.readyState") != "loading":
                        break
                    time.sleep(.1)
            value = evaluate("location.href")
        elif action == "screenshot":
            sys.stdout.buffer.write(base64.b64decode(call("Page.captureScreenshot", format="png")["data"], validate=True))
            return
        elif action == "snapshot":
            value = evaluate("""({url:location.href,title:document.title,
              text:document.body.innerText.slice(0,32768),
              controls:[...document.querySelectorAll('a,button,input,select,textarea,[role=button]')]
                .slice(0,200).map(e=>({tag:e.tagName,id:e.id.slice(0,100),
                  name:(e.getAttribute('aria-label')||e.innerText||e.placeholder||'').slice(0,160)}))})""")
        else:
            selector = json.dumps(request["selector"])
            # Resolve a unique element in the page, passing user strings as JSON literals.
            operation = {
                "click": "e.click(); return true",
                "text": "return e.innerText.slice(0,65536)",
                "fill": """if (!['INPUT','TEXTAREA'].includes(e.tagName) || e.disabled || e.readOnly)
                            throw Error(); e.focus(); e.value = """ + json.dumps(request.get("value", "")) + """;
                            e.dispatchEvent(new Event('input',{bubbles:true}));
                            e.dispatchEvent(new Event('change',{bubbles:true})); return true""",
            }[action]
            value = evaluate(f"""(()=>{{const list=document.querySelectorAll({selector});
              if(list.length!==1) throw Error(); const e=list[0]; {operation} }})()""")
        print(json.dumps({"result": value}))
    finally:
        ws.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="action", required=True)
    modes.add_parser("serve").add_argument("--size", choices=SCREENS, default=SCREENS[0])
    for name in ("observe", "stop"):
        modes.add_parser(name)
    for name in ("seed", "append"):
        modes.add_parser(name).add_argument("text")
    modes.add_parser("screenshot").add_argument("--region", nargs=4, type=int)
    modes.add_parser("launch").add_argument("app", choices=sorted(APPLICATIONS))
    modes.add_parser("browser").add_argument("request", type=json.loads)
    modes.add_parser("key").add_argument("chord")
    for name in ("type", "write"):
        modes.add_parser(name).add_argument("text")
    modes.add_parser("scroll").add_argument("steps", type=int)
    for name in ("click", "double", "move", "drag"):
        pointer = modes.add_parser(name)
        pointer.add_argument("x", type=int)
        pointer.add_argument("y", type=int)
        if name == "drag":
            pointer.add_argument("end_x", type=int)
            pointer.add_argument("end_y", type=int)
        elif name != "move":
            pointer.add_argument("button", type=int, choices=(1, 2, 3))
    args = parser.parse_args()
    uid = os.getuid()
    if os.geteuid() != uid or (uid != 1000 and not (SHARED_DISPLAY and 23000 <= uid < 23004 and os.getegid() == 1000)):
        parser.error("run as a sandbox workload user")
    os.umask(0o077)
    os.environ.update(DISPLAY=DISPLAY, HOME=str(SESSION), XDG_RUNTIME_DIR=str(SESSION),
                      XAUTHORITY=str(SESSION / "Xauthority"), GSETTINGS_BACKEND="memory",
                      DBUS_SESSION_BUS_ADDRESS=f"unix:path={SESSION}/bus", LANG="C.UTF-8")
    if SHARED_DISPLAY:
        endpoint = os.environ.get("HTTPS_PROXY")
        if endpoint == "http://127.0.0.1:31808":
            APPLICATIONS["chromium"] = tuple("--proxy-server=" + endpoint if v.startswith("--proxy-server=") else v for v in APPLICATIONS["chromium"])
    if args.action == "serve":
        serve(args.size)
    elif args.action == "screenshot":
        take_screenshot(args.region)
    elif args.action == "launch":
        request_application(args.app)
    elif args.action == "browser":
        browser_action(args.request)
    elif args.action in {"key", "type", "write", "click", "double", "move", "drag", "scroll"}:
        send_input(args)
    elif args.action == "stop":
        (SESSION / "stop").touch(exist_ok=False)
    elif args.action == "observe":
        print(json.dumps(observe()))
    else:
        print(json.dumps(edit(args.action, args.text)))


if __name__ == "__main__":
    main()
