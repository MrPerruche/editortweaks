"""Tests of `etlib/keys.py`: `python tools/test_keys.py`."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from etlib import keys  # noqa: E402
from etlib.keys import ALT, COVERED, CTRL, ELSEWHERE, LIVE, OFF, OTHER, SHIFT, THROUGH  # noqa: E402


def game(name, asked, *bound):
    return {"name": name, "label": name, "in": "Editor", "hidden": False, "asked": asked,
            "keys": [list(key) for key in bound]}


def mod(name, *bound, when=""):
    return {"name": name, "label": name, "in": "Mod", "hidden": False, "when": when,
            "keys": [list(key) for key in bound]}


def states(snapshot, key, held):
    return {binding.action: state for state, binding in keys.on_key(snapshot.by_name[key], held)}


class Keys(unittest.TestCase):
    def test_answers_go_to_their_actions(self):
        snapshot = keys.Snapshot({
            "actions": [game("A", [0, 1], ("G", 71, 0)), mod("B", ("G", 71, 0)), game("C", [], ("G", 71, 0)),
                        game("D", [1], ("G", 71, 0)), mod("E", ("G", 71, 0))],
            # A: hidden in the first component, enabled in the second. B: not now. D: disabled.
            "live": "20213"})
        self.assertEqual([(b.state, b.component) for b in snapshot.bindings],
                         [(LIVE, 1), (OFF, -1), (ELSEWHERE, -1), (OFF, 1), (ELSEWHERE, -1)])

    def test_more_modifiers_cover_fewer(self):
        snapshot = keys.Snapshot({
            "actions": [game("Plain", [0], ("Z", 90, 0)), game("Undo", [0], ("Z", 90, CTRL)),
                        game("Redo", [0], ("Z", 90, CTRL | SHIFT)), mod("Ours", ("Z", 90, 0))],
            "live": "0000"})
        self.assertEqual(states(snapshot, "Z", 0),
                         {"Plain": LIVE, "Undo": OTHER, "Redo": OTHER, "Ours": LIVE})
        self.assertEqual(states(snapshot, "Z", CTRL),
                         {"Plain": COVERED, "Undo": LIVE, "Redo": OTHER, "Ours": THROUGH})
        self.assertEqual(states(snapshot, "Z", ALT),
                         {"Plain": THROUGH, "Undo": OTHER, "Redo": OTHER, "Ours": THROUGH})

    def test_the_first_component_keeps_the_key(self):
        snapshot = keys.Snapshot({
            "actions": [game("Below", [1], ("E", 69, 0)), game("Above", [0], ("E", 69, 0))],
            "live": "00"})
        self.assertEqual(states(snapshot, "E", 0), {"Below": COVERED, "Above": LIVE})
        # One that's off keeps nothing.
        snapshot = keys.Snapshot({
            "actions": [game("Below", [1], ("E", 69, 0)), game("Above", [0], ("E", 69, 0))],
            "live": "01"})
        self.assertEqual(states(snapshot, "E", 0), {"Below": LIVE, "Above": OFF})

    def test_a_modifier_key_is_not_held_with_itself(self):
        snapshot = keys.Snapshot({"actions": [mod("Slow", ("LeftControl", 162, 0))], "live": "0"})
        self.assertEqual(states(snapshot, "LeftControl", CTRL), {"Slow": LIVE})
        self.assertEqual(states(snapshot, "LeftControl", CTRL | ALT), {"Slow": THROUGH})

    def test_an_empty_answer_is_no_keys(self):
        self.assertEqual(keys.Snapshot({}).bindings, [])

    def test_reserved(self):
        self.assertIn("closes", keys.reserved(0x73, ALT))
        self.assertEqual(keys.reserved(0x73, 0), "")

    def test_no_keys_drawn_over_each_other(self):
        tiles = [(x, y, width) for x, y, width, _ in keys.keyboard()]
        tiles += [(x, y, width) for x, y, width, _, _ in keys.MOUSE]
        for index, (x, y, width) in enumerate(tiles):
            self.assertLessEqual(x + width, keys.WIDTH)
            for other_x, other_y, other_width in tiles[index + 1:]:
                self.assertFalse(y == other_y and x < other_x + other_width and other_x < x + width,
                                 ((x, y), (other_x, other_y)))


if __name__ == "__main__":
    unittest.main()
