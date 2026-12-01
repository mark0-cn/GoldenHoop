"""A stale public redirect must not weaken fixture content verification."""
import hashlib
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.parse import urlsplit

from firecracker_guest_contract import download


PUBLIC = 'https://github.com/firecracker-microvm/firecracker/releases/download/v1.18.0/firecracker.tgz'
SIGNED = 'https://release-assets.githubusercontent.com/fixture?jwt=expired'
PAYLOAD = b'pinned test fixture'


class FixtureDownloadTest(unittest.TestCase):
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
