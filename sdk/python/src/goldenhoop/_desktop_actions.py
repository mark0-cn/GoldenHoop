"""Fixed commands for the optional, unprivileged local Firecracker desktop helper."""
from ._protocol import Command, ProtocolError, RunOutput

HELPER = "/usr/local/bin/goldenhoop-desktop"
FRAME_LIMIT = 4 * 1024 * 1024
SCREENS = ("1024x768", "1280x720", "1600x900")
_KEYS = frozenset("Return Escape Tab BackSpace Delete Insert Home End Left Right Up Down Page_Up Page_Down space".split()) | {f"F{i}" for i in range(1, 13)}


def command(args: list[str], seconds: int | None = None, limit: int = 4096) -> Command:
    if seconds is None:
        seconds = 30 if args and args[0] == "browser" else 15
    return Command([HELPER, *args], timeout_seconds=seconds, max_output_bytes=limit)


def display_args(size: str) -> list[str]:
    if size not in SCREENS:
        raise ProtocolError("unsupported desktop resolution")
    return ["serve"] if size == SCREENS[0] else ["serve", "--size", size]


def service(record: dict, seconds: int, size: str = SCREENS[0]) -> Command:
    if type(seconds) is not int or not 1 <= seconds <= 86400:
        raise ProtocolError("invalid desktop service timeout")
    if (record.get("profile"), record.get("state"), record.get("desired_state")) != ("local-firecracker", "running", "running"):
        raise ProtocolError("desktop service requires a running local Firecracker sandbox")
    return command(display_args(size), seconds, 16384)


def key_args(chord: str) -> list[str]:
    if not isinstance(chord, str):
        raise ProtocolError("unsupported desktop key or chord")
    parts = chord.split("+")
    key = parts[-1]
    mods = [p.lower() for p in parts[:-1]]
    if (len(parts) > 4 or len(set(mods)) != len(mods)
            or any(p not in ("ctrl", "alt", "shift", "super") for p in mods)
            or not (key in _KEYS or (len(key) == 1 and key.isascii() and key.isalnum()))):
        raise ProtocolError("unsupported desktop key or chord")
    return ["key", chord]


def type_args(text: str, multiline: bool = False) -> list[str]:
    allowed = "\n\t" if multiline else ""
    try:
        valid = isinstance(text, str) and 1 <= len(text.encode()) <= 1024 and not any(
            (ord(c) < 32 and c not in allowed) or 127 <= ord(c) <= 159 for c in text)
    except UnicodeEncodeError:
        valid = False
    if not valid:
        raise ProtocolError("invalid input or more than 1024 UTF-8 bytes")
    return ["write" if multiline else "type", "--", text]


def pointer_args(action: str, x: int, y: int, *extra: int) -> list[str]:
    coords = (x, y, *extra)
    if any(type(v) is not int for v in coords) or not (0 <= x < 1600 and 0 <= y < 900):
        raise ProtocolError("invalid pointer coordinates")
    if action == "drag" and len(extra) == 2:
        pointer_args("move", *extra)
    elif action in ("click", "double") and len(extra) == 1 and 1 <= extra[0] <= 3:
        pass
    elif action != "move" or extra:
        raise ProtocolError("invalid pointer action")
    return [action, *map(str, coords)]


def scroll_args(steps: int) -> list[str]:
    if type(steps) is not int or not 1 <= abs(steps) <= 100:
        raise ProtocolError("expected 1 to 100 wheel steps")
    return ["scroll", str(steps)]


def frame_args(region: tuple[int, int, int, int] | None) -> list[str]:
    if region is None:
        return ["screenshot"]
    if not isinstance(region, tuple) or len(region) != 4 or any(type(v) is not int for v in region):
        raise ProtocolError("expected a screenshot rectangle (x, y, width, height)")
    x, y, width, height = region
    if min(x, y) < 0 or min(width, height) < 1 or x + width > 1600 or y + height > 900:
        raise ProtocolError("invalid screenshot rectangle")
    return ["screenshot", "--region", *map(str, region)]


def click_args(x: int, y: int, button: int) -> list[str]:
    if any(type(i) is not int for i in (x,y,button)) or not (0 <= x < 1024 and 0 <= y < 768 and 1 <= button <= 3):
        raise ProtocolError("desktop click is outside the supported display or button range")
    return ["click", str(x), str(y), str(button)]


def app_args(app: str) -> list[str]:
    if app not in ("mousepad", "xterm", "chromium", "firefox"):
        raise ProtocolError("unsupported desktop application")
    return ["launch", app]


def output(run: RunOutput) -> bytes:
    e = run.execution
    if (e.get("state") != "succeeded" or type(e.get("exit_code")) is not int or e["exit_code"] != 0
            or e.get("output_truncated") is not False):
        raise ProtocolError(f"desktop helper execution {e.get('id')} failed or its output was truncated")
    return run.stdout


def png(source: bytes, region: tuple[int, int, int, int] | None = None) -> bytes:
    width, height = int.from_bytes(source[16:20], "big"), int.from_bytes(source[20:24], "big")
    matches = (width, height) == region[2:] if region else f"{width}x{height}" in SCREENS
    if (not 45 <= len(source) <= FRAME_LIMIT or not source.startswith(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR")
            or not matches
            or not source.endswith(b"\x00\x00\x00\x00IEND\xaeB\x60\x82")):
        raise ProtocolError("desktop helper returned an incomplete or unexpected PNG")
    return source
