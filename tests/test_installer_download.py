"""Exercise curl against interrupted HTTPS downloads without using a real registry."""

import concurrent.futures
import contextlib
import hashlib
import http.server
import io
import os
from pathlib import Path
import re
import shutil
import ssl
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
if sys.platform == "linux":
    sys.path.insert(0, str(ROOT / "packaging/installer"))
    import installer_download as dl


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        fixture = self.server.fixture
        mode = self.path.split("/")[1]
        data = fixture.payload
        header = self.headers.get("Range")
        start, end = 0, len(data) - 1
        if header and mode != "plain":
            match = re.fullmatch(r"bytes=(\d+)-(\d+)", header)
            start, limit = map(int, match.groups())
            end = min(end, limit)
        fixture.hits.append((mode, header))
        sample = header == f"bytes=0-{dl.SAMPLE-1}"
        if mode == "slow" and sample:
            time.sleep(0.2)
        if mode == "redirect":
            self.send_response(302)
            self.send_header("Location", "/primary/blob")
            self.end_headers()
            return
        if mode == "gone":
            self.send_error(503)
            return
        if mode == "ignore" and not sample:
            start, end = 0, len(data)-1
        ranged = header and mode != "plain" and (mode != "ignore" or sample)
        self.send_response(206 if ranged else 200)
        if ranged:
            offset = start + 1 if mode == "wrong" and not sample else start
            self.send_header("Content-Range", f"bytes {offset}-{end}/{len(data)}")
        self.send_header("Content-Length", str(end - start + 1))
        self.end_headers()
        body = data[start:end+1]
        if not sample:
            if mode == "cut" or fixture.cut:
                body = body[:4096]
            elif mode == "corrupt":
                body = bytes([body[0] ^ 1]) + body[1:]
            if fixture.barrier:
                fixture.barrier.wait(timeout=8)
        with contextlib.suppress(BrokenPipeError, ConnectionResetError, ssl.SSLError):
            self.wfile.write(body)


@unittest.skipUnless(sys.platform == "linux" and shutil.which("curl") and shutil.which("openssl"),
                     "requires the Linux installer transport")
class InstallerDownloads(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cert = Path(folder.name) / "server.pem"
        key = cert.with_suffix(".key")
        subprocess.run(["openssl", "req", "-newkey", "rsa:2048", "-nodes", "-x509", "-days", "1",
                        "-subj", "/CN=localhost", "-addext", "subjectAltName=IP:127.0.0.1",
                        "-keyout", key, "-out", cert], capture_output=True, check=True, timeout=20)
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(cert, key)
        cls.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        cls.server.socket = tls.wrap_socket(cls.server.socket, server_side=True)
        cls.addClassCleanup(cls.server.server_close)
        thread = threading.Thread(target=cls.server.serve_forever, daemon=True)
        thread.start()
        cls.addClassCleanup(thread.join, 5)
        cls.addClassCleanup(cls.server.shutdown)
        cls.origin = f"https://127.0.0.1:{cls.server.server_port}"
        cls.settings = {"CURL_CA_BUNDLE": str(cert), "NO_PROXY": "*", "no_proxy": "*",
                        "GOLDENHOOP_INSTALL_VERSION": "1.0.0", "GOLDENHOOP_MIRRORS": ""}

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.cache = self.root / "cache"
        self.target = self.root / "bundle.tar.gz"
        self.payload = bytes(range(256)) * 1024
        self.hits = []
        self.cut = False
        self.barrier = None
        self.server.fixture = self
        self.log = io.StringIO()
        for cm in (patch.dict(os.environ, self.settings), patch.object(dl, "cache_root", return_value=self.cache),
                   patch.object(dl, "RETRY_DELAYS", (0.01, 0.01, 0.01)), contextlib.redirect_stderr(self.log)):
            cm.__enter__()
            self.addCleanup(cm.__exit__, None, None, None)

    def fetch(self, mode="primary", target=None, algorithm="sha256"):
        dest = target or self.target
        dl.download(self.origin + "/" + mode + "/blob", dest, hashlib.new(algorithm, self.payload).hexdigest(), algorithm)
        self.assertEqual(dest.read_bytes(), self.payload)

    def test_truncated_then_resume_across_two_runs_and_reuse_offline(self):
        self.cut = True
        with self.assertRaises(dl.DownloadError):
            self.fetch()
        part, = self.cache.rglob("*.part")
        self.assertGreater(part.stat().st_size, 0)
        self.assertFalse(self.target.exists())
        self.assertFalse((self.cache / "1.0.0" / self.target.name).exists())
        offset = part.stat().st_size
        self.hits.clear()
        self.cut = False
        self.fetch()
        self.assertIn(("primary", f"bytes={offset}-{len(self.payload)-1}"), self.hits)
        self.assertFalse(list(self.cache.rglob("*.parts")))
        self.assertIn("100.0%", self.log.getvalue())
        self.hits.clear()
        self.target.unlink()
        self.fetch("gone")
        self.assertFalse(self.hits)
        (self.cache / "1.0.0" / self.target.name).write_bytes(b"changed")
        self.fetch()
        self.assertTrue(self.hits)

    def test_parallel_ranges_and_checksum_order(self):
        self.barrier = threading.Barrier(4)
        with patch.object(dl, "PARALLEL_AT", len(self.payload)):
            self.fetch("redirect", algorithm="sha512")
        self.assertEqual(self.barrier.n_waiting, 0)
        chunks = {r for name, r in self.hits if name == "primary" and r != "bytes=0-32767"}
        self.assertEqual(chunks, {f"bytes={i*65536}-{(i+1)*65536-1}" for i in range(4)})

    def test_faster_mirror_first_and_failover_with_verified_prefix(self):
        os.environ["GOLDENHOOP_MIRRORS"] = self.origin + "/cut"
        self.fetch("slow")
        calls = [(m, h) for m, h in self.hits if h != "bytes=0-32767"]
        self.assertEqual(calls[0][0], "cut")
        self.assertTrue(calls[-1][0] == "slow" and not calls[-1][1].startswith("bytes=0-"))

    def test_corruption_and_bad_ranges_never_replace_an_existing_file(self):
        for mode in ("corrupt", "wrong", "ignore"):
            with self.subTest(mode=mode):
                self.target.write_bytes(b"original")
                with self.assertRaises(dl.DownloadError):
                    self.fetch(mode)
                self.assertEqual(self.target.read_bytes(), b"original")
        os.environ["GOLDENHOOP_MIRRORS"] = self.origin + "/corrupt"
        self.fetch("slow")

    def test_non_range_server_is_downloaded_once_without_append(self):
        self.fetch("plain")
        self.assertIn(("plain", None), self.hits)

    def test_standalone_wizard_restarts_after_disconnect_and_runs_from_cache(self):
        from release_installer import TEMPLATE, render

        archive = io.BytesIO()
        with tarfile.open(fileobj=archive, mode="w:gz") as tar:
            tool = b'#!/bin/sh\nprintf "fixture cli %s\\n" "$*"\n'
            member = tarfile.TarInfo("./bin/goldenhoop")
            member.mode, member.size = 0o755, len(tool)
            tar.addfile(member, io.BytesIO(tool))
            filler = os.urandom(128 * 1024)
            member = tarfile.TarInfo("./payload")
            member.size = len(filler)
            tar.addfile(member, io.BytesIO(filler))
        self.payload = archive.getvalue()
        name = "goldenhoop-kubernetes-linux-amd64.tar.gz"
        entry = self.root / "install.sh"
        template = (ROOT / TEMPLATE).read_bytes().replace(b"\r\n", b"\n")
        rendered = render(template, "1.0.0", {name: hashlib.sha256(self.payload).hexdigest()})
        # Keep the normal menu, digest, curl transport and all cache files inside this fixture.
        rendered = rendered.replace(b"https://github.com/mark0-cn/GoldenHoop/releases/download", self.origin.encode() + b"/gone")
        rendered = rendered.replace(b"/var/lib/goldenhoop-installer", b"empty-host")
        rendered = rendered.replace(b"/var/cache/goldenhoop", os.fsencode(self.cache))
        rendered = rendered.replace(b'Path.home() / ".goldenhoop-cache"', f'Path("{self.cache}")'.encode())
        rendered = rendered.replace(b"RETRY_DELAYS = (1, 2, 4)", b"RETRY_DELAYS = (0.01, 0.01, 0.01)")
        entry.write_bytes(rendered)
        cmd = ["bash", entry, "--menu-v4", "--lang", "en", "--mirror", self.origin + "/primary"]

        def invoke():
            return subprocess.run(cmd, input=b"5\n6\n1\n\n0\n", cwd=self.root, capture_output=True,
                                  timeout=25)

        self.cut = True
        first = invoke()
        self.assertNotEqual(first.returncode, 0)
        self.assertNotIn(b"fixture cli", first.stdout)
        part, = self.root.rglob("*.part")
        offset = part.stat().st_size
        self.assertGreater(offset, 0)
        self.cut = False
        self.hits.clear()
        second = invoke()
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertIn(("primary", f"bytes={offset}-{len(self.payload)-1}"), self.hits)
        self.assertIn(b"fixture cli --endpoint http://127.0.0.1:17892 mcp --config", second.stdout)
        self.assertIn(b"Resuming", second.stderr)
        self.hits.clear()
        final = invoke()
        self.assertEqual(final.returncode, 0, final.stderr)
        self.assertFalse(self.hits)
        self.assertIn(b"Using verified cache", final.stderr)

    def test_version_and_digest_change_cannot_reuse_stale_content(self):
        self.fetch()
        self.hits.clear()
        os.environ["GOLDENHOOP_INSTALL_VERSION"] = "2.0.0"
        self.fetch()
        self.assertTrue(self.hits)
        self.payload = self.payload[::-1]
        self.fetch()

    def test_concurrent_callers_share_a_single_verified_file(self):
        second = self.root / "second" / self.target.name
        second.parent.mkdir()
        with concurrent.futures.ThreadPoolExecutor(2) as pool:
            futures = [pool.submit(self.fetch, "slow", target) for target in (second, self.target)]
            for future in futures:
                future.result(timeout=20)
        self.assertEqual(len(self.hits), 2)

    def test_http2_failure_retries_http11_then_ipv6(self):
        with patch.object(dl, "subprocess") as process:
            # Exercise the actual transport argument builder for each fallback.
            real = subprocess.Popen
            calls = []

            def start(args, **kwargs):
                calls.append(args)
                if len(calls) < 3:
                    return real([sys.executable, "-c", "raise SystemExit(92)"], **kwargs)
                return real([x for x in args if x != "-6"], **kwargs)

            process.Popen.side_effect = start
            process.PIPE, process.DEVNULL = subprocess.PIPE, subprocess.DEVNULL
            self.fetch()
        self.assertNotIn("--http1.1", calls[0])
        self.assertTrue("--http1.1" in calls[1] and "-4" in calls[1])
        self.assertIn("-6", calls[2])
        self.assertNotIn("--max-time", calls[-1])
        self.assertIn("--speed-time", calls[-1])

    def test_rejects_untrusted_mirror_and_cache_paths(self):
        for raw in ("http://example.org", "https://name:secret@mirror.example", "https://x/?q=key", "file:///tmp"):
            with self.assertRaises(dl.DownloadError):
                dl.mirrors(raw)
        self.assertEqual(dl.mirrors("https://a.test/\nhttps://a.test"), ["https://a.test"])
        self.cache.symlink_to(self.root)
        with self.assertRaises(dl.DownloadError):
            self.fetch()
        self.assertFalse(self.hits)


if __name__ == "__main__":
    unittest.main()
