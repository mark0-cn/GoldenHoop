import sys
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import weekly_dependencies as policy


BASE, HEAD = "a" * 40, "b" * 40
REPO = "mark0-cn/GoldenHoop"
BRANCH = "dependabot/weekly-dependencies-example"
MINOR = """- dependency-name: actions/checkout
  dependency-version: 7.1.0
  update-type: version-update:semver-minor
  dependency-group: weekly-dependencies"""
DIGEST = """- dependency-name: debian
  dependency-version: bookworm-slim
  dependency-group: weekly-dependencies"""


def signed(*entries):
    return {
        "sha": HEAD, "parents": [{"sha": BASE}], "author": {"login": policy.BOT},
        "committer": {"login": "web-flow"},
        "commit": {"verification": {"verified": True, "reason": "valid"},
                   "message": "Weekly\n\n---\nupdated-dependencies:\n" + "\n".join(entries) + "\n...\n"},
    }


class WeeklyDependencies(unittest.TestCase):
    def test_all_members_decide_the_batch(self):
        mixed = signed(MINOR, DIGEST)
        self.assertEqual(policy.certified_updates([mixed], BASE, HEAD), {"actions/checkout"})
        for item in (MINOR.replace("minor", "major"), MINOR.replace("minor", "unknown"),
                     DIGEST.replace("debian", "unknown"), MINOR.replace("weekly-dependencies", "other"),
                     MINOR.replace("  update-type:", "  update-type: surprise\n  update-type:")):
            with self.subTest(item=item), self.assertRaises(policy.Review):
                policy.certified_updates([signed(MINOR, item)], BASE, HEAD)

    def test_every_commit_must_be_certified_and_reach_the_tested_head(self):
        first = signed(MINOR)
        second = signed(DIGEST)
        second.update(sha="c"*40, parents=[{"sha": HEAD}])
        self.assertEqual(policy.certified_updates([first, second], BASE, second["sha"]), {"actions/checkout"})
        for key, replacement in (("author", {"login": "maintainer"}), ("committer", {"login": "user"}),
                                 ("parents", [{"sha": HEAD}, {"sha": BASE}]),
                                 ("commit", dict(second["commit"], verification={"verified": False}))):
            with self.subTest(key=key), self.assertRaises(policy.Review):
                policy.certified_updates([first, {**second, key: replacement}], BASE, second["sha"])
        for commits, base, head in (([], BASE, HEAD), ([first], BASE, second["sha"]), ([first], "d"*40, HEAD)):
            with self.assertRaises(policy.Review):
                policy.certified_updates(commits, base, head)

    def test_only_a_current_green_run_on_the_bots_own_pr_can_reach_the_diff(self):
        run = dict(id=100, run_attempt=2, path=".github/workflows/ci.yml", event="pull_request",
                   conclusion="success", head_repository={"full_name": REPO}, head_branch=BRANCH, head_sha=HEAD)
        pr = dict(state="open", draft=False, user={"login": policy.BOT}, number=42, commits=1,
                  base={"ref": "main", "repo": {"full_name": REPO}, "sha": BASE},
                  head={"ref": BRANCH, "repo": {"full_name": REPO}, "sha": HEAD})
        for reason in ("eligible", "old head", "draft", "fork", "not bot", "old attempt",
                       "failed CI", "missing commits", "new maintainer"):
            with self.subTest(reason=reason):
                current, event = deepcopy(pr), dict(run)
                if reason == "old head": current["head"]["sha"] = BASE
                if reason == "draft": current["draft"] = True
                if reason == "fork": current["head"]["repo"]["full_name"] = "another/repo"
                if reason == "not bot": current["user"]["login"] = "somebody"
                if reason == "failed CI": event["conclusion"] = "failure"
                if reason == "missing commits": current["commits"] = 2
                if reason == "new maintainer": current["body"] = "<summary>Maintainer changes</summary>"
                with (patch.object(policy, "api", side_effect=[[{"number": 42}], current]),
                      patch.object(policy, "verify_pr_gate", return_value=(100, 3 if reason == "old attempt" else 2)),
                      patch.object(policy, "pages", return_value=[[signed(MINOR)]]),
                      patch.object(policy, "inspect_tree", return_value=False) as inspect):
                    if reason == "eligible":
                        self.assertEqual(policy.decide(event, REPO), (42, HEAD, False))
                        inspect.assert_called_once_with(BASE, HEAD, {"actions/checkout"})
                    else:
                        with self.assertRaises(policy.Review):
                            policy.decide(event, REPO)
                        inspect.assert_not_called()

    def test_blob_inspection_preserves_mode_and_routes_pages(self):
        old = b"jobs:\n  verify:\n    steps:\n      - uses: actions/checkout@" + BASE.encode() + b" # v7.0.1\n"
        new = old.replace(BASE.encode(), HEAD.encode()).replace(b"v7.0.1", b"v7.0.2")
        def raw(mode):
            return f":100644 {mode} {BASE} {HEAD} M\0.github/workflows/ci.yml\0".encode()
        def responses(mode):
            return [b"", raw(mode), str(len(old)).encode(), old, str(len(new)).encode(), new]
        with patch.object(policy, "git", side_effect=responses("100644")):
            self.assertTrue(policy.inspect_tree(BASE, HEAD, frozenset()))
        with patch.object(policy, "git", side_effect=responses("100755")), self.assertRaises(policy.Review):
            policy.inspect_tree(BASE, HEAD, frozenset())


if __name__ == "__main__":
    unittest.main()
