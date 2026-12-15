"""Check release input, exact candidate contents and workflow authorization."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import release_pipeline as pipeline
import release_version as release
import sync_docs


def workflow_environment(**overrides):
    # patch.dict(os.environ) clears and repopulates every native variable.
    # Windows drops empty values during that cycle, including indexed Git
    # configuration. Mock the mapping used by this in-process workflow only.
    return patch.object(os, "environ", {**os.environ, **overrides})


class ReleaseCandidate(unittest.TestCase):
    def test_guide_pins_advance_without_rewriting_old_wizard_instructions(self):
        current = sync_docs.source_blocks(release.ROOT)
        self.assertIn("GOLDENHOOP_IMAGE", current["python-probe"])
        self.assertIn("local-gvisor", current["managed-client"])
        for snippet in ("service-start", "compose-client"):
            self.assertIn("GOLDENHOOP_PROFILE=local-runc-dev", current[snippet])
        with tempfile.TemporaryDirectory(prefix="goldenhoop-guides-") as folder:
            root = Path(folder)
            for path, contents in release.guide_edits("2.4.0-rc.7").items():
                dest = root / path
                dest.parent.mkdir(parents=True, exist_ok=True)
                dest.write_text(contents, encoding="utf-8")
            sync_docs.sync(root)
            blocks = sync_docs.source_blocks(root)
            for snippet in ("service-load", "compose-start", "install-release"):
                self.assertIn("release_tag=v2.4.0-rc.7", blocks[snippet])
            self.assertIn("goldenhoop==2.4.0rc7", blocks["python-install"])
            self.assertIn("goldenhoop-offline-linux-amd64-2.4.0-rc.7.tar.gz", blocks["install-offline"])
            for file in ("README.md", "README.zh-CN.md", "docs/download.md", "docs/download.zh-CN.md"):
                text = (root / file).read_text(encoding="utf-8")
                self.assertIn("v0.1.0-beta.3", text)
                self.assertIn(blocks["install-release"], text)
            broken = root / "README.md"
            broken.write_text(broken.read_text(encoding="utf-8").replace("v2.4.0-rc.7", "v2.4.0-rc.8"), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "install-release differs"):
                sync_docs.sync(root)
            sync_docs.sync(root, write=True)
            sync_docs.sync(root)

    def test_installer_snippet_requires_exactly_one_checksum_and_complete_download(self):
        bash = shutil.which("bash")
        if os.name == "nt" and shutil.which("git"):
            bash = str(Path(shutil.which("git")).resolve().parents[1] / "bin" / "bash.exe")
        if not bash or not Path(bash).is_file():
            self.skipTest("Bash is required for the installer example")
        probe = r"""
curl() {
  if [[ "$*" == *"/goldenhoop-install.sh"* ]]; then
    printf 'fixture\n' > goldenhoop-install.sh
    [[ $scenario != incomplete-script ]]
    return
  fi
  # Match the release manifest's two-space format on Git Bash as well as Linux.
  line="$(sha256sum goldenhoop-install.sh | cut -d ' ' -f1)  goldenhoop-install.sh"
  case "$scenario" in
    mismatch) printf '%064d  goldenhoop-install.sh\n' 0 ;;
    missing) printf 'unrelated\n' ;;
    duplicate) printf '%s\n' "$line" "$line" ;;
    incomplete-list) printf '%s\n' "$line"; return 18 ;;
    valid) printf '%s\n' "$line" ;;
  esac > "${!#}"
}
sudo() { [[ "$*" == 'bash goldenhoop-install.sh' ]] && printf 'wizard started\n'; }
"""
        script = probe + sync_docs.source_blocks(release.ROOT)["install-release"]
        for scenario in ("valid", "missing", "mismatch", "duplicate", "incomplete-script", "incomplete-list"):
            with self.subTest(scenario=scenario), tempfile.TemporaryDirectory() as folder:
                result = subprocess.run([bash, "--noprofile", "--norc", "-c", script], cwd=folder,
                                        env={**os.environ, "scenario": scenario},
                                        capture_output=True, text=True, timeout=15)
                self.assertEqual(result.returncode == 0, scenario == "valid", result.stderr)
                self.assertEqual("wizard started" in result.stdout, scenario == "valid")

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
            write("sdk/typescript/package.json", '{"version": "0.1.0-alpha.2"}\n')
            write("sdk/typescript/package-lock.json",
                  '{"version": "0.1.0-alpha.2", "packages": {"": {"version": "0.1.0-alpha.2"}, '
                  '"node_modules/example": {"version": "0.1.0-alpha.2"}}}\n')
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
            lock = json.loads(release.read("sdk/typescript/package-lock.json"))
            self.assertEqual((lock["version"], lock["packages"][""]["version"]), (version,version))
            self.assertEqual(lock["packages"]["node_modules/example"]["version"], "0.1.0-alpha.2")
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

    def test_request_dispatches_release_on_the_exact_candidate_ref_only_outside_dry_run(self):
        version, base, revision = "0.1.0-beta.1", "a" * 40, "b" * 40
        branch = f"release-candidates/v{version}/13-2"
        dispatch = ("gh", "workflow", "run", "release-linux.yml", "--repo", release.REPO,
                    "--ref", branch, "-f", f"version={version}")
        with workflow_environment(GITHUB_SHA=base, GITHUB_RUN_ID="13", GITHUB_RUN_ATTEMPT="2"), \
                patch.object(pipeline, "tag_revision", return_value=None), patch.object(pipeline, "require_main"), \
                patch.object(pipeline, "api", return_value=[]), patch.object(pipeline, "prepare", return_value=[]), \
                patch.object(pipeline, "run") as run, patch.object(pipeline, "summary") as summary, \
                patch.object(pipeline, "capture", side_effect=[base, base, revision, ""]) as capture:
            pipeline.start(version, True)
            self.assertEqual(capture.call_count, 1)
            run.assert_not_called()
            pipeline.start(version, False)
            capture.assert_called_with(*dispatch)
            self.assertIn(f"release-linux.yml?branch={branch}", summary.call_args.args[0])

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
            self.assertIn("export GOLDENHOOP_VERSION=v0.2.0", notes)
            self.assertIn("sudo bash goldenhoop-install.sh", notes)
            self.assertIn("release_tag=v0.2.0", notes)
            self.assertIn("sha256sum --strict -c -", notes)
            self.assertIn("download.md#assets", notes)
            self.assertIn("interactive-installation.zh-CN.md", notes)
            self.assertIn("releases/download/v0.2.0/goldenhoop-compose.yaml", notes)


class AcceptanceBinding(unittest.TestCase):
    def setUp(self):
        self.version = "0.1.0-beta.1"
        repo = {"full_name": release.REPO}
        self.stage = {"id": 17, "run_attempt": 3, "head_sha": "b" * 40, "path": pipeline.ACCEPTANCE,
                      "repository": repo, "head_repository": repo, "event": "workflow_dispatch",
                      "actor": {"login": pipeline.BOT}, "display_title": "Acceptance: release",
                      "status": "completed", "conclusion": "success"}
        self.origin = {"id": 13, "run_attempt": 2, "head_sha": "a" * 40, "head_branch": "main",
                       "path": pipeline.RELEASE, "repository": repo, "head_repository": repo,
                       "event": "workflow_dispatch", "status": "completed", "conclusion": "success"}
        self.set_version(self.version)
        runs = {"actions/runs/17": self.stage, "actions/runs/13/attempts/2": self.origin}
        self.enterContext(patch.object(pipeline, "api", side_effect=runs.__getitem__))
        self.sleep = self.enterContext(patch("release_pipeline.time.sleep"))
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.output = folder / "output"
        self.enterContext(workflow_environment(GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_ACTOR="maintainer",
                                     GITHUB_OUTPUT=str(self.output), GITHUB_STEP_SUMMARY=str(folder / "summary")))

    def set_version(self, version):
        self.version = version
        self.stage["head_branch"] = f"release-candidates/v{version}/13-2"
        self.origin["display_title"] = f"Release v{version}"

    def decisions(self, *, auto=False, signed=False):
        with workflow_environment(GITHUB_ACTOR=pipeline.BOT if auto else "maintainer"):
            self.output.write_text("", encoding="utf-8")
            pipeline.route("17", self.version, signed)
            values = dict(line.split("=", 1) for line in self.output.read_text(encoding="utf-8").splitlines())
            self.assertEqual((values["version"], values["branch"], values["revision"], values["base"]),
                             (self.version, self.stage["head_branch"], self.stage["head_sha"], self.origin["head_sha"]))
            return values["ready"], values["failed"]

    def test_only_the_original_request_and_its_own_acceptance_are_accepted(self):
        for record, field, value in (
            (self.stage, "actor", {"login": "maintainer"}), (self.stage, "path", ".github/workflows/ci.yml"),
            (self.stage, "event", "push"), (self.stage, "head_repository", {"full_name": "fork/example"}),
            (self.stage, "repository", {"full_name": "fork/example"}), (self.stage, "head_branch", "main"),
            (self.stage, "head_sha", "wrong"), (self.stage, "display_title", "Acceptance: weekly"),
            (self.origin, "run_attempt", 1), (self.origin, "status", "in_progress"),
            (self.origin, "conclusion", "failure"), (self.origin, "head_branch", "dev"), (self.origin, "path", pipeline.ACCEPTANCE),
            (self.origin, "display_title", f"Check v{self.version}"),
            (self.origin, "display_title", f"Resume v{self.version}"),
        ):
            with self.subTest(field=field, value=value), patch.dict(record, {field: value}), self.assertRaises(ValueError):
                pipeline.acceptance_run("17", self.version, wait=True)
        with self.assertRaisesRegex(ValueError, "version does not match"):
            pipeline.acceptance_run("17", "1.0.0", wait=True)
        self.sleep.assert_not_called()

    def test_wrapped_and_existing_direct_acceptance_remain_bound_to_the_same_origin(self):
        for path in (pipeline.RELEASE, pipeline.ACCEPTANCE):
            with self.subTest(path=path), patch.dict(self.stage, path=path):
                self.assertEqual(self.decisions(), ("true", "false"))
                with patch.dict(self.origin, display_title="Acceptance: release"), self.assertRaises(ValueError):
                    self.decisions()

    def test_only_valid_automatic_callback_waits_for_final_conclusion(self):
        self.stage.update(status="in_progress", conclusion=None)
        with self.assertRaisesRegex(ValueError, "has not completed"):
            self.decisions()
        self.sleep.assert_not_called()
        self.sleep.side_effect = lambda _: self.stage.update(status="completed", conclusion="success")
        self.assertEqual(self.decisions(auto=True), ("true", "false"))
        self.sleep.assert_called_once()
        self.stage["conclusion"] = "cancelled"
        self.assertEqual(self.decisions(auto=True), ("false", "true"))
        with self.assertRaisesRegex(ValueError, "successful acceptance"):
            self.decisions()

    def test_callback_wait_is_bounded_and_rejects_a_changed_attempt(self):
        self.stage.update(status="in_progress", conclusion=None)
        with self.assertRaisesRegex(ValueError, "has not completed"):
            self.decisions(auto=True)
        self.assertGreater(self.sleep.call_count, 0)
        self.assertLessEqual(sum(call.args[0] for call in self.sleep.call_args_list), 120)
        self.sleep.side_effect = lambda _: self.stage.update(run_attempt=4, status="completed", conclusion="success")
        with self.assertRaisesRegex(ValueError, "attempt changed"):
            self.decisions(auto=True)

    def test_manual_resume_and_hardware_evidence_policy(self):
        for version in ("0.1.0-beta.1", "0.2.0", "1.0.0-rc.1"):
            self.set_version(version)
            with self.subTest(version=version):
                self.assertEqual(self.decisions(), ("true", "false"))
                self.assertEqual(self.decisions(auto=True), ("true", "false"))
                with self.assertRaisesRegex(ValueError, "only accepted"):
                    self.decisions(signed=True)
        self.set_version("1.0.0")
        self.assertEqual(self.decisions(auto=True), ("false", "false"))
        with self.assertRaisesRegex(ValueError, "only accepted"):
            self.decisions(auto=True, signed=True)
        with self.assertRaisesRegex(ValueError, "require signed"):
            self.decisions()
        self.assertEqual(self.decisions(signed=True), ("true", "false"))
        self.sleep.assert_not_called()


if __name__ == "__main__":
    unittest.main()
