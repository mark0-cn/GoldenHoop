"""Verify the OCI transformation from a fixture content store, without running images."""
from pathlib import Path
import importlib.util
from io import BytesIO
import json
import tarfile
import tempfile
from types import SimpleNamespace
from unittest import TestCase, main
from unittest.mock import patch


spec = importlib.util.spec_from_file_location(
    "catalog", Path(__file__).resolve().parents[1] / "scripts/build_supervised_catalog.py")
catalog = importlib.util.module_from_spec(spec)
spec.loader.exec_module(catalog)


class CatalogTests(TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.options = SimpleNamespace(
            catalog=root/"source.json", output=root, prefix="", desktop_root=None, desktop_helper=None,
            agent=root/"agent", ctr="ctr", socket="fixture")
        self.options.agent.write_bytes(b"\x7fELFfixture")
        self.data = {}

    def blob(self, data):
        digest = catalog.checksum(data)
        self.data[digest] = data
        return {"digest": digest, "size": len(data)}

    def input(self, passwd=b"root:x:0:0:root:/root:/bin/sh\n"):
        raw = BytesIO()
        with tarfile.open(fileobj=raw, mode="w:") as layer:
            catalog.add_bytes(layer, "etc/passwd", passwd)
            catalog.add_bytes(layer, "etc/group", b"root:x:0:\n")
        layer = self.blob(raw.getvalue())
        config = self.blob(catalog.encode({
            "architecture": "amd64", "os": "linux", "rootfs": {"diff_ids": [layer["digest"]]}, "config": {}
        }))
        manifest = self.blob(catalog.encode({"schemaVersion": 2, "config": config, "layers": [layer]}))
        self.options.catalog.write_bytes(catalog.encode({"python": "registry.invalid/python@" + manifest["digest"]}))

    def compose(self):
        def run(args, *, stdout, **options):
            self.assertEqual(args[-3:-1], ["content", "get"])
            stdout.write(self.data[args[-1]])

        with patch.object(catalog.subprocess, "run", run), patch.object(
                catalog.subprocess, "check_output", lambda args, **kw: self.data[args[-1]]):
            catalog.build(self.options)

    def test_oci_references_and_uid_isolation(self):
        self.input()
        self.compose()
        root = self.options.output
        refs = json.loads((root/"environments.json").read_bytes())
        self.assertEqual(json.loads((root/"desktop-environments.json").read_bytes()), [])
        with tarfile.open(root/"environments.tar") as archive:
            def contents(v):
                data = archive.extractfile("blobs/sha256/"+catalog.digest_id(v["digest"])).read()
                self.assertEqual(catalog.checksum(data), v["digest"])
                self.assertEqual(len(data), v["size"])
                return data
            descriptor, = json.load(archive.extractfile("index.json"))["manifests"]
            self.assertEqual(refs["python"], descriptor["annotations"]["io.containerd.image.name"])
            manifest = json.loads(contents(descriptor))
            config = json.loads(contents(manifest["config"]))
            self.assertEqual(len(config["rootfs"]["diff_ids"]), 3)
            self.assertNotIn("dev.goldenhoop.desktop", config["config"]["Labels"])
            with tarfile.open(fileobj=BytesIO(contents(manifest["layers"][-1]))) as layer:
                passwd = layer.extractfile("etc/passwd").read()
                for n in range(4):
                    self.assertIn(f"ghsession{n}:x:{23000+n}:1000:".encode(), passwd)
                self.assertNotIn("etc/shadow", layer.getnames())
        with self.assertRaises(ValueError):
            self.compose()

    def test_unknown_account_format_and_content_tampering_rejected(self):
        for bad in (b"missing separators", b"root:x:23001:0:root:/root:/bin/sh",
                    b"someone:embedded:1:1:test:/tmp:/bin/false"):
            self.input(bad)
            with self.assertRaises(ValueError):
                self.compose()
        self.input()
        for key in self.data:
            self.data[key] = b"changed"
        with self.assertRaises(ValueError):
            self.compose()
        self.assertFalse((self.options.output/"environments.tar").exists())


if __name__ == "__main__":
    main()
