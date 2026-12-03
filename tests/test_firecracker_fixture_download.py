"""A stale public redirect must not weaken fixture content verification."""
import hashlib
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.parse import urlsplit

from firecracker_guest_contract import download, stage_upstream


PUBLIC = 'https://github.com/firecracker-microvm/firecracker/releases/download/v1.18.0/firecracker.tgz'
SIGNED = 'https://release-assets.githubusercontent.com/fixture?jwt=expired'
PAYLOAD = b'pinned test fixture'


class FixtureDownloadTest(unittest.TestCase):
    def test_cold_producer_downloads_once_and_consumers_use_private_verified_copies(self):
        payloads = {'firecracker': b'vmm release', 'kernel': b'guest kernel'}
        pins = {name: {'url': name, 'sha256': hashlib.sha256(data).hexdigest(), 'size': len(data)}
                for name, data in payloads.items()}
        with tempfile.TemporaryDirectory() as tmp:
            cache, shared, guest = (Path(tmp) / name for name in ('cache', 'shared', 'guest'))
            for directory in (cache, shared, guest):
                directory.mkdir()
            with patch('firecracker_guest_contract.open_fixture',
                       side_effect=lambda url: io.BytesIO(payloads[url])) as upstream:
                stage_upstream(pins, cache)
                self.assertEqual([call.args[0] for call in upstream.call_args_list], ['firecracker', 'kernel'])
            with patch('firecracker_guest_contract.open_fixture', side_effect=AssertionError('network')) as upstream:
                stage_upstream(pins, shared, shared_dir=cache)
                release, kernel = stage_upstream(pins, guest, shared_dir=shared)
                self.assertEqual((release.read_bytes(), kernel.read_bytes()), tuple(payloads.values()))
                (shared / 'kernel').write_bytes(b'damaged')
                self.assertEqual(kernel.read_bytes(), payloads['kernel'])
                release.unlink()
                kernel.unlink()
                with self.assertRaisesRegex(AssertionError, 'digest mismatch'):
                    stage_upstream(pins, guest, shared_dir=shared)
                self.assertFalse(kernel.exists())
                upstream.assert_not_called()

    def test_shared_missing_wrong_length_or_nonregular_file_never_falls_back_to_network(self):
        with tempfile.TemporaryDirectory() as tmp, patch('firecracker_guest_contract.open_fixture') as upstream:
            root = Path(tmp)
            pin = {'sha256': hashlib.sha256(PAYLOAD).hexdigest(), 'size': len(PAYLOAD) + 1}
            source, dest = root / 'source', root / 'guest-kernel'
            with self.assertRaises(FileNotFoundError):
                download(pin, dest, from_file=source)
            source.mkdir()
            with self.assertRaisesRegex(ValueError, 'not a regular file'):
                download(pin, dest, from_file=source)
            source.rmdir()
            source.write_bytes(PAYLOAD)
            with self.assertRaisesRegex(AssertionError, 'length mismatch'):
                download(pin, dest, from_file=source)
            with patch('firecracker_guest_contract.MAX_FIXTURE_BYTES', len(PAYLOAD) - 1):
                with self.assertRaisesRegex(ValueError, 'exceeds limit'):
                    download(pin, dest, from_file=source)
            self.assertFalse(dest.exists())
            upstream.assert_not_called()

    def test_expired_public_redirect_is_resolved_again_and_verified(self):
        expected = {'url': PUBLIC, 'sha256': hashlib.sha256(PAYLOAD).hexdigest(), 'size': len(PAYLOAD)}
        seen = []

        def serve(request, timeout):
            self.assertEqual(timeout, 30)
            seen.append(request.full_url)
            if request.full_url == PUBLIC:
                raise HTTPError(SIGNED, 618, 'jwt:expired', {}, None)
            source, fresh = map(urlsplit, (PUBLIC, request.full_url))
            self.assertEqual((fresh.scheme, fresh.netloc, fresh.path), (source.scheme, source.netloc, source.path))
            self.assertTrue(fresh.query)
            return io.BytesIO(PAYLOAD)

        with tempfile.TemporaryDirectory(prefix='gh-fixture-download-') as temporary, patch(
                'firecracker_guest_contract.urllib.request.urlopen', side_effect=serve):
            root = Path(temporary)
            path = root / 'current.tgz'
            download(expected, path)
            self.assertEqual(path.read_bytes(), PAYLOAD)
            self.assertEqual(len(seen), 2)
            with self.assertRaisesRegex(AssertionError, 'digest mismatch'):
                download({**expected, 'sha256': '0' * 64}, root / 'wrong.tgz')
        self.assertFalse(root.exists())

    def test_an_unrelated_failure_does_not_try_a_new_url(self):
        for target, status, reason in ((SIGNED, 403, 'Forbidden'),
                                       ('https://example.invalid/asset', 618, 'jwt:expired')):
            error = HTTPError(target, status, reason, {}, None)
            with tempfile.TemporaryDirectory(prefix='gh-fixture-download-') as temporary, patch(
                    'firecracker_guest_contract.urllib.request.urlopen', side_effect=error) as opened:
                path = Path(temporary) / 'failed.tgz'
                with self.assertRaises(HTTPError):
                    download({'url': PUBLIC}, path)
                self.assertFalse(path.exists())
                opened.assert_called_once()


if __name__ == '__main__':
    unittest.main()
