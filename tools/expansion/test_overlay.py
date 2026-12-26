"""Offline release data and immutability checks for the Winterfest overlay."""
from collections import Counter
from copy import deepcopy
import json
import sys
from pathlib import Path
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from expansion import BASE_SHA256, INDEX_SHA256, apply, rules_digest  # noqa: E402
from expansion.official import BASE, INDEX, digest  # noqa: E402

WINTER_BUNDLE = Path(__file__).resolve().parents[2] / "data" / "bundle_winter.json"


class ReleaseTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.source = json.loads(BASE.read_bytes())
        cls.index = json.loads(INDEX.read_bytes())
        cls.current = apply(cls.source)

    def test_source_and_new_identity(self):
        self.assertEqual(digest(self.source), BASE_SHA256)
        self.assertEqual(digest(self.index), INDEX_SHA256)
        for document in (self.source, self.current):
            self.assertEqual(rules_digest(document), document["rules_sha256"])
        self.assertNotEqual(self.source["rules_sha256"], self.current["rules_sha256"])
        self.assertEqual(apply(self.source), self.current)

    def test_invalid_baseline_and_double_application_are_rejected(self):
        bad = deepcopy(self.source)
        bad["cards"][0]["cost"] += 1
        with self.assertRaises(ValueError):
            apply(bad)
        with self.assertRaises(ValueError):
            apply(self.current)

    def test_legacy_tokens_and_reviewed_rule_changes(self):
        for key, rows in self.source.items():
            if not isinstance(rows, list):
                continue
            expected = deepcopy(rows)
            if key == "listener_defs":
                listener, = dict(expected)[10361120]
                self.assertEqual((listener["turn_scope"], listener["once_per_turn"]), ("any_turn", False))
                listener.update(turn_scope="owner_turn", once_per_turn=True)
            if key == "rules":
                rule, = (r for r in expected if r["card_id"] == 10813310 and r["trigger"] == "play")
                rule["operations"][0]["simultaneous_with_next"] = True
            self.assertEqual(self.current[key][:len(rows)], expected, key)

    def test_inventory_and_printed_values(self):
        cards = self.current["cards"]
        self.assertEqual(len({c["card_id"] for c in cards}), 1064)
        added = cards[982:]
        self.assertEqual([c["card_id"] for c in added], [r[0] for r in self.index["cards"]])
        self.assertEqual(Counter(c["class_id"] for c in added if c["is_collectible"]),
                         {0: 8, **dict.fromkeys(range(1, 8), 10)})
        self.assertEqual({c["card_id"] for c in added if not c["is_collectible"]},
                         {90001120, 90001130, 90001140, 90064220})
        for c, row in zip(added, self.index["cards"]):
            self.assertEqual([c["name"], c["card_set_id"], c["class_id"], c["card_type"], c["cost"],
                              c["attack"] or 0, c["life"] or 0, c["tribe_id"], c["keywords"]], row[1:])
        self.assertEqual(sum(c["is_collectible"] for c in cards), 965)

    def test_unique_programs_forms_and_crest_sources(self):
        keys = [(r["card_id"], r["trigger"]) for r in self.current["rules"]]
        self.assertEqual(len(keys), len(set(keys)))
        for table in ("play_modes", "activation_defs", "passives", "listener_defs",
                      "emblem_defs", "intrinsic_keyword_defs"):
            rows = self.current[table]
            self.assertEqual(len(dict(rows)), len(rows), table)
        fresh = {c["card_id"] for c in self.current["cards"][982:]}
        forms = [(k, m["mode_id"]) for k, rows in self.current["play_modes"] if k in fresh for m in rows]
        self.assertEqual(len(set(forms)), 17)
        self.assertIn((11144120, "crystallize_2"), forms)
        self.assertEqual(dict(self.current["activation_defs"])[11144120]["cost"], 0)
        self.assertEqual(sorted(v["source_card_id"] + 2 for _, v in self.current["emblem_defs"]
                                if v["source_card_id"] in fresh), self.index["crests"])

    def test_generated_bundle_matches_overlay(self):
        if WINTER_BUNDLE.exists():
            on_disk = json.loads(WINTER_BUNDLE.read_bytes())
            self.assertEqual(on_disk, self.current)


if __name__ == "__main__":
    unittest.main()
