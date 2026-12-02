"""Keep the PR gate conservative when a change crosses component boundaries."""
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from check import check_scope


class CiScopeTest(unittest.TestCase):
    def test_component_changes(self):
        cases = (
            (["README.zh-CN.md", "CONTRIBUTING.md", "docs/quickstart.md"], ("docs", False)),
            (["sdk/python/pyproject.toml", "docs/quickstart.md"], ("python", False)),
            (["Cargo.lock"], ("rust", False)),
            (["crates/firecracker/src/lib.rs"], ("rust", False)),
        )
        for paths, expected in cases:
            with self.subTest(paths=paths):
                self.assertEqual(check_scope(paths), expected)

    def test_shared_and_unknown_changes(self):
        for paths in ([], ["spec/domain.openapi.json"], ["crates/protocol/src/models.rs"],
                      ["crates/control/src/api/volumes.rs"], ["images/agent/Dockerfile"],
                      ["sdk/python/pyproject.toml", "Cargo.lock"], ["new-component/source"]):
            with self.subTest(paths=paths):
                self.assertEqual(check_scope(paths), ("all", False))

    def test_workflow_and_composite_action_changes(self):
        for path in (".github/workflows/pr-checks.yml", ".github/actions/build/action.yml"):
            with self.subTest(path=path):
                self.assertEqual(check_scope([path]), ("all", True))


if __name__ == "__main__":
    unittest.main()
