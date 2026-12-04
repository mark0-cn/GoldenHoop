"""Exercise real perf/Rust symbol spellings and public diagnostics without a sampling run."""

import unittest

from manual_benchmark_profile import DAEMON, QualityError, stacks


def event(*frames):
    return "71/74 cpu-clock:u:\n" + "".join(f"   2a {name} ({dso})\n" for name, dso in frames) + "\n"


class SymbolTests(unittest.TestCase):
    def test_rust_closures_array_types_and_long_monomorphizations_are_symbols(self):
        closure = "goldenhoop_control::worker::{closure#0}::{closure#1}"
        # The application name can occur after the common prefix of a long generic symbol.
        generic = "core::ptr::drop_in_place::<" + ("Type<[u8; 32]>," * 150) + "goldenhoop_control::State"
        texts = [event((leaf, DAEMON), ("tokio::task", DAEMON))
                 for leaf in (closure, generic + "A>", generic + "B>")]
        counts, stats = stacks(("".join(texts) * 10).splitlines(), 71)
        self.assertEqual(stats["unknown_leaf_samples"], 0)
        self.assertEqual(stats["project_samples"], 30)
        self.assertEqual(len(counts), 3)
        self.assertIn(("tokio::task", closure), counts)
        self.assertTrue(all(len(chain[-1]) <= 250 for chain in counts))

    def test_missing_symbol_buckets_are_disjoint_and_never_create_a_known_frame(self):
        raw = "".join((event(), event(("[unknown]", "[unknown]")), event(("0x7abc", DAEMON)),
                       event(("??", "/usr/lib/x86_64-linux-gnu/libc.so.6")),
                       event(("[unknown]", "/usr/lib/libc-2.31.so")),
                       event(("[unknown]", "/private/path/to/other.so")),
                       event(("goldenhoop::<secret@/private/path/token>", DAEMON)),
                       event(("goldenhoop::entry::<0x7abc>", DAEMON)))) * 4
        with self.assertRaises(QualityError) as caught:
            stacks(raw.splitlines(), 71)
        stats = caught.exception.stats
        self.assertEqual(stats["unknown_leaf_reasons"], {"empty_stack": 4, "unmapped": 4, "daemon_no_symbol": 4,
                                                        "libc_no_symbol": 8, "shared_object_no_symbol": 4,
                                                        "redacted_name": 8})
        self.assertEqual(stats["unknown_leaf_samples"], stats["samples"])
        self.assertEqual(stats["project_samples"], 0)
        self.assertEqual(stats["multi_frame_samples"], 0)
        self.assertEqual(stats["max_depth"], 1)
        for marker in ("/private", "token", "0x7abc"):
            self.assertNotIn(marker, str(caught.exception) + repr(stats))

    def test_ancestor_can_identify_service_but_only_leaf_counts_toward_quality(self):
        unknown = event(("[unknown]", "/private/libsqlite3.so"), ("goldenhoop_store::lookup", DAEMON))
        known = event(("sqlite3_step", "/private/libsqlite3.so"), ("goldenhoop_store::lookup", DAEMON))
        _, stats = stacks((unknown * 15 + known * 15).splitlines(), 71)
        self.assertEqual((stats["samples"], stats["project_samples"], stats["unknown_leaf_samples"]), (30, 30, 15))
        with self.assertRaises(QualityError) as caught:
            stacks((unknown * 16 + known * 14).splitlines(), 71)
        self.assertEqual(caught.exception.stats["unknown_leaf_reasons"], {"shared_object_no_symbol": 16})
        spoofed = event(("not_an_app", "/usr/lib/libc.so.6"), ("goldenhoop_store::lookup", "/other/goldenhoopd"))
        with self.assertRaises(QualityError) as caught:
            stacks((spoofed * 30).splitlines(), 71)
        self.assertEqual(caught.exception.stats["project_samples"], 0)


if __name__ == "__main__":
    unittest.main()
