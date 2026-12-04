"""Optional CPU sampling for the manual installed-host benchmark (never a measurement input)."""

from collections import Counter
from contextlib import ExitStack
from dataclasses import dataclass
import hashlib
import os
from pathlib import Path, PurePosixPath
import re
import signal
import subprocess
import tempfile
import time
import xml.etree.ElementTree as ET


ROLES = ("api", "worker")
SCENARIOS = ("burst", "steady", "agent")
DAEMON = PurePosixPath("/usr/local/libexec/goldenhoop/goldenhoopd")
SVG_NS = "http://www.w3.org/2000/svg"
MAX_SVG = 8 * 1024 * 1024
WINDOW = 110  # perf's own sleep exits even if replay is draining slow sandboxes.


class Unavailable(Exception):
    """Only fixed, public-safe diagnostic messages may be used here."""


class QualityError(Unavailable):
    def __init__(self, stats):
        self.stats = stats
        causes = ", ".join(f"{key}={n}" for key, n in stats["unknown_leaf_reasons"].items())
        super().__init__(
            f"insufficient usable stacks ({stats['samples']} samples, {stats['unknown_leaf_samples']} unknown leaves, "
            f"{stats['lost_samples']} lost, {stats['project_samples']} with GoldenHoop symbols, "
            f"{stats['multi_frame_samples']} with callers" + (f"; {causes}" if causes else "") + ")")


def command(*args, timeout=20, stdout=subprocess.PIPE):
    proc = subprocess.run(args, stdout=stdout, stderr=subprocess.PIPE, timeout=timeout, check=False)
    if proc.returncode:
        raise Unavailable(f"{args[0]} {args[1]} failed: {diagnosis(proc.stderr)}")
    return proc.stdout


def diagnosis(stderr):
    message = stderr.lower()
    if any(s in message for s in (b"permission", b"not permitted", b"perf_event_paranoid", b"access denied")):
        return "runner denied access to sampling"
    if b"not found" in message or b"not supported" in message:
        return "runner tooling or kernel support unavailable"
    return "unable to collect or decode user stacks"


@dataclass(frozen=True)
class Identity:
    pid: int
    start_ticks: int
    inode: int
    build_id: str
    binary_sha256: str


def identity(role):
    unit = f"goldenhoop-{role}.service"
    props = dict(line.split("=", 1) for line in command(
        "systemctl", "show", unit, "--property=ActiveState,MainPID").decode().splitlines())
    pid = int(props["MainPID"])
    if props["ActiveState"] != "active" or pid < 2:
        raise Unavailable(f"{unit} is not active")
    proc = Path(f"/proc/{pid}")
    exe = proc / "exe"
    if not exe.samefile(DAEMON) or role.encode() not in (proc / "cmdline").read_bytes().split(b"\x00")[1:]:
        raise Unavailable(f"{unit} process identity does not match the installed role")
    # A comm in parentheses may itself contain spaces or a right parenthesis.
    ticks = int((proc / "stat").read_text().rsplit(")", 1)[1].split()[19])
    build = re.search(rb"Build ID:\s*([0-9a-f]{16,128})\b", command("readelf", "-n", str(exe)))
    if not build:
        raise Unavailable("installed daemon has no readable ELF build ID")
    sha = hashlib.sha256()
    with exe.open("rb") as binary:
        for block in iter(lambda: binary.read(1024 * 1024), b""):
            sha.update(block)
        inode = os.fstat(binary.fileno()).st_ino
    return Identity(pid, ticks, inode, build[1].decode(), sha.hexdigest())


def stop(recorder):
    if recorder.poll() is None:
        # perf and its dedicated sleep are isolated from the harness and service.
        try:
            os.killpg(recorder.pid, signal.SIGINT)
        except ProcessLookupError:
            pass
    try:
        return recorder.wait(timeout=8)
    except subprocess.TimeoutExpired:
        os.killpg(recorder.pid, signal.SIGKILL)
        recorder.wait()
        raise Unavailable("sampling did not stop cleanly")


def record(role, ident, temp, stack):
    path = temp / f"{role}.perf.data"
    log = stack.enter_context((temp / (role + ".log")).open("w+b"))
    # No process names, system-wide sampling, child tasks, or persistent perf build-ID cache.
    read_fd, write_fd = os.pipe()
    ack_read, ack_write = os.pipe()
    with os.fdopen(read_fd, "rb") as source, os.fdopen(ack_write, "wb") as sink:
        control = stack.enter_context(os.fdopen(write_fd, "wb", buffering=0))
        ack = stack.enter_context(os.fdopen(ack_read, "rb", buffering=0))
        proc = subprocess.Popen(
            ["perf", "record", "--no-inherit", "--no-buildid-cache", "-F", "99", "-e", "cpu-clock:u",
             "--call-graph", "dwarf,8192", "-p", str(ident.pid), "-D", "-1",
             f"--control=fd:{source.fileno()},{sink.fileno()}", "-o", str(path), "--", "sleep", str(WINDOW)],
            pass_fds=(source.fileno(), sink.fileno()), stdout=subprocess.DEVNULL, stderr=log, start_new_session=True)
        stack.callback(stop, proc)
    # Wait for an actual perf event enable acknowledgement, not a guessed startup delay.
    import select
    try:
        control.write(b"enable\n")
        ready = select.select([ack], [], [], 5)[0] and ack.read(32).rstrip(b"\0\n") == b"ack"
    except BrokenPipeError:
        ready = False
    if not ready:
        log.seek(0)
        raise Unavailable(f"{role}: {diagnosis(log.read(8192))}")
    return proc


HEADER = re.compile(r"\s*(\d+)/(\d+)\s+cpu-clock:u:\s*(.*)")
FRAME = re.compile(r"\s*(?:0x)?[a-fA-F0-9]+\s+(.+)\s+\(([^()]*(?: \(deleted\))?)\)\s*")
# Rust v0 includes closure indices, array lengths and patterns, e.g. {closure#0}, [u8; 32].
# Check the whole name for paths/control characters, even when its display label is shortened.
SYMBOL = re.compile(r"[A-Za-z0-9_.$:@<>{}()\[\], ~&*'+!=?#;%|^\-]+")
ADDRESS = re.compile(r"(?<![A-Za-z0-9_])0[xX][a-fA-F0-9]+\b")
UNKNOWN_SYMBOL = re.compile(r"(?:0[xX])?[a-fA-F0-9]+|\[unknown\]|<unknown>|\(null\)|\?+")
UNKNOWN_DSOS = frozenset(("", "[unknown]", "<unknown>", "(null)", "??"))
DAEMON_DSOS = (str(DAEMON), DAEMON.name)


def describe_frame(symbol, dso):
    """Separate a missing ELF symbol from a display label withheld for privacy."""
    symbol = re.sub(r"\+0[xX][0-9a-fA-F]+$", "", symbol.strip())
    if not symbol or UNKNOWN_SYMBOL.fullmatch(symbol):
        if dso in UNKNOWN_DSOS:
            reason = "unmapped"
        elif dso in DAEMON_DSOS:
            reason = "daemon_no_symbol"
        elif re.fullmatch(r"libc(?:\.so\.6|-[0-9.]+\.so)", dso.rsplit("/", 1)[-1]):
            reason = "libc_no_symbol"
        else:
            reason = "shared_object_no_symbol"
        return "[unknown]", reason, False
    if not SYMBOL.fullmatch(symbol) or ADDRESS.search(symbol):
        return "[unknown]", "redacted_name", False
    project = dso in DAEMON_DSOS and "goldenhoop" in symbol.lower()
    symbol = re.sub(r"::h[0-9a-f]{16}$", "", symbol)
    if len(symbol) > 250:
        # Keep distinct monomorphizations distinct even if the common prefix is very long.
        suffix = hashlib.sha256(symbol.encode("ascii")).hexdigest()[:12]
        symbol = symbol[:235] + "..." + suffix
    return symbol, None, project


def stacks(lines, pid):
    counts = Counter()
    lost = project = multi = max_depth = 0
    reasons = Counter()
    frames = None
    has_project = False
    leaf_reason = None

    def finish():
        nonlocal project, multi, max_depth
        if frames is not None:
            if not frames:
                reasons["empty_stack"] += 1
            elif leaf_reason is not None:
                reasons[leaf_reason] += 1
            chain = frames or ["[unknown]"]
            project += has_project
            multi += len(frames) > 1
            max_depth = max(max_depth, len(frames))
            counts[tuple(reversed(chain))] += 1

    for line in lines:
        if "PERF_RECORD_LOST" in line:
            match = re.search(r"\bPERF_RECORD_LOST\s+lost\s+(\d+)\s*$", line)
            if not match:
                raise Unavailable("unrecognized loss record")
            lost += int(match[1])
            continue
        match = HEADER.fullmatch(line.rstrip())
        if match:
            finish()
            # perf prints TGID/TID. Worker threads have a different TID but the same TGID.
            if int(match[1]) != pid or int(match[2]) < 1:
                raise Unavailable("sample belongs to an unexpected process")
            frames, has_project, leaf_reason = [], False, None
            line = match[3]
        if not line.strip():
            continue
        frame = FRAME.fullmatch(line.rstrip())
        if frame is None or frames is None:
            raise Unavailable("unexpected perf script format")
        if len(frames) < 128:
            name, reason, is_project = describe_frame(frame[1], frame[2])
            if not frames:
                leaf_reason = reason
            has_project |= is_project
            frames.append(name)
    finish()
    total = counts.total()
    stats = dict(samples=total, lost_samples=lost, unknown_leaf_samples=reasons.total(), project_samples=project,
                 multi_frame_samples=multi, max_depth=max_depth, unknown_leaf_reasons=dict(sorted(reasons.items())))
    if total < 30 or not project or not multi or reasons.total() > total / 2 or lost > total / 10:
        raise QualityError(stats)
    return counts, stats


def graph_title(role, scenario, commit, run_id, run_attempt, build_id):
    if (role not in ROLES or scenario not in SCENARIOS or not re.fullmatch("[a-f0-9]{40}", commit)
            or not re.fullmatch(r"[1-9]\d*", str(run_id)) or not re.fullmatch(r"[1-9]\d*", str(run_attempt))
            or not re.fullmatch("[a-f0-9]{16,128}", build_id)):
        raise ValueError("invalid profile identity")
    return f"GoldenHoop {role} | {scenario} | {commit} | run {run_id}/{run_attempt} | ELF {build_id}"


def render(counts, title):
    # One rectangle per stack prefix; siblings divide their parent's width by sample count.
    tree = {}
    for chain, count in counts.items():
        children = tree
        for label in chain:
            node = children.setdefault(label, [0, {}])
            node[0] += count
            children = node[1]
    height = max(map(len, counts)) * 18 + 42
    root = ET.Element("svg", xmlns=SVG_NS, viewBox=f"0 0 1280 {height}")
    ET.SubElement(root, "title").text = title
    ET.SubElement(root, "text", x="2", y="16", fill="#18463e").text = title.split(" | ", 2)[0] + " · user CPU samples"
    total = counts.total()
    scale = 1280 / total

    def draw(children, depth, x):
        for label, (count, more) in sorted(children.items()):
            width = count * scale
            if width >= 0.5:
                y = height - (depth + 1) * 18 - 1
                group = ET.SubElement(root, "g")
                ET.SubElement(group, "title").text = f"{label} ({count} samples, {count / total:.1%})"
                color = hashlib.sha256(label.encode()).digest()
                ET.SubElement(group, "rect", x=f"{x:.2f}", y=str(y), width=f"{max(.25, width-.4):.2f}",
                              height="17", fill=f"#{210+color[0]%45:02x}{118+color[1]%100:02x}56")
                chars = int((width - 5) / 9)
                if chars >= 3:
                    ET.SubElement(group, "text", x=f"{x+2:.2f}", y=str(y+13),
                                  fill="#262313").text = label[:chars]
                draw(more, depth+1, x)
            x += width
    draw(tree, 0, 0)
    return ET.tostring(root, encoding="utf-8")


def validate_svg(data, *, role, scenario, commit, run_id, run_attempt, build_id):
    """Only the static, self-contained graph vocabulary is safe to serve from Pages."""
    if (not data.startswith(b"<svg ") or len(data) > MAX_SVG
            or any(marker in data for marker in (b"<!", b"<?", b"\0"))):
        raise ValueError("unexpected SVG content")
    try:
        root = ET.fromstring(data)
    except ET.ParseError as exc:
        raise ValueError("invalid SVG") from exc
    ns = "{" + SVG_NS + "}"
    title = graph_title(role, scenario, commit, run_id, run_attempt, build_id)
    if (root.tag != ns + "svg" or root.findtext(ns + "title") != title or root.find(ns + "g") is None):
        raise ValueError("graph provenance or frames missing")
    allowed = {"svg": {"viewBox"}, "g": set(), "title": set(), "rect": {"x", "y", "width", "height", "fill"},
               "text": {"x", "y", "fill"}}
    for elem in root.iter():
        tag = elem.tag.removeprefix(ns)
        if elem.tag != ns + tag or tag not in allowed or set(elem.attrib) != allowed[tag]:
            raise ValueError("unexpected SVG element or attributes")
        for key, val in elem.attrib.items():
            pattern = {"fill": "#[0-9a-f]{6}", "viewBox": r"0 0 1280 [1-9][0-9]{0,3}"}.get(key, r"[0-9]{1,4}(?:\.[0-9]{1,2})?")
            if not re.fullmatch(pattern, val):
                raise ValueError("unexpected SVG attribute value")


def capture(scenario, output_dir, replay, *, run_id, run_attempt, commit, expected_binary_sha256=None):
    meta = dict(scenario=scenario, source_commit=commit, run_id=str(run_id), run_attempt=str(run_attempt))
    if scenario == "off":
        return dict(meta, status="disabled")
    installed = []
    try:
        if scenario not in SCENARIOS:
            raise Unavailable("unknown profiling scenario")
        if not re.fullmatch("[a-f0-9]{64}", expected_binary_sha256 or ""):
            raise Unavailable("verified benchmark daemon digest is missing")
        ids = {role: identity(role) for role in ROLES}
        if any(ident.binary_sha256 != expected_binary_sha256 for ident in ids.values()):
            raise Unavailable("service binary does not match the measured executable")
        if ids["api"].pid == ids["worker"].pid or ids["api"].build_id != ids["worker"].build_id:
            raise Unavailable("API and worker must be distinct processes of the same build")
        with tempfile.TemporaryDirectory(prefix="goldenhoop-perf-", dir=os.getenv("RUNNER_TEMP")) as name:
            temp = Path(name)
            started = time.monotonic()
            with ExitStack() as stack:
                recorders = {role: record(role, ids[role], temp, stack) for role in ROLES}
                try:
                    meta["replay_succeeded"] = replay(scenario, started + WINDOW) is True
                except Exception:
                    meta["replay_succeeded"] = False
                if not meta["replay_succeeded"]:
                    raise Unavailable("diagnostic workload or its cleanup failed")
                for role, proc in recorders.items():
                    if stop(proc) not in (0, -signal.SIGINT, 128+signal.SIGINT):
                        raise Unavailable(f"{role} recorder exited unsuccessfully")
            duration = round(min(WINDOW, time.monotonic()-started), 2)
            profiles, errors, diagnostics = {}, {}, {}
            for role, ident in ids.items():
                if identity(role) != ident:
                    raise Unavailable(f"{role} process or executable changed during sampling")
                raw = str(temp / f"{role}.perf.data")
                buildids = command("perf", "buildid-list", "-i", raw).decode().splitlines()
                if not any(line.split() == [ident.build_id, str(DAEMON)] for line in buildids):
                    raise Unavailable(f"{role} recorded binary does not match installed ELF build ID")
                with (temp / "symbols").open("w+", encoding="utf-8", errors="replace") as symbols:
                    command("perf", "script", "--show-lost-events", "--no-inline", "-i", raw, "-F",
                            "pid,tid,event,ip,sym,dso", stdout=symbols, timeout=120)
                    symbols.seek(0)
                    try:
                        counts, stats = stacks(symbols, ident.pid)
                    except QualityError as exc:
                        # Both recorders sampled the same replay. A quiet or poorly
                        # symbolized process does not invalidate its verified sibling.
                        errors[role] = str(exc)
                        diagnostics[role] = exc.stats
                        continue
                fields = dict(role=role, scenario=scenario, commit=commit, run_id=run_id,
                              run_attempt=run_attempt, build_id=ident.build_id)
                svg = render(counts, graph_title(**fields))
                validate_svg(svg, **fields)
                filename = role + ".svg"
                (temp / filename).write_bytes(svg)
                profiles[role] = dict(stats, file=filename, sha256=hashlib.sha256(svg).hexdigest(),
                                      build_id=ident.build_id, pid=ident.pid, start_ticks=ident.start_ticks,
                                      duration_seconds=duration)
            for row in profiles.values():
                target = Path(output_dir) / row["file"]
                with target.open("xb") as out:
                    installed.append(target)
                    out.write((temp / row["file"]).read_bytes())
        if not profiles:
            return dict(meta, status="unavailable", reason="neither process met the CPU profile quality threshold",
                        errors=errors, diagnostics=diagnostics)
        if errors:
            return dict(meta, status="partial", profiles=profiles, binary_sha256=expected_binary_sha256,
                        errors=errors, diagnostics=diagnostics)
        return dict(meta, status="ok", profiles=profiles, binary_sha256=expected_binary_sha256)
    except Exception as exc:
        for path in installed:
            path.unlink(missing_ok=True)
        if isinstance(exc, FileNotFoundError):
            reason = "required runner tool, service or process is missing"
        elif isinstance(exc, PermissionError):
            reason = "runner denied access to service identity or sampling"
        else:
            reason = str(exc) if isinstance(exc, Unavailable) else f"profiling unavailable ({type(exc).__name__})"
        return dict(meta, status="unavailable", reason=reason)
