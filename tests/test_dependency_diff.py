"""Ordinary bot changes stay eligible; ambiguous version or program changes need review."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from dependency_diff import routine_change

A = "a" * 64
B = "b" * 64
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"


def classify(path, old, new, actions=frozenset()):
    return routine_change(path, old.encode(), new.encode(), actions)


class DependencyDiffTest(unittest.TestCase):
    def test_cargo_manifests_only_update_dependency_versions(self):
        for path, table in (("Cargo.toml", "workspace.dependencies"),
                            ("crates/protocol/Cargo.toml", "dependencies"),
                            ("crates/cli/Cargo.toml", 'target.\'cfg(unix)\'.dev-dependencies')):
            with self.subTest(path=path):
                old = f'[{table}]\ntonic = {{ version = "=0.14.6", features = ["transport"] }}\nrelease = "1.2"\n'
                new = old.replace("0.14.6", "0.14.9").replace('"1.2"', '"1.3"')
                self.assertTrue(classify(path, old, new))
                for bad in (new.replace('"1.3"', '"2.0"'), new.replace('"1.3"', '"1.0"'),
                            new.replace("=0.14", "^0.14"), new.replace("transport", "tls"),
                            new.replace('version = ', 'git = "https://example.test/repo", version = '),
                            new + 'extra = "1"\n', new + '[package]\nversion = "1"\n'):
                    self.assertFalse(classify(path, old, bad))

    def test_cargo_manifest_source_types_and_non_dependency_fields(self):
        old = '[workspace.package]\nversion = "1.0.0"\n[workspace.dependencies]\na = "1.0.1"\n'
        self.assertFalse(classify("Cargo.toml", old, old.replace("1.0.0", "1.1.0")))
        for source in ('path = "crates/a"', 'git = "https://a"', 'registry = "alternate"'):
            old = f'[dependencies]\na = {{version = "1.0.1", {source}}}'
            self.assertFalse(classify("Cargo.toml", old, old.replace("1.0.1", "1.0.2")))
        old = '[profile.test]\ndebug = true\n[dependencies]\na = "1.0"'
        self.assertFalse(classify("Cargo.toml", old, old.replace("1.0", "1.1").replace("true", "1")))

    def test_lock_version_checksum_and_edges_move_together(self):
        old = (f'version = 4\n[[package]]\nname = "tonic"\nversion = "0.14.6"\nsource = "{REGISTRY}"\n'
               f'checksum = "{A}"\n[[package]]\nname = "goldenhoop"\nversion = "0.1.0-beta.1"\n'
               'dependencies = ["tonic 0.14.6"]\n')
        new = old.replace("0.14.6", "0.14.9").replace(A, B)
        self.assertTrue(classify("Cargo.lock", old, new))
        for bad in (new.replace("0.14.9", "1.0.0"), new.replace("0.14.9", "0.14.3"),
                    new.replace("crates.io-index", "mirror"), new.replace("0.1.0-beta.1", "0.1.0-beta.2"),
                    new.replace("tonic 0.14.9", "extra"), new + '[[package]]\nname="b"\nversion="1"\n',
                    old.replace(A, B), new.replace(B, A), new.replace(B, "garbage"), new.replace('version = 4', 'version = 5')):
            self.assertFalse(classify("Cargo.lock", old, bad))

    def test_upgraded_tonic_can_start_or_stop_using_already_locked_tokio_util(self):
        def registry(name, version):
            return f'[[package]]\nname="{name}"\nversion="{version}"\nsource="{REGISTRY}"\nchecksum="{A}"\n'

        tonic, util = registry("tonic", "0.14.6"), registry("tokio-util", "0.7.18")
        upgraded = tonic.replace("0.14.6", "0.14.9").replace(A, B)
        local = '[[package]]\nname="local"\nversion="0.1.0"\n'
        edge = 'dependencies=["tokio-util"]\n'
        self.assertTrue(classify("Cargo.lock", tonic + util, upgraded + edge + util))
        self.assertTrue(classify("Cargo.lock", tonic + edge + util, upgraded + util))
        for target in ("local", "missing", "tokio-util 99.0.0"):
            self.assertFalse(classify("Cargo.lock", tonic + util + local,
                                      upgraded + edge.replace("tokio-util", target) + util + local))
        for alternate in (util.replace(REGISTRY, "git+https://example.test/tokio-util"),
                          util.replace(A, "unverified"), util + registry("tokio-util", "0.6.0")):
            self.assertFalse(classify("Cargo.lock", tonic + alternate, upgraded + edge + alternate))
        self.assertFalse(classify("Cargo.lock", tonic + local + util, upgraded + local + edge + util))
        self.assertFalse(classify("Cargo.lock", tonic + util,
                                  upgraded + 'dependencies=["tokio-util","tokio-util"]\n' + util))
        versions = util + registry("tokio-util", "1.0.0")
        self.assertFalse(classify("Cargo.lock", tonic + 'dependencies=["tokio-util 0.7.18"]\n' + versions,
                                  upgraded + 'dependencies=["tokio-util 1.0.0"]\n' + versions))

    def test_python_only_existing_requirements_and_bounds(self):
        old = ('[project]\nname = "goldenhoop"\ndependencies = ["httpx>=0.28,<0.30"]\n'
               '[build-system]\nrequires = ["setuptools==68.0.1"]\n')
        new = old.replace("0.30", "0.31").replace("68.0.1", "68.0.3")
        self.assertTrue(classify("sdk/python/pyproject.toml", old, new))
        for bad in (new.replace("0.31", "2.0"), new.replace("0.31", "0.29"), new.replace("<", ">"),
                    new.replace("httpx", "http"), new.replace("0.31", '0.31; os_name == \'posix\''),
                    new + 'build-backend = "new.backend"\n', new.replace('0.31"', '0.31", "extra"'),
                    new.replace(">=0.28,<0.31", " @ https://example.test/httpx.whl")):
            self.assertFalse(classify("sdk/python/pyproject.toml", old, bad))
        self.assertFalse(classify("sdk/python/pyproject.toml", old.replace("0.30", "1.0"),
                                  new.replace("0.31", "1.1")))

    def test_pinned_toolchain(self):
        old = '[toolchain]\nchannel = "1.99.1"\ncomponents = ["rustfmt","clippy"]\n'
        self.assertTrue(classify("rust-toolchain.toml", old, old.replace("1.99.1", "1.100.1")))
        for bad in ("2.0.0", "nightly", "1.98.0", "1.100"):
            self.assertFalse(classify("rust-toolchain.toml", old, old.replace("1.99.1", bad)))
        self.assertFalse(classify("rust-toolchain.toml", old, old.replace("1.99", "1.100").replace("clippy", "miri")))

    def test_exact_docker_image_registry_tag_family_and_stage(self):
        for role, tag, update in [("agent", "rust:1.99.1-bookworm", "rust:1.100.1-bookworm"),
                                  ("host", "debian:bookworm-slim", "debian:bookworm-slim"),
                                  ("server", "ubuntu:24.04", "ubuntu:24.10")]:
            old = f"FROM {tag}@sha256:{A} AS build\nRUN true\n"
            new = old.replace(tag, update).replace(A, B)
            path = f"images/{role}/Dockerfile"
            self.assertTrue(classify(path, old, new))
            for bad in (new.replace(" AS build", ""), new.replace("RUN true", "RUN false"),
                        new.replace("FROM ", "FROM fork/"), new.replace(B, "abcd"), new.replace("@sha256:", ":")):
                self.assertFalse(classify(path, old, bad))
        old = f"FROM rust:1.99.1-bookworm@sha256:{A}"
        for bad in ("2.0.0-bookworm", "1.100.1-alpine", "nightly", "1.98.0-bookworm"):
            self.assertFalse(classify("images/host/Dockerfile", old, old.replace("1.99.1-bookworm", bad).replace(A, B)))

    def test_shell_text_is_never_a_docker_reference(self):
        for prefix in ("RUN <<EOT\n", "RUN echo \\\n", "RUN echo \\\n# comment\n\n", "# escape=`\n"):
            old = f"{prefix}FROM debian:bookworm-slim@sha256:{A}\n"
            self.assertFalse(classify("images/agent/Dockerfile", old, old.replace(A, B)))

    def test_workflow_and_composite_refs(self):
        for path, text in [(".github/workflows/ci.yml", "jobs:\n  unit:\n    steps:\n      - uses: "),
                           (".github/actions/setup/action.yml", "runs:\n  using: composite\n  steps:\n    - name: Test\n      uses: ")]:
            old = f"{text}actions/cache/restore@{A[:40]} # v4.3.0\n"
            new = old.replace(A[:40], B[:40]).replace("4.3.0", "4.4.0")
            self.assertTrue(classify(path, old, new))
            for bad in (new.replace("v4.4.0", "v5.0.0"), new.replace("v4.4.0", "v4.2.0"),
                        new.replace("cache/restore", "cache/save"), new.replace("actions/", "fork/"),
                        new.replace(B[:40], "v4"), new + "permissions: write-all\n"):
                self.assertFalse(classify(path, old, bad, frozenset({"actions/cache"})))

    def test_signed_nonmajor_metadata_is_needed_for_unversioned_pins(self):
        for tag in ("", " # v4"):
            old = f"jobs:\n  unit:\n    steps:\n      - uses: actions/cache/restore@{A[:40]}{tag}\n"
            new = old.replace(A[:40], B[:40])
            for name, allowed in (("actions/cache", True), ("actions/cache/restore", True),
                                  ("actions/cache/save", False), ("actions", False), ("actions/checkout", False)):
                self.assertEqual(classify(".github/workflows/ci.yml", old, new, frozenset({name})), allowed)
            self.assertFalse(classify(".github/workflows/ci.yml", old, new))
        self.assertFalse(classify(".github/workflows/ci.yml", old, new.replace("v4", "v5"), frozenset({"actions/cache"})))

    def test_action_looking_text_in_scripts_env_inputs_must_be_reviewed(self):
        use = f"uses: actions/checkout@{A[:40]} # v7.0.1"
        for source in ("jobs:\n  unit:\n    steps:\n      - run: |\n        " + use,
                       "jobs:\n  unit:\n    steps:\n      - name: Example\n        run: |\n          " + use,
                       "jobs:\n  unit:\n    steps:\n      - name: |\n        " + use,
                       "jobs:\n  unit:\n    env:\n      - " + use,
                       "inputs:\n  unit:\n    steps:\n      - " + use):
            self.assertFalse(classify(".github/workflows/ci.yml", source, source.replace(A[:40], B[:40]).replace("7.0.1", "7.0.2")))

    def test_unknown_or_malformed_input_is_not_eligible(self):
        for path in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "sdk/python/pyproject.toml",
                     ".github/dependabot.yml", "images/kernel/Dockerfile", ".github/actions/ci/script.sh"):
            self.assertFalse(routine_change(path, b"foo", b"something = ["))
            self.assertFalse(routine_change(path, b"a", b"\xff"))
            self.assertFalse(routine_change(path, b"", b""))
        self.assertFalse(classify("Cargo.toml", "a = 0\n", "a = 0\n# comment\n"))


if __name__ == "__main__":
    unittest.main()
