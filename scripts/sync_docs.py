#!/usr/bin/env python3
"""Check or update the Markdown copies of GoldenHoop's quickstart snippets."""

import argparse
import re
from dataclasses import dataclass
from pathlib import Path


PYTHON = "docs/quickstart.md"
RUST = "docs/quickstart-rust.md"
SOURCES = {
    PYTHON: {
        "compose-start": "bash", "compose-client": "bash",
        "service-load": "bash", "service-start": "bash", "service-profiles": "bash",
        "python-install": "bash", "python-example": "python", "python-run": "bash",
        "cli-run": "bash", "service-finish": "bash",
    },
    RUST: {
        "rust-project": "bash", "rust-manifest": "toml", "rust-example": "rust",
        "rust-run": "bash", "expected-output": "text",
    },
}
README_IDS = {"python-example", "python-run", "rust-example", "rust-run", "expected-output"}
INCLUDES = {
    PYTHON: {"expected-output"},
    "docs/quickstart.zh-CN.md": SOURCES[PYTHON].keys() | {"expected-output"},
    "docs/quickstart-rust.zh-CN.md": SOURCES[RUST].keys(),
    "README.md": README_IDS,
    "README.zh-CN.md": README_IDS,
}
MARKER = re.compile(r"<!-- snippet:(source|include) ([a-z][a-z0-9-]*) -->")
MARKER_PREFIX = re.compile(r"\s*<!--\s*/?snippet\b")
FENCE = re.compile(r" {0,3}(`{3,}|~{3,}).*")
FENCE_END = re.compile(r" {0,3}(`{3,}|~{3,})[ \t]*")
END = "<!-- /snippet -->"
WRITE = "python scripts/sync_docs.py --write"


@dataclass(frozen=True)
class Region:
    start: int  # first line of the fenced block
    end: int  # first line after the fenced block
    code: str
    fenced: str


def parse(path, text):
    lines = text.splitlines(keepends=True)
    sources = SOURCES.get(path, {})
    expected = {**dict.fromkeys(INCLUDES.get(path, ()), "include"), **dict.fromkeys(sources, "source")}
    regions = {}
    i = 0
    while i < len(lines):
        line = lines[i].rstrip("\n")
        i += 1
        marker = MARKER.fullmatch(line)
        if not marker:
            if MARKER_PREFIX.match(line):
                raise ValueError(f"{path}:{i}: unexpected snippet marker: {line}")
            # An unmarked example can itself demonstrate the marker syntax.
            if fence := FENCE.fullmatch(line):
                while i < len(lines):
                    end = FENCE_END.fullmatch(lines[i].rstrip("\n"))
                    i += 1
                    if end and end[1].startswith(fence[1]):
                        break
            continue
        role, name = marker.groups()
        where = f"{path}:{i}: {name}"
        if expected.get(name) != role or name in regions:
            raise ValueError(f"{where}: unexpected or duplicate {role} marker")
        start = i
        fence = re.fullmatch(r"```([a-z][a-z0-9+-]*)\n", lines[i]) if i < len(lines) else None
        if not fence or (role == "source" and fence[1] != sources[name]):
            raise ValueError(f"{where}: expected a fenced {sources.get(name, 'code')} block")
        i += 1
        while i < len(lines) and lines[i].rstrip("\n") != "```":
            if MARKER_PREFIX.match(lines[i]):
                raise ValueError(f"{where}: missing closing fence before line {i + 1}")
            i += 1
        if i + 1 >= len(lines) or lines[i + 1].rstrip("\n") != END:
            raise ValueError(f"{where}: expected a closing fence followed by {END}")
        regions[name] = Region(start, i + 1, "".join(lines[start + 1:i]), "".join(lines[start:i + 1]))
        i += 2
    missing = expected.keys() - regions.keys()
    if missing:
        raise ValueError(f"{path}: missing snippet markers: {', '.join(sorted(missing))}")
    return lines, regions


def source_blocks_from_text(by_path: dict[str, str]) -> dict[str, str]:
    """Read canonical blocks from a checkout or from Git blobs for CI comparison."""
    blocks = {}
    for path, names in SOURCES.items():
        if path not in by_path:
            raise ValueError(f"missing snippet source: {path}")
        _, regions = parse(path, by_path[path])
        blocks.update({name: regions[name].code for name in names})
    return blocks


def source_blocks(root: Path) -> dict[str, str]:
    """Return the named examples from the English guides, without their fences."""
    return source_blocks_from_text({path: (root / path).read_text(encoding="utf-8") for path in SOURCES})


def sync(root: Path, write: bool = False):
    """Validate all regions before replacing changed includes in any file."""
    docs = {path: parse(path, (root / path).read_text(encoding="utf-8")) for path in SOURCES | INCLUDES}
    sources = {name: (path, docs[path][1][name].fenced) for path, names in SOURCES.items() for name in names}
    changes = {}
    stale = []
    for path, names in INCLUDES.items():
        lines, regions = docs[path]
        # Apply from the end so earlier line offsets remain valid after edits.
        for name in sorted(names, key=lambda n: regions[n].start, reverse=True):
            region = regions[name]
            source, fenced = sources[name]
            if region.fenced != fenced:
                stale.append(f"{path}: {name} differs from {source}")
                lines[region.start:region.end] = [fenced]
                changes[path] = lines
    if stale and not write:
        raise ValueError("\n".join([*stale, f"Run `{WRITE}` to update the copies."]))
    for path, lines in changes.items():
        (root / path).write_text("".join(lines), encoding="utf-8", newline="\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="fail if a copy is out of date")
    mode.add_argument("--write", action="store_true", help="update the checked-in copies")
    try:
        sync(Path(__file__).resolve().parents[1], write=parser.parse_args().write)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
