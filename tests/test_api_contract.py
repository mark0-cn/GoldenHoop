"""Exercise public HTTP route coverage, generated clients and the release compatibility gate."""
import copy
from pathlib import Path
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import api_contract as contract


class ContractTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.api = contract.read_json(contract.SCHEMA)

    def test_route_inventory_detects_missing_and_extra_methods(self):
        routes = contract.mounted_routes(ROOT)
        contract.check_routes(self.api, routes)
        for changed in (routes - {("post", "/v1/snapshots/{id}/restore")}, routes | {("post", "/v1/new")}):
            with self.assertRaisesRegex(ValueError, "undocumented"):
                contract.check_routes(self.api, changed)

    def test_previous_release_remains_compatible(self):
        contract.check_compatibility(self.api, contract.read_json(contract.BASELINE))
        prior = contract.compatibility_snapshot(self.api)
        for mutation in ("route", "required", "field", "enum", "auth", "header", "status"):
            with self.subTest(mutation=mutation), self.assertRaisesRegex(ValueError, "Incompatible"):
                current = copy.deepcopy(self.api)
                models = current["components"]["schemas"]
                create = current["paths"]["/v1/sandboxes"]["post"]
                if mutation == "route":
                    del current["paths"]["/v1/snapshots/{id}/restore"]
                if mutation == "required":
                    models["CreateSandbox"]["required"].append("metadata")
                if mutation == "field":
                    del models["Sandbox"]["properties"]["expires_at"]
                if mutation == "enum":
                    models["ExecutionState"]["enum"].remove("timed_out")
                if mutation == "auth":
                    current["security"] = []
                if mutation == "header":
                    create["parameters"] = []
                if mutation == "status":
                    del create["responses"]["202"]
                contract.check_compatibility(current, prior)

    def test_generated_sdk_shapes_match_the_rust_schema(self):
        python = contract.models(self.api, python=True)
        ns = {}
        exec(compile(python, "<generated protocol>", "exec"), ns)
        typescript = contract.models(self.api, python=False)
        for name, schema in self.api["components"]["schemas"].items():
            self.assertIn("export type " + name + " = ", typescript)
            if schema.get("properties"):
                self.assertEqual(set(ns[name].__annotations__), set(schema["properties"]))
                self.assertEqual(ns[name].__required_keys__, set(schema.get("required", [])))
        self.assertNotIn("network", ns["Sandbox"].__annotations__)
        self.assertIn("network", ns["CreateSandbox"].__annotations__)
        self.assertIn("expires_at", ns["Sandbox"].__required_keys__)
        self.assertEqual(ns["DESKTOP_MAX_IDLE_SECONDS"] + ns["DESKTOP_SNAPSHOT_RESERVE_SECONDS"],
                         ns["DESKTOP_SERVICE_SECONDS"])


if __name__ == "__main__":
    unittest.main()
