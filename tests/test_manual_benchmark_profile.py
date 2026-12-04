"""Exercise provenance, field parsing and cleanup without perf privileges or running a sandbox."""

from collections import Counter
from contextlib import ExitStack
import hashlib
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import manual_benchmark_profile as profile


REV = "1a" * 20
ELF = "c9" * 20
BIN_SHA = "e3" * 32
META = dict(commit=REV, run_id="101", run_attempt="2")


def sample(pid, tid, role):
    return (f"    {pid}/{tid}    cpu-clock:u: \n"
            f"        7b8a goldenhoop_control::{role}::dispatch ({profile.DAEMON})\n"
            "        712f tokio::runtime::worker (/usr/lib/libfixture.so)\n\n")


class ProfileTests(unittest.TestCase):
    def test_cpu_stacks_keep_thread_group_and_frame_direction(self):
        text = sample(70, 72, "api") * 30 + "70/73  cpu-clock:u: 7aaa [unknown] ([unknown])\n"
        counts, stats = profile.stacks((text + "  PERF_RECORD_LOST lost 2\n").splitlines(), 70)
        self.assertEqual(counts, {("tokio::runtime::worker", "goldenhoop_control::api::dispatch"): 30,
                                  ("[unknown]",): 1})
        self.assertEqual(stats, dict(samples=31, unknown_leaf_samples=1, lost_samples=2, project_samples=30,
                                     multi_frame_samples=30, max_depth=2, unknown_leaf_reasons={"unmapped": 1}))
        for bad in (sample(72, 70, "api"), " 71/70  cpu-clock:u:\n", "70/0 cpu-clock:u:\n"):
            with self.subTest(bad=bad), self.assertRaisesRegex(profile.Unavailable, "unexpected process"):
                profile.stacks((text + bad).splitlines(), 70)
        for bad in (sample(70, 70, "api") * 29, text + "PERF_RECORD_LOST lost 4\n",
                    text.replace(str(profile.DAEMON), "/other/daemon"), text + "UNKNOWN\n"):
            with self.subTest(bad=bad[:80]), self.assertRaises(profile.Unavailable):
                profile.stacks(bad.splitlines(), 70)

    def test_only_static_role_bound_graph_can_be_served(self):
        fields = dict(META, build_id=ELF, role="worker", scenario="steady")
        data = profile.render(Counter({("root", "<impl::work>"): 100, ("root", "other"): 50}),
                              profile.graph_title(**fields))
        profile.validate_svg(data, **fields)
        self.assertIn(b"&lt;impl::work&gt; (100 samples, 66.7%)", data)
        with self.assertRaises(ValueError):
            profile.validate_svg(data, **dict(fields, role="api"))
        for bad in (data.replace(b"<g>", b"<g onclick='test'>"), data.replace(b"<g>", b"<g><script/>"),
                    data.replace(b"#262313", b"url(other.svg)"), b"<?xml-stylesheet href='bad'?>" + data):
            with self.assertRaises(ValueError):
                profile.validate_svg(bad, **fields)

    def test_off_never_reads_processes_or_replays(self):
        replay = Mock()
        with patch.object(profile, "identity") as read:
            result = profile.capture("off", None, replay, **META)
        self.assertEqual(result["status"], "disabled")
        read.assert_not_called()
        replay.assert_not_called()

    def exercise_capture(self, out, *, changed_pid=False, failed_work=False, contaminated=False, poor_roles=()):
        ids = {role: profile.Identity(70 + i, 500 + i, 800, ELF, BIN_SHA) for i, role in enumerate(profile.ROLES)}
        reads = Counter()
        temp_dirs = []

        def identity(role):
            reads[role] += 1
            if changed_pid and role == "worker" and reads[role] == 2:
                return profile.Identity(71, 555, 800, ELF, BIN_SHA)  # same PID and binary after a restart
            return ids[role]

        def record(role, ident, temp, _stack):
            temp_dirs.append(temp)
            (temp / (role + ".perf.data")).write_bytes(b"private stack bytes")
            return Mock()

        def command(*args, stdout=None, **kwargs):
            if args[1] == "buildid-list":
                return f"{ELF} {profile.DAEMON}\n".encode()
            role = Path(args[args.index("-i") + 1]).name.split(".")[0]
            pid = ids[role].pid if not contaminated or role != "worker" else ids["api"].pid
            if role in poor_roles:
                stdout.write(f"{pid}/{pid + 22} cpu-clock:u: 7aaa [unknown] ([unknown])\n" * 30)
            else:
                stdout.write(sample(pid, pid + 22, role) * 30)

        with ExitStack() as stack:
            for name, fn in (("identity", identity), ("command", command), ("record", record), ("stop", lambda _: 0)):
                stack.enter_context(patch.object(profile, name, fn))
            replay = Mock(return_value=not failed_work)
            result = profile.capture("steady", out, replay, **META, expected_binary_sha256=BIN_SHA)
        replay.assert_called_once()
        self.assertEqual(replay.call_args.args[0], "steady")
        self.assertTrue(temp_dirs and all(not root.exists() for root in temp_dirs))
        return result

    def test_complete_pair_and_no_raw_data(self):
        with tempfile.TemporaryDirectory() as name:
            out = Path(name)
            result = self.exercise_capture(out)
            self.assertEqual(result.get("reason", result["status"]), "ok")
            self.assertEqual(result["binary_sha256"], BIN_SHA)
            self.assertEqual({p.name for p in out.iterdir()}, {"worker.svg", "api.svg"})
            for role in profile.ROLES:
                row = result["profiles"][role]
                svg = (out / row["file"]).read_bytes()
                self.assertEqual(hashlib.sha256(svg).hexdigest(), row["sha256"])
                self.assertIn(f"goldenhoop_control::{role}::dispatch".encode(), svg)
                self.assertNotIn(b"/usr/", svg)
                self.assertNotIn(b"private stack", svg)
                self.assertEqual(row["samples"], 30)

    def test_quality_is_independent_for_each_process(self):
        for rejected in (("api",), ("worker",), profile.ROLES):
            with self.subTest(rejected=rejected), tempfile.TemporaryDirectory() as name:
                out = Path(name)
                result = self.exercise_capture(out, poor_roles=rejected)
                good = set(profile.ROLES) - set(rejected)
                self.assertEqual(result["status"], "partial" if good else "unavailable")
                self.assertEqual(set(result["errors"]), set(rejected))
                self.assertEqual(set(result.get("profiles", {})), good)
                self.assertEqual({p.name for p in out.iterdir()}, {f"{role}.svg" for role in good})
                for role in rejected:
                    self.assertEqual(result["diagnostics"][role]["unknown_leaf_samples"], 30)

    def test_low_quality_does_not_mask_mismatched_worker_identity(self):
        with tempfile.TemporaryDirectory() as name:
            result = self.exercise_capture(Path(name), poor_roles=("api",), contaminated=True)
            self.assertEqual(result["status"], "unavailable")
            self.assertIn("unexpected process", result["reason"])
            self.assertEqual(list(Path(name).iterdir()), [])

    def test_invalid_replay_or_worker_discards_both_graphs(self):
        for flag in ("changed_pid", "failed_work", "contaminated"):
            with self.subTest(flag=flag), tempfile.TemporaryDirectory() as name:
                result = self.exercise_capture(Path(name), **{flag: True})
                self.assertEqual(result["status"], "unavailable")
                self.assertEqual(result["replay_succeeded"], flag != "failed_work")
                self.assertNotIn("profiles", result)
                self.assertEqual(list(Path(name).iterdir()), [])

    def test_same_build_id_but_wrong_benchmark_binary_is_rejected(self):
        with patch.object(profile, "identity", side_effect=[
                profile.Identity(70, 1, 800, ELF, BIN_SHA), profile.Identity(71, 1, 900, ELF, "a" * 64)]):
            replay = Mock()
            result = profile.capture("steady", None, replay, **META, expected_binary_sha256=BIN_SHA)
        self.assertEqual(result["status"], "unavailable")
        self.assertIn("measured executable", result["reason"])
        replay.assert_not_called()


if __name__ == "__main__":
    unittest.main()
