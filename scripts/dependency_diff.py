"""Decide whether every semantic change in a dependency file is an ordinary update.

Input blobs are data, never imported or executed. Unknown formats go to review.
"""

import json
import re
import tomllib
from collections import defaultdict

VERSION = r"[0-9]+(?:\.[0-9]+){0,2}"
SHA256 = r"[a-f0-9]{64}"
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
DEPENDENCIES = ("dependencies", "dev-dependencies", "build-dependencies")


def numbers(value):
    if not re.fullmatch(VERSION, value):
        raise ValueError("unsupported version")
    return tuple(map(int, value.split(".")))


def upgrade(old, new):
    a, b = numbers(old), numbers(new)
    return len(a) == len(b) and a[0] == b[0] and a < b


def same(a, b):
    # TOML booleans, floats and integers must stay distinct (True == 1 in Python).
    return json.dumps(a, sort_keys=True, allow_nan=False) == json.dumps(b, sort_keys=True, allow_nan=False)


def cargo_tables(data):
    for prefix in [(), ("workspace",), *(("target", name) for name in data.get("target", {}))]:
        block = data
        for key in prefix:
            block = block.get(key, {})
        for key in DEPENDENCIES:
            if key in block:
                yield prefix + (key,), block[key]


def cargo_manifest(old, new):
    changed = False
    for path, entries in cargo_tables(old):
        other = new
        for key in path:
            other = other[key]
        for name, left in entries.items():
            right = other[name]
            if same(left, right):
                continue
            if isinstance(left, dict):
                if {"path", "git", "registry", "workspace"} & left.keys():
                    return False
                a, b = left["version"], right["version"]
            else:
                a, b = left, right
            pattern = rf"([=~^]?)({VERSION})"
            x, y = re.fullmatch(pattern, a), re.fullmatch(pattern, b)
            if not x or not y or x[1] != y[1] or not upgrade(x[2], y[2]):
                return False
            if isinstance(left, dict):
                left["version"] = b
            else:
                entries[name] = b
            changed = True
    return changed and same(old, new)


def packages(lock):
    groups = defaultdict(dict)
    for item in lock.pop("package"):
        group = groups[item["name"], item.get("source")]
        if item["version"] in group:
            raise ValueError("duplicate package")
        group[item["version"]] = item
    return groups


def registry_references(groups):
    aliases = {}
    for (name, source), versions in groups.items():
        for version, package in versions.items():
            approved = source == CRATES_IO and re.fullmatch(SHA256, package.get("checksum", ""))
            for ref in (name, f"{name} {version}"):
                aliases[ref] = bool(approved) if ref not in aliases else False
    return {ref for ref, approved in aliases.items() if approved}


def cargo_lock(old, new):
    left, right = packages(old), packages(new)
    if not same(old, new) or left.keys() != right.keys():
        return False
    refs = {}
    upgraded = set()
    for (name, source), previous in left.items():
        current = right[name, source]
        removed, added = previous.keys() - current.keys(), current.keys() - previous.keys()
        if not (removed or added):
            continue
        if source != CRATES_IO or len(removed) != 1 or len(added) != 1:
            return False
        a, = removed
        b, = added
        package = previous.pop(a)
        checksum = current[b]["checksum"]
        if not upgrade(a, b) or not re.fullmatch(SHA256, checksum) or checksum == package["checksum"]:
            return False
        package.update(version=b, checksum=checksum)
        previous[b] = package
        refs[f"{name} {a}"] = f"{name} {b}"
        upgraded.add(((name, source), b))
    # A resolved version may also occur on dependency edges in *other* packages.
    # An upgraded crate may gain/drop an edge to an unambiguously known registry crate.
    # Dependencies of an unchanged crate must resolve to precisely the same identities.
    approved_refs = registry_references(left)
    for group, versions in left.items():
        for version, package in versions.items():
            other = right[group][version]
            before, after = package.pop("dependencies", []), other.pop("dependencies", [])
            if not isinstance(before, list) or not isinstance(after, list):
                return False
            original = {refs.get(dep, dep) for dep in before}
            revised = set(after)
            if len(original) != len(before) or len(revised) != len(after):
                return False
            changed = original ^ revised
            if changed and ((group, version) not in upgraded or not changed <= approved_refs):
                return False
            # A switch between two already-locked versions can jump majors without changing either package.
            if {ref.split()[0] for ref in original - revised} & {ref.split()[0] for ref in revised - original}:
                return False
            if not same(package, other):
                return False
    return bool(refs)


def python_requirement(old, new):
    pattern = rf"([A-Za-z0-9][A-Za-z0-9_.-]*)((?:(?:==|~=|>=|<=|>|<){VERSION})(?:,(?:==|~=|>=|<=|>|<){VERSION})*)"
    a, b = re.fullmatch(pattern, old), re.fullmatch(pattern, new)
    if not a or not b or a[1] != b[1]:
        return False
    left, right = a[2].split(","), b[2].split(",")
    if len(left) != len(right):
        return False
    for x, y in zip(left, right):
        if x == y:
            continue
        op = r"(==|~=|>=|<=|>|<)(.+)"
        p, q = re.fullmatch(op, x), re.fullmatch(op, y)
        if p[1] != q[1] or not upgrade(p[2], q[2]):
            return False
        # '<2.0' excludes every 2.x release. '<2.1' newly admits a different major.
        if p[1] == "<" and not any(numbers(p[2])[1:]):
            return False
    return True


def pyproject(old, new):
    changed = False
    for scope, field in [("project", "dependencies"), ("build-system", "requires")]:
        before = old.get(scope, {}).get(field, [])
        after = new.get(scope, {}).get(field, [])
        if not isinstance(before, list) or not isinstance(after, list) or len(before) != len(after):
            return False
        for i, (a, b) in enumerate(zip(before, after)):
            if a != b:
                if not python_requirement(a, b):
                    return False
                before[i] = b
                changed = True
    return changed and same(old, new)


FROM = re.compile(rf"FROM (rust|debian|ubuntu|alpine):([a-z0-9.-]+)@sha256:({SHA256})( AS [a-z0-9-]+)?")


def docker(before, after):
    if any("<<" in line or line.lower().startswith("# escape") for line in before):
        return False
    continued = False
    for a, b in zip(before, after):
        if a != b:
            x, y = FROM.fullmatch(a), FROM.fullmatch(b)
            if continued or not x or not y or x[1] != y[1] or x[4] != y[4] or x[3] == y[3]:
                return False
            if x[2] != y[2]:
                p, q = (re.fullmatch(rf"({VERSION})(-[a-z][a-z0-9-]*)?", tag) for tag in (x[2], y[2]))
                if not p or not q or p[2] != q[2] or not upgrade(p[1], q[1]):
                    return False
        if a.strip() and not a.lstrip().startswith("#"):
            continued = a.rstrip().endswith("\\")
    return True


USES = re.compile(rf"( +)(- )?uses: ([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*)@([a-f0-9]{{40}})(?: # v({VERSION}))?")


def action_file(path, before, after, action_updates):
    # Only the repository's canonical jobs.<job>.steps[*].uses (or runs.steps for composites).
    # Matching arbitrary 'uses:' text could mistake a shell heredoc or multiline value for YAML.
    workflow = path.startswith(".github/workflows/")
    step_indent = 6 if workflow else 4
    ancestry = {}
    for a, b in zip(before, after):
        if not a.strip() or a.lstrip().startswith("#"):
            if a != b:
                return False
            continue
        indent = len(a) - len(a.lstrip(" "))
        for depth in list(ancestry):
            if depth >= indent:
                del ancestry[depth]
        if a != b:
            x, y = USES.fullmatch(a), USES.fullmatch(b)
            if not x or not y or x.groups()[:3] != y.groups()[:3] or x[4] == y[4]:
                return False
            if set(ancestry) != set(range(0, indent, 2)):
                return False
            if ancestry.get(0) != ("jobs:" if workflow else "runs:") or ancestry.get(step_indent - 2) != "steps:":
                return False
            if workflow and not re.fullmatch(r"[A-Za-z_][\w-]*:", ancestry.get(2, "")):
                return False
            if x[2]:
                if indent != step_indent:
                    return False
            elif (indent != step_indent + 2 or
                  not re.fullmatch(r"- (?:name|id): [A-Za-z0-9][\w ./():-]*", ancestry.get(step_indent, ""))):
                return False
            explicit_upgrade = x[5] and y[5] and x[5].count(".") == 2 and upgrade(x[5], y[5])
            signed_upgrade = (x[5] == y[5] and (not x[5] or "." not in x[5]) and
                              {x[3], "/".join(x[3].split("/")[:2])} & action_updates)
            if not (explicit_upgrade or signed_upgrade):
                return False
        ancestry[indent] = a.strip()
    return True


def routine_change(path: str, before: bytes, after: bytes, action_updates: frozenset[str] = frozenset()) -> bool:
    """Return true only for recognized updates; action_updates comes from verified bot commits."""
    if before == after:
        return False
    try:
        a, b = before.decode("utf-8"), after.decode("utf-8")
        if path in ("Cargo.lock", "rust-toolchain.toml", "sdk/python/pyproject.toml", "Cargo.toml") or re.fullmatch(
                r"crates/[a-z0-9-]+/Cargo\.toml", path):
            old, new = tomllib.loads(a), tomllib.loads(b)
            if path == "Cargo.lock":
                return cargo_lock(old, new)
            if path == "sdk/python/pyproject.toml":
                return pyproject(old, new)
            if path == "rust-toolchain.toml":
                x, y = old["toolchain"]["channel"], new["toolchain"]["channel"]
                if len(numbers(x)) != 3 or not upgrade(x, y):
                    return False
                old["toolchain"]["channel"] = y
                return same(old, new)
            return cargo_manifest(old, new)
        left, right = (v.replace("\r\n", "\n").split("\n") for v in (a, b))
        if left == right or len(left) != len(right) or any(
                re.search(r"[\x00-\x08\x0b-\x1f\x7f]", line) for lines in (left, right) for line in lines):
            return False
        if path in {f"images/{role}/Dockerfile" for role in ("agent", "host", "server")}:
            return docker(left, right)
        if re.fullmatch(r"\.github/(?:workflows/[\w-]+|actions/[\w-]+/action)\.ya?ml", path):
            return action_file(path, left, right, action_updates)
    except (ValueError, KeyError, TypeError, AttributeError, RecursionError):
        return False
    return False
