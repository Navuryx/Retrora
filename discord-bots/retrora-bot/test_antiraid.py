"""Unit tests for Retrora Discord bot anti-raid, anti-nuke, and backup/restore helpers."""

import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

import antiraid


class AntiRaidTests(unittest.TestCase):
    def test_sliding_counter_triggers_and_expires(self):
        c = antiraid.SlidingCounter()
        self.assertEqual(c.record("channel_delete", 123, 15, now=10.0), 1)
        self.assertEqual(c.record("channel_delete", 123, 15, now=14.0), 2)
        self.assertEqual(c.record("channel_delete", 123, 15, now=30.0), 1)
        c.clear_actor(123)
        self.assertEqual(c.record("channel_delete", 123, 15, now=31.0), 1)

    def test_raid_join_tracker_detects_burst(self):
        r = antiraid.RaidJoinTracker()
        ids = []
        for i in range(6):
            ids = r.record(1000 + i, 10, now=50.0 + i * 0.5)
        self.assertEqual(len(ids), 6)
        after = r.record(2000, 10, now=70.0)
        self.assertEqual(after, [2000])

    def test_is_immune_owner_bot_and_whitelist(self):
        guild = SimpleNamespace(owner_id=111)
        cfg = {"whitelist": ["333", 444]}
        self.assertTrue(antiraid.is_immune(guild, 111, 222, cfg))
        self.assertTrue(antiraid.is_immune(guild, 222, 222, cfg))
        self.assertTrue(antiraid.is_immune(guild, 333, 222, cfg))
        self.assertTrue(antiraid.is_immune(guild, 444, 222, cfg))
        self.assertFalse(antiraid.is_immune(guild, 555, 222, cfg))

    def test_resolve_snapshot_blocks_path_traversal(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            good = d / "guild-99-20261229-000000Z.json"
            good.write_text("{}", encoding="utf-8")
            latest = d / "latest-99.json"
            latest.write_text("{}", encoding="utf-8")
            self.assertEqual(antiraid.resolve_snapshot(d, 99, "latest"), latest)
            self.assertEqual(antiraid.resolve_snapshot(d, 99, good.name), good)
            self.assertIsNone(antiraid.resolve_snapshot(d, 99, "../secret.json"))
            self.assertIsNone(antiraid.resolve_snapshot(d, 99, "sub/file.json"))
            self.assertIsNone(antiraid.resolve_snapshot(d, 99, "bad\\file.json"))

    def test_prune_snapshots_keeps_newest(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            for i in range(5):
                (d / f"guild-99-20261229-00000{i}Z.json").write_text("{}", encoding="utf-8")
            antiraid.prune_snapshots(d, 99, 2)
            remaining = [p.name for p in antiraid.list_snapshots(d, 99)]
            self.assertEqual(
                remaining,
                ["guild-99-20261229-000004Z.json", "guild-99-20261229-000003Z.json"],
            )


if __name__ == "__main__":
    unittest.main()
