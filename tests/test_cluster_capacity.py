"""Capacity planning and immutable storage receipts for managed clusters."""
from pathlib import Path
import json
import sys
import tempfile
from types import SimpleNamespace
from unittest import TestCase, main
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "packaging/installer"))
import cluster_bootstrap as bootstrap
from cluster_storage import data_requests


class DataVolumes(TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.plan = {"mode": "k3s", "namespace": "test"}
        self.kube = SimpleNamespace(get=lambda *args, **kwargs: None)

    def compute(self):
        return data_requests(bootstrap, self.kube, self.plan, self.root, "install")

    def test_reuse_first_observation_and_operator_approved_volume_requests(self):
        with patch("cluster_storage.shutil.disk_usage", return_value=SimpleNamespace(free=120 * 1024**3)):
            sizes = self.compute()
            self.assertEqual(sizes, {"postgres": 13, "s3": 20})
        with patch("cluster_storage.shutil.disk_usage", side_effect=AssertionError):
            self.assertEqual(self.compute(), sizes)
        self.assertEqual(json.loads((self.root / "volume-requests.json").read_bytes()), sizes)

    def test_existing_claim_cannot_be_widened_or_adopted(self):
        claim = {"metadata":{"annotations":{bootstrap.OWNER:"other"}},
                 "spec":{"volumeClaimTemplates":[{"spec":{"resources":{"requests":{"storage":"2Gi"}}}}]}}
        self.kube.get = lambda *args, **kwargs: claim
        with patch("cluster_storage.shutil.disk_usage", return_value=SimpleNamespace(free=120 * 1024**3)):
            with self.assertRaises(bootstrap.Refused):
                self.compute()
            claim["metadata"]["annotations"][bootstrap.OWNER] = "install"
            self.assertEqual(self.compute(), {"postgres": 2, "s3": 2})


if __name__ == "__main__":
    main()
