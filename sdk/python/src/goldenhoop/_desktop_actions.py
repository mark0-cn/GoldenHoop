"""Fixed commands for the optional, unprivileged local Firecracker desktop helper."""
from ._protocol import Command, ProtocolError, RunOutput

HELPER = "/usr/local/bin/goldenhoop-desktop"
FRAME_LIMIT = 4 * 1024 * 1024
_KEYS = frozenset("Return Escape Tab BackSpace Delete Insert Home End Left Right Up Down Page_Up Page_Down space".split()) | {f"F{i}" for i in range(1, 13)}


def command(args: list[str], seconds: int = 15, limit: int = 4096) -> Command:
    return Command([HELPER, *args], timeout_seconds=seconds, max_output_bytes=limit)


def service(record: dict, seconds: int) -> Command:
    if type(seconds) is not int or not 1 <= seconds <= 86400:
        raise ProtocolError("invalid desktop service timeout")
    if (record.get("profile"), record.get("state"), record.get("desired_state")) != ("local-firecracker", "running", "running"):
        raise ProtocolError("desktop service requires a running local Firecracker sandbox")
    return command(["serve"], seconds, 16384)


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


def type_args(text: str) -> list[str]:
    try:
        valid = isinstance(text, str) and 1 <= len(text.encode()) <= 1024 and not any(
            ord(c) < 32 or 127 <= ord(c) <= 159 for c in text)
    except UnicodeEncodeError:
        valid = False
    if not valid:
        raise ProtocolError("expected a nonempty single line of at most 1024 UTF-8 bytes")
    return ["type", "--", text]


def click_args(x: int, y: int, button: int) -> list[str]:
    if any(type(i) is not int for i in (x,y,button)) or not (0 <= x < 1024 and 0 <= y < 768 and 1 <= button <= 3):
        raise ProtocolError("desktop click is outside the supported display or button range")
    return ["click", str(x), str(y), str(button)]


def app_args(app: str) -> list[str]:
    if app not in ("mousepad", "xterm"):
        raise ProtocolError("unsupported desktop application")
    return ["launch", app]


def output(run: RunOutput) -> bytes:
    e = run.execution
    if (e.get("state") != "succeeded" or type(e.get("exit_code")) is not int or e["exit_code"] != 0
            or e.get("output_truncated") is not False):
        raise ProtocolError(f"desktop helper execution {e.get('id')} failed or its output was truncated")
    return run.stdout


def png(source: bytes) -> bytes:
    if (not 45 <= len(source) <= FRAME_LIMIT or not source.startswith(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR")
            or source[16:24] != bytes.fromhex("0000040000000300")
            or not source.endswith(b"\x00\x00\x00\x00IEND\xaeB\x60\x82")):
        raise ProtocolError("desktop helper returned an incomplete or unexpected PNG")
    return source
