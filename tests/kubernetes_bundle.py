"""Verify that a disposable installation uses the published bundle bytes."""
from dataclasses import dataclass
import hashlib
from pathlib import Path
import re
import tarfile


ARCHIVE = "goldenhoop-kubernetes-linux-amd64.tar.gz"


def file_sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


@dataclass(frozen=True)
class Bundle:
    root: Path
    revision: str
    archive_sha256: str
    file_hashes: dict[str, str]

    @classmethod
    def verify(cls, archive, root, revision):
        assert archive.name == ARCHIVE and re.fullmatch(r"[a-f0-9]{40}", revision)
        root = root.resolve(strict=True)
        digest = file_sha(archive)
        checksum = archive.with_name(ARCHIVE + ".sha256").read_text(encoding="ascii")
        assert checksum.splitlines() == [f"{digest}  {ARCHIVE}"], "candidate archive digest differs"
        manifest = (root / "SHA256SUMS").read_bytes()
        files = {}
        for line in manifest.decode("ascii").splitlines():
            match = re.fullmatch(r"([a-f0-9]{64})  (LICENSE|SOURCE_REVISION|(?:bin|docs|sql)/[a-z0-9_.-]+)", line)
            assert match, "unexpected candidate checksum path"
            value, name = match.groups()
            assert name not in files and name not in ("bin/.", "bin/..", "docs/.", "docs/..", "sql/.", "sql/..")
            files[name] = value
        with tarfile.open(archive, "r:gz") as source:
            members = {}
            for item in source.getmembers():
                name = item.name.removeprefix("./")
                if item.isdir():
                    assert name in (".", "", "bin", "docs", "sql"), "unexpected candidate directory"
                else:
                    assert item.isfile() and name not in members, "unexpected candidate archive entry"
                    members[name] = item
            assert set(members) == {"SHA256SUMS", *files}, "candidate file list differs"
            assert source.extractfile(members["SHA256SUMS"]).read() == manifest
            for name, expected in files.items():
                with source.extractfile(members[name]) as stream:
                    assert hashlib.file_digest(stream, "sha256").hexdigest() == expected, name
        bundle = cls(root, revision, digest, files)
        for name in files:
            bundle.file(name)
        assert bundle.file("SOURCE_REVISION").read_text(encoding="ascii") == revision + "\n"
        return bundle

    def file(self, name):
        path = self.root / name
        assert path.is_file() and path.resolve(strict=True) == path, name
        assert file_sha(path) == self.file_hashes[name], name
        return path
