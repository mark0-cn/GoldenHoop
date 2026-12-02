"""The local and pull request checks. Uses no third-party Markdown tooling."""
import argparse
import ast
import os
from pathlib import Path
import posixpath
import re
import shutil
import subprocess
import sys
import tomllib
from urllib.parse import unquote, urlsplit


ROOT = Path(__file__).resolve().parents[1]
LINK = re.compile(r"(?:\]\(\s*<?|^ {0,3}\[[^]]+\]:[ \t]*<?)([^<>\s)]+)")
HEADER = re.compile(r"^ {0,3}#{1,6}[ \t]+(.+?)[ \t]*#*[ \t]*$")
HTML_ANCHOR = re.compile(r'<a[^>]*\b(?:name|id)=["\x27]([^"\x27]+)')
FENCE = re.compile(r"^\s*(\x60{3,}|~{3,})(.*)$")


def run(*args, **kwargs):
    return subprocess.run(args, cwd=ROOT, check=True, **kwargs)


def tracked():
    raw = run("git", "ls-files", "--cached", "--others", "--exclude-standard",
              "-z", capture_output=True).stdout
    return {path.decode("utf-8") for path in raw.split(b"\0") if path}


def markdown(text):
    prose, code = [], []
    start = None
    for line in text.splitlines():
        match = FENCE.match(line)
        if start:
            if match and match[1].startswith(start[1]) and not match[2].strip():
                code.append((start[2].strip(), "\n".join(body) + "\n"))
                start = None
            else:
                body.append(line)
        elif match:
            start, body = match, []
        else:
            prose.append(line)
    if start:
        raise ValueError("unclosed Markdown fence")
    return prose, code


def anchors(lines):
    found, counts = set(), {}
    for line in lines:
        found.update(HTML_ANCHOR.findall(line))
        match = HEADER.match(line)
        if match:
            slug = re.sub(r"[^\w -]", "", match[1].lower()).replace(" ", "-")
            i = counts.get(slug, 0)
            found.add(f"{slug}-{i}" if i else slug)
            counts[slug] = i + 1
    return found


def local_target(source, href):
    url = urlsplit(href)
    if url.netloc.lower() == "github.com":
        for kind in ("blob", "tree"):
            prefix = f"/mark0-cn/GoldenHoop/{kind}/main/"
            if url.path.startswith(prefix):
                return unquote(url.path[len(prefix):]), unquote(url.fragment)
    if url.scheme or url.netloc or url.path.startswith("/"):
        return None
    path = posixpath.normpath(posixpath.join(posixpath.dirname(source), unquote(url.path))) if url.path else source
    return path, unquote(url.fragment)


def need(condition, detail):
    if not condition:
        raise ValueError(detail)


def docs():
    files = {p for p in tracked() if (ROOT / p).is_file()}
    directories = {parent.as_posix() for p in files for parent in Path(p).parents}
    parsed = {p: markdown((ROOT / p).read_text(encoding="utf-8"))
              for p in files if p.endswith(".md")}
    indexed = {p: anchors(value[0]) for p, value in parsed.items()}
    links = 0
    for source, (prose, _) in sorted(parsed.items()):
        for line in prose:
            for href in LINK.findall(line):
                result = local_target(source, href)
                if result:
                    target, fragment = result
                    need(target in files or target in directories, f"{source}: broken link {href}")
                    need(not fragment or target not in indexed or fragment in indexed[target]
                         or re.fullmatch(r"L\d+(?:-L\d+)?", fragment), f"{source}: missing anchor {href}")
                    links += 1

    def fences(path, lang):
        return [code for prefix, code in parsed[path][1] if prefix == lang]

    readmes = ("README.md", "README.zh-CN.md")
    python = ("docs/quickstart.md", "docs/quickstart.zh-CN.md")
    rust = ("docs/quickstart-rust.md", "docs/quickstart-rust.zh-CN.md")
    for lang, guides in (("python", python), ("rust", rust)):
        code = fences(guides[0], lang)
        need(len(code) == 1 and all(fences(p, lang) == code for p in (*readmes, *guides)),
             f"{lang} examples differ across the READMEs and quick starts")
        if lang == "python":
            ast.parse(code[0])
    for lang, pair in (("bash", python), ("bash", rust), ("toml", rust)):
        code = fences(pair[0], lang)
        need(code and code == fences(pair[1], lang), f"{lang} instructions differ: {pair}")
        if lang == "toml":
            for block in code:
                tomllib.loads(block)
        else:
            bash = shutil.which("bash")
            if os.name == "nt":
                git = shutil.which("git")
                companion = Path(git).resolve().parents[1] / "bin" / "bash.exe" if git else None
                if companion and companion.is_file():
                    bash = str(companion)
            if bash:
                for block in code:
                    run(bash, "-n", input=block.encode("utf-8"))
            else:
                print("Bash unavailable; shell syntax is checked by the Linux PR gate.")
    print(f"Checked {links} local links and the bilingual quick start examples.")


def software(kind):
    if kind in {"all", "rust"}:
        run("cargo", "fmt", "--all", "--check")
        run("cargo", "clippy", "--locked", "--workspace", "--all-targets", "--", "-D", "warnings")
        run("cargo", "test", "--locked", "--workspace", "--", "--test-threads=2")
    if kind in {"all", "python", "sdk"}:
        env = {**os.environ, "PYTHONPATH": str(ROOT / "sdk/python/src")}
        run(sys.executable, "-B", "-m", "unittest", "discover", "-s", "sdk/python/tests", "-v", env=env)
    if kind in {"all", "python"}:
        for check in ("test_ci_scope", "test_m4_stage_report", "test_m5_stage_report",
                      "test_m6_stage_report", "test_m6_release"):
            run(sys.executable, "-B", f"tests/{check}.py", "-v")


def check_scope(paths):
    suites = set()
    workflow_changed = False
    for path in paths:
        workflow_changed |= path.startswith((".github/workflows/", ".github/actions/"))
        if (path in {"README.md", "README.zh-CN.md", "CONTRIBUTING.md", "SECURITY.md"}
                or (path.startswith("docs/") and path.endswith(".md"))):
            continue
        if path.startswith("sdk/python/"):
            suites.add("python")
        elif (path in {"Cargo.toml", "Cargo.lock", "rustfmt.toml"}
              or (path.startswith("crates/")
                  and not path.startswith(("crates/protocol/", "crates/control/src/api/"))
                  and path not in {"crates/control/src/api.rs", "crates/control/src/http.rs"})):
            suites.add("rust")
        else:
            # Shared API, workflow, packaging and unknown files exercise both suites.
            suites.update(("rust", "python"))
    if not paths or len(suites) == 2:
        return "all", workflow_changed
    return next(iter(suites), "docs"), workflow_changed


def scope(base, head):
    for revision in (base, head):
        need(re.fullmatch(r"[a-f0-9]{40}", revision), "expected full Git object IDs")
    raw = run("git", "diff", "--name-only", "--no-renames", "-z",
              f"{base}...{head}", capture_output=True).stdout
    paths = [p.decode("utf-8") for p in raw.split(b"\0") if p]
    suite, workflow_changed = check_scope(paths)
    print(f"suite={suite}")
    print(f"workflows={str(workflow_changed).lower()}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("check", nargs="?", default="all",
                        choices=["docs", "rust", "python", "sdk", "all", "scope"])
    parser.add_argument("revisions", nargs="*")
    args = parser.parse_args()
    if args.check == "scope":
        scope(*args.revisions)
    else:
        if args.check in {"docs", "all"}:
            docs()
        software(args.check)


if __name__ == "__main__":
    main()
