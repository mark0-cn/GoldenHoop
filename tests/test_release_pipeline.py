"""Check release input, exact candidate contents and workflow authorization."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import release_pipeline as pipeline
import release_version as release


class ReleaseCandidate(unittest.TestCase):
    def test_version_formats_and_precedence(self):
        examples = {"0.1.0-alpha.3": "0.1.0a3", "0.1.0-beta.1": "0.1.0b1",
                    "0.1.0-rc.2": "0.1.0rc2", "0.1.0": "0.1.0", "1.0.0": "1.0.0"}
        order = []
        for version, python_version in examples.items():
            precedence, mapped = release.parse(version)
            order.append(precedence)
            self.assertEqual(mapped, python_version)
        self.assertEqual(sorted(set(order)), order)
        for version in ("v0.1.0", "01.1.0", "0.01.0", "0.1.00", "0.1", "0.1.0-alpha",
                        "0.1.0-alpha.0", "0.1.0-alpha.03", "0.1.0-RC.1", "0.1.0-dev.1",
                        " 0.1.0", "0.1.0\n", "0.1.0+build.1", "０.１.０", "18446744073709551616.0.0"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                release.parse(version)

    def test_candidate_has_exact_version_files_and_no_workflow_change(self):
        with tempfile.TemporaryDirectory(prefix="goldenhoop-version-test-") as folder, \
                patch.object(release, "ROOT", Path(folder)), patch.object(release, "record_latest_release"):
            root = Path(folder)

            def git(*args):
                return subprocess.check_output(
                    ["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", *args],
                    cwd=root, text=True).strip()

            def commit(message):
                git("add", ".")
                git("commit", "-qm", message)
                return git("rev-parse", "HEAD")

            def write(filename, content):
                path = root / filename
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content, encoding="utf-8", newline="\n")

            git("init", "-q")
            git("config", "core.autocrlf", "false")
            git("commit", "--allow-empty", "-qm", "Previous source")
            retired = git("rev-parse", "HEAD")
            write("Cargo.toml", '[workspace]\nmembers = ["crates/example"]\n\n[workspace.package]\n'
                  'version = "0.1.0-alpha.2"\n\n[workspace.dependencies]\n'
                  'example = { version = "=0.1.0-alpha.2", path = "crates/example" }\n')
            write("Cargo.lock", 'version = 4\n\n[[package]]\nname = "example"\nversion = "0.1.0-alpha.2"\n')
            write("crates/example/Cargo.toml", '[package]\nname = "example"\nversion.workspace = true\n')
            write("sdk/python/pyproject.toml", '[project]\nname = "example"\nversion = "0.1.0a2"\n')
            write("spec/domain.openapi.json", '{"info": {"version": "0.1.0-alpha.2"}}\n')
            write("packaging/releases.json", json.dumps({"published": [], "retired": [
                {"version": "0.1.0-alpha.2", "source_commit": retired}]}, indent=2) + "\n")
            base = commit("Protected source")
            self.assertEqual(release.check()[0], "0.1.0-alpha.2")
            with self.assertRaisesRegex(ValueError, "must be greater"):
                release.prepare("0.1.0-alpha.2")
            version = "0.1.0-alpha.3"
            release.prepare(version)
            self.assertIn('version = "0.1.0a3"', release.read("sdk/python/pyproject.toml"))
            notes = Path(f"docs/releases/{version}.md")
            self.assertIn(f"# GoldenHoop {version}\n", release.read(notes))
            candidate = commit("Update the version")
            (root / notes).unlink()
            with self.assertRaisesRegex(ValueError, "missing release notes"):
                release.check(eligible=True)
            git("restore", "--", notes.as_posix())
            write(".github/workflows/modified.yml", "name: unexpected\n")
            git("add", ".")
            git("commit", "--amend", "--no-edit", "-q")
            forged = git("rev-parse", "HEAD")
            git("checkout", "--detach", "-q", base)
            release.verify_candidate(version, candidate, base)
            with self.assertRaisesRegex(ValueError, "outside the version update"):
                release.verify_candidate(version, forged, base)

    def test_existing_tag_stops_before_preparation(self):
        with patch.object(pipeline, "tag_revision", return_value="a" * 40), patch.object(pipeline, "prepare") as edit:
            with self.assertRaisesRegex(ValueError, "already has a Git tag"):
                pipeline.start("0.1.0-alpha.3", False)
            edit.assert_not_called()

    def test_notes_list_integrated_changes_once_and_link_to_the_version(self):
        with tempfile.TemporaryDirectory(prefix="goldenhoop-notes-test-") as folder, \
                patch.object(release, "ROOT", Path(folder)):
            def git(*args):
                return release.capture("git", "-c", "user.name=Fixture", "-c",
                                       "user.email=fixture@example.invalid", *args)

            git("init", "-q", "-b", "main")
            git("commit", "--allow-empty", "-qm", "Previous release")
            since = git("rev-parse", "HEAD")
            git("commit", "--allow-empty", "-qm", "Direct fix")
            git("switch", "-qc", "feature")
            git("commit", "--allow-empty", "-qm", "Internal implementation step")
            git("switch", "-q", "main")
            git("merge", "-q", "--no-ff", "feature", "-m", "Merge pull request #42 from org/feature",
                "-m", "Support snapshots", "-m", "Internal PR description")
            git("commit", "--allow-empty", "-qm", "Squashed change (#43)")

            notes = release.release_notes("0.2.0", since)
            self.assertEqual(notes.split("## Changes\n\n")[1].splitlines(),
                             ["- Squashed change (#43)", "- Support snapshots (#42)", "- Direct fix"])
            docs = f"https://github.com/{release.REPO}/blob/v0.2.0/docs"
            self.assertIn(f"[Quickstart]({docs}/quickstart.md)", notes)
            self.assertIn(f"[Tested configurations]({docs}/runtime-capabilities.md)", notes)


class AcceptanceBinding(unittest.TestCase):
    def test_only_bot_dispatch_with_the_matching_successful_request_is_accepted(self):
        repo = {"full_name": release.REPO}
        stage = {"id": 17, "head_sha": "b" * 40, "head_branch": "release-candidates/v0.2.0/13-2",
                 "path": pipeline.ACCEPTANCE, "repository": repo, "head_repository": repo,
                 "event": "workflow_dispatch", "actor": {"login": "github-actions[bot]"},
                 "display_title": "Acceptance: release", "status": "completed", "conclusion": "success"}
        origin = {"id": 13, "run_attempt": 2, "head_sha": "a" * 40, "head_branch": "main",
                  "path": pipeline.RELEASE, "repository": repo, "head_repository": repo,
                  "event": "workflow_dispatch", "display_title": "Release v0.2.0",
                  "status": "completed", "conclusion": "success"}
        with patch.object(pipeline, "api", {"actions/runs/17": stage, "actions/runs/13/attempts/2": origin}.__getitem__):
            self.assertEqual(pipeline.acceptance_run("17"),
                             ("0.2.0", stage["head_branch"], stage["head_sha"], origin["head_sha"], True))
            stage["conclusion"] = "failure"
            self.assertFalse(pipeline.acceptance_run("17")[-1])
            origin["display_title"] = "Check v0.2.0"
            with self.assertRaisesRegex(ValueError, "no matching release request"):
                pipeline.acceptance_run("17")
            stage["actor"]["login"] = "someone-else"
            with self.assertRaisesRegex(ValueError, "started by Release"):
                pipeline.acceptance_run("17")


if __name__ == "__main__":
    unittest.main()
