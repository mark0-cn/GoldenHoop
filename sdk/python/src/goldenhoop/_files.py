"""Length and integrity checks shared by both workspace streaming clients."""
import hashlib
import re

import httpx

from ._protocol import MAX_FILE, ProtocolError, identity


class ResumableUpload:
    """Recompute the verified prefix from the same immutable source on each retry."""

    def __init__(self, sandbox_id: str, path: str, data: bytes, upload_id: str):
        if not isinstance(data, bytes) or len(data) > MAX_FILE:
            raise ProtocolError("resumable uploads require up to 16 MiB of bytes")
        self.route = f"v1/sandboxes/{identity(sandbox_id)}/files/upload"
        self.data = data
        self.sha256 = hashlib.sha256(data).hexdigest()
        self.params = {"upload_id": identity(upload_id), "path": path,
                       "size": len(data), "sha256": self.sha256}
        self.chunk = b""
        self._checked = 0
        self._hash = hashlib.sha256()

    def advance(self, progress: dict) -> bool:
        if not isinstance(progress, dict) or progress.get("upload_id") != self.params["upload_id"]:
            raise ProtocolError("unexpected upload identity")
        offset = progress.get("offset")
        if (type(offset) is not int or not self._checked <= offset <= len(self.data)
                or (self.chunk and offset != self._checked + len(self.chunk))):
            raise ProtocolError("unexpected upload cursor")
        self._hash.update(memoryview(self.data)[self._checked:offset])
        self._checked = offset
        digest = self._hash.hexdigest()
        if progress.get("prefix_sha256") != digest or progress.get("complete") is not (offset == len(self.data)):
            raise ProtocolError("resumed file prefix or completion mismatch")
        if offset == len(self.data):
            return True
        self.params.update(offset=offset, prefix_sha256=digest)
        self.chunk = self.data[offset:offset + 1024 * 1024]
        return False


class FileDigest:
    def __init__(self, maximum: int = MAX_FILE):
        if type(maximum) is not int or not 1 <= maximum <= MAX_FILE:
            raise ProtocolError("invalid file transfer limit")
        self.maximum = maximum
        self.count = 0
        self.hash = hashlib.sha256()
        self.original: str | None = None

    def resume(self, prefix: bytes, sha256: str | None) -> dict[str, str]:
        if not prefix and sha256 is None:
            return {}
        if not isinstance(sha256, str) or not re.fullmatch(r"[0-9a-f]{64}", sha256):
            raise ProtocolError("resuming a download requires the original SHA-256")
        self.consume(prefix)
        self.original = sha256
        headers = {"if-match": f'"{sha256}"'}
        if prefix:
            headers["range"] = f"bytes={self.count}-"
        return headers

    def consume(self, chunk: bytes) -> bytes:
        if not isinstance(chunk, bytes) or self.count + len(chunk) > self.maximum:
            raise ProtocolError("invalid or oversized file chunk")
        self.count += len(chunk)
        self.hash.update(chunk)
        return chunk

    def download_headers(self, response: httpx.Response) -> None:
        length = response.headers.get("content-length", "")
        digest = response.headers.get("x-content-sha256", "")
        if (response.status_code != (206 if self.count else 200)
                or response.headers.get("content-type") != "application/octet-stream"
                or not re.fullmatch(r"[0-9]{1,8}", length) or self.count + int(length) > self.maximum
                or (self.original is not None and self.original != digest)
                or not re.fullmatch(r"[0-9a-f]{64}", digest)):
            raise ProtocolError("invalid file download headers")
        self.maximum = self.count + int(length)
        if self.count:
            expected = f"bytes {self.count}-{self.maximum-1}/{self.maximum}"
            if not int(length) or response.headers.get("content-range") != expected:
                raise ProtocolError("download range mismatch")

    def verify(self, response: httpx.Response, *, upload: bool = False) -> str:
        digest = self.hash.hexdigest()
        if ((upload and response.status_code != 204) or (not upload and self.count != self.maximum)
                or response.headers.get("x-content-sha256") != digest):
            raise ProtocolError("file length or digest mismatch")
        return digest
