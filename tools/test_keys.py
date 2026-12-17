"""Tests of `etlib/keys.py`: `python tools/test_keys.py`."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from etlib import keys  # noqa: E402
from etlib.keys import ALT, COVERED, CTRL, ELSEWHERE, LIVE, OFF, OTHER, SHIFT, THROUGH  # noqa: E402


def game(name, asked, *bound, takes=1):
    return {"name": name, "label": name, "in": "Editor", "hidden": False,
            "asked": [[component, takes] for component in asked],
            "keys": [list(key) for key in bound]}


def mod(name, *bound, when=""):
    return {"name": name, "label": name, "in": "Mod", "hidden": False, "when": when,
            "keys": [list(key) for key in bound]}


def states(snapshot, key, held):
    return {binding.action: state for state, binding in
            keys.on_key(snapshot.by_name[key], held, snapshot.combos)}


class Keys(unittest.TestCase):
    def test_answers_go_to_their_actions(self):
        snapshot = keys.Snapshot({
            "actions": [game("A", [0, 1], ("G", 71, 0)), mod("B", ("G", 71, 0)), game("C", [], ("G", 71, 0)),
                        game("D", [1], ("G", 71, 0)), mod("E", ("G", 71, 0))],
            # A: hidden in the first component, enabled in the second. B: not now. D: disabled.
            "live": "20213"})
        self.assertEqual([b.state for b in snapshot.bindings], [LIVE, OFF, ELSEWHERE, OFF, ELSEWHERE])
        self.assertEqual(snapshot.bindings[0].handlers, ((0, False, True), (1, True, True)))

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

    def test_one_that_does_nothing_covers_too(self):
        snapshot = keys.Snapshot({
            "actions": [game("Plain", [0], ("Z", 90, 0)), game("Undo", [0], ("Z", 90, CTRL))], "live": "01"})
        self.assertEqual(states(snapshot, "Z", CTRL), {"Plain": COVERED, "Undo": OFF})
        self.assertEqual(states(snapshot, "Z", SHIFT), {"Plain": THROUGH, "Undo": OTHER})

    def test_only_within_a_component(self):
        # The first component has the plain key, and takes it from the one with the combination.
        actions = [game("Plain", [0], ("Z", 90, 0)), game("Undo", [1], ("Z", 90, CTRL))]
        snapshot = keys.Snapshot({"actions": actions, "live": "00"})
        self.assertEqual(states(snapshot, "Z", CTRL), {"Plain": THROUGH, "Undo": COVERED})
        # The other way around, the combination only takes it while it's held.
        actions = [game("Plain", [1], ("Z", 90, 0)), game("Undo", [0], ("Z", 90, CTRL))]
        snapshot = keys.Snapshot({"actions": actions, "live": "00"})
        self.assertEqual(states(snapshot, "Z", CTRL), {"Plain": COVERED, "Undo": LIVE})
        self.assertEqual(states(snapshot, "Z", 0), {"Plain": LIVE, "Undo": OTHER})

    def test_axes_fire_besides_combinations(self):
        snapshot = keys.Snapshot({
            "actions": [game("Forward", [0], ("Z", 90, 0, 1.0)), game("Undo", [0], ("Z", 90, CTRL)),
                        game("Below", [1], ("Z", 90, 0, 1.0))], "live": "000"})
        self.assertEqual(states(snapshot, "Z", CTRL), {"Forward": THROUGH, "Undo": LIVE, "Below": COVERED})

    def test_ours_never_cover(self):
        snapshot = keys.Snapshot({
            "actions": [mod("Plain", ("X", 88, 0)), mod("Combo", ("X", 88, CTRL)), game("Game", [0], ("X", 88, 0))],
            "live": "000"})
        self.assertEqual(states(snapshot, "X", CTRL), {"Plain": THROUGH, "Combo": LIVE, "Game": THROUGH})

    def test_the_first_component_keeps_the_key(self):
        snapshot = keys.Snapshot({
            "actions": [game("Below", [1], ("E", 69, 0)), game("Above", [0], ("E", 69, 0))],
            "live": "00"})
        self.assertEqual(states(snapshot, "E", 0), {"Below": COVERED, "Above": LIVE})
        # One that does nothing at the moment keeps it too, unless it lets keys through.
        for takes, below in ((1, COVERED), (0, LIVE)):
            snapshot = keys.Snapshot({
                "actions": [game("Below", [1], ("E", 69, 0)), game("Above", [0], ("E", 69, 0), takes=takes)],
                "live": "01"})
            self.assertEqual(states(snapshot, "E", 0), {"Below": below, "Above": OFF})

    def test_combinations_first(self):
        # Ours on Ctrl+X, over the game's (and ours) on X.
        actions = [mod("Plain", ("X", 88, 0)), mod("Combo", ("X", 88, CTRL)), game("Game", [0], ("X", 88, 0))]
        snapshot = keys.Snapshot({"combos": True, "actions": actions, "live": "000"})
        self.assertEqual(states(snapshot, "X", CTRL), {"Plain": COVERED, "Combo": LIVE, "Game": COVERED})
        self.assertEqual(states(snapshot, "X", 0), {"Plain": LIVE, "Combo": OTHER, "Game": LIVE})
        # Not while ours does nothing.
        snapshot = keys.Snapshot({"combos": True, "actions": actions, "live": "020"})
        self.assertEqual(states(snapshot, "X", CTRL), {"Plain": THROUGH, "Combo": OFF, "Game": THROUGH})
        # The game's on Ctrl+X, over ours on X, while it does something.
        actions = [mod("Ours", ("X", 88, 0)), game("Game", [0], ("X", 88, CTRL))]
        snapshot = keys.Snapshot({"combos": True, "actions": actions, "live": "00"})
        self.assertEqual(states(snapshot, "X", CTRL), {"Ours": COVERED, "Game": LIVE})
        snapshot = keys.Snapshot({"combos": True, "actions": actions, "live": "01"})
        self.assertEqual(states(snapshot, "X", CTRL), {"Ours": THROUGH, "Game": OFF})

    def test_the_same_combination_stays_the_games(self):
        snapshot = keys.Snapshot({
            "combos": True, "live": "000",
            "actions": [mod("Ours", ("X", 88, CTRL)), game("Game", [0], ("X", 88, CTRL)),
                        game("Axis", [0], ("X", 88, 0, 1.0))]})
        self.assertEqual(states(snapshot, "X", CTRL), {"Ours": LIVE, "Game": LIVE, "Axis": THROUGH})

    def test_combinations_leave_mouse_buttons(self):
        snapshot = keys.Snapshot({
            "combos": True, "live": "00",
            "actions": [mod("Box", ("RightMouseButton", 2, CTRL)), game("Camera", [0], ("RightMouseButton", 2, 0))]})
        self.assertEqual(states(snapshot, "RightMouseButton", CTRL), {"Box": LIVE, "Camera": THROUGH})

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
