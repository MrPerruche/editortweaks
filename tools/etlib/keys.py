"""What every key does, from what the mod tells (`features/live_keys.rs`): no window, no game, so it
can be tested (`python tools/test_keys.py`). `keys_window.py` draws it."""

from __future__ import annotations

from collections import defaultdict
from dataclasses import dataclass

SHIFT, CTRL, ALT, WIN = 1, 2, 4, 8
MODIFIERS = [(CTRL, "Ctrl"), (SHIFT, "Shift"), (ALT, "Alt"), (WIN, "Win")]

# What a binding does now, best first.
LIVE = "live"  # A press does it, and it needs exactly the modifier keys held.
THROUGH = "through"  # A press does it, though it doesn't ask for the modifier keys held.
COVERED = "covered"  # It would, but another binding of the same key takes the press.
OFF = "off"  # Used where the player is, but does nothing at the moment.
OTHER = "other"  # Needs modifier keys that aren't held.
ELSEWHERE = "elsewhere"  # Not used where the player is (driving, on foot, ...).
ORDER = [LIVE, THROUGH, COVERED, OFF, OTHER, ELSEWHERE]

# The modifier key that a key is itself: held, it doesn't count as held with itself.
OWN_MODIFIER = {
    "LeftShift": SHIFT, "RightShift": SHIFT, "LeftControl": CTRL, "RightControl": CTRL,
    "LeftAlt": ALT, "RightAlt": ALT, "LeftCommand": WIN, "RightCommand": WIN,
}

# Taken by Windows or the engine before any binding: virtual key, modifier keys, what it does.
RESERVED = [
    (0x73, ALT, "Windows: closes the game"),
    (0x09, ALT, "Windows: switches windows"),
    (0x09, ALT | SHIFT, "Windows: switches windows"),
    (0x09, CTRL | ALT, "Windows: switches windows"),
    (0x1B, ALT, "Windows: switches windows"),
    (0x1B, CTRL, "Windows: opens the Start menu"),
    (0x1B, CTRL | SHIFT, "Windows: opens the Task Manager"),
    (0x2E, CTRL | ALT, "Windows: the security screen"),
    (0x20, ALT, "Windows: the window's menu"),
    (0x0D, ALT, "Unreal: full screen"),
    (0xA0, ALT, "Windows: switches keyboard layout, with several installed"),
    (0xA1, ALT, "Windows: switches keyboard layout, with several installed"),
    (0xA4, SHIFT, "Windows: switches keyboard layout, with several installed"),
]


@dataclass(frozen=True)
class Binding:
    """A key bound to an action."""

    action: str
    label: str
    category: str
    mod: bool
    # For the mod's: when it does something, if not always.
    when: str
    key: str
    vk: int
    needs: int
    # What it adds to its axis, if it's one.
    scale: float | None
    # LIVE, OFF or ELSEWHERE: whether its action does something now, whatever is held.
    state: str
    # Which of the game's input components does it: the first gets keys first.
    component: int

    def combo(self) -> str:
        return modifier_text(self.needs) + self.key

    def title(self) -> str:
        sign = "" if self.scale is None else " (+)" if self.scale >= 0 else " (\N{MINUS SIGN})"
        return (self.label or self.action) + sign


def modifier_text(modifiers: int) -> str:
    return "".join(f"{name}+" for bit, name in MODIFIERS if modifiers & bit)


class Snapshot:
    """What was bound at one moment, and what did something."""

    def __init__(self, data: dict):
        self.layout: int = data.get("layout", 0)
        self.stack: list[str] = data.get("stack", [])
        self.where: str = data.get("where", "")
        self.bindings: list[Binding] = []
        answers = iter(data.get("live", ""))
        for action in data.get("actions", []):
            mod = "when" in action
            if mod:
                state = {"0": LIVE, "3": ELSEWHERE}.get(next(answers, "3"), OFF)
                component = -1
            else:
                state, component = game_state([(at, next(answers, "2")) for at in action["asked"]])
            for key, vk, needs, *scale in action["keys"]:
                self.bindings.append(Binding(
                    action["name"], action["label"], action["in"], mod, action.get("when", ""),
                    key, vk, needs, scale[0] if scale else None, state, component))
        self.by_vk: dict[int, list[Binding]] = defaultdict(list)
        self.by_name: dict[str, list[Binding]] = defaultdict(list)
        for binding in self.bindings:
            self.by_name[binding.key].append(binding)
            if binding.vk:
                self.by_vk[binding.vk].append(binding)


def game_state(answers: list[tuple[int, str]]) -> tuple[str, int]:
    """What the game's action does by what each component having it answered (`EBrActionState`:
    0 enabled, 1 disabled, 2 hidden or not bound), and the component that does it."""
    for component, answer in answers:
        if answer == "0":
            return LIVE, component
    return (OFF, answers[0][0]) if answers else (ELSEWHERE, -1)


def on_key(bindings: list[Binding], held: int) -> list[tuple[str, Binding]]:
    """What each of a key's `bindings` does with the modifier keys `held`, best first.

    As Unreal does it: a binding fires if the modifier keys it needs are held, whatever else is,
    unless another one of the same component that fires needs more of them. The first component with
    one that fires keeps the key from the next ones. The mod looks at the keys itself: its bindings
    cover none and aren't covered.
    """
    def reached(binding: Binding) -> bool:
        return binding.needs & ~held_with(binding, held) == 0

    firing = [b for b in bindings if not b.mod and b.state == LIVE and reached(b)]
    first = min((b.component for b in firing), default=-1)
    found = []
    for binding in bindings:
        if binding.state == ELSEWHERE:
            state = ELSEWHERE
        elif not reached(binding):
            state = OTHER
        elif binding.state == OFF:
            state = OFF
        elif not binding.mod and (binding.component != first or any(
                other.needs != binding.needs and other.needs & binding.needs == binding.needs
                and other.component == binding.component for other in firing)):
            state = COVERED
        else:
            state = LIVE if binding.needs == held_with(binding, held) else THROUGH
        found.append((state, binding))
    found.sort(key=lambda item: (ORDER.index(item[0]), item[1].mod, item[1].needs, item[1].title()))
    return found


def held_with(binding: Binding, held: int) -> int:
    """The modifier keys held besides the binding's own key."""
    own = OWN_MODIFIER.get(binding.key, 0)
    return held & ~own


def reserved(vk: int, held: int) -> str:
    """What Windows or the engine does with a key and the modifier keys held, if anything."""
    return next((text for key, needs, text in RESERVED if key == vk and needs == held), "")


# The keys of an ISO keyboard (and the mouse), in units of a key's width: (x, y, width, what), what
# being a scan code for keys that type text (the layout tells which key that is), or a virtual key
# and its name.
def keyboard() -> list[tuple[float, float, float, int | tuple[int, str]]]:
    keys: list[tuple[float, float, float, int | tuple[int, str]]] = []

    def row(x: float, y: float, *items) -> None:
        for item in items:
            if isinstance(item, float):
                x += item
                continue
            what, width = item if isinstance(item, tuple) and isinstance(item[1], float) else (item, 1.0)
            keys.append((x, y, width, what))
            x += width

    row(0, 0, (0x1B, "Esc"), 1.0, *[(0x70 + n, f"F{n + 1}") for n in range(4)], 0.5,
        *[(0x74 + n, f"F{n + 5}") for n in range(4)], 0.5, *[(0x78 + n, f"F{n + 9}") for n in range(4)])
    row(0, 1.25, 0x29, *range(0x02, 0x0E), ((0x08, "Backspace"), 2.0))
    row(0, 2.25, ((0x09, "Tab"), 1.5), *range(0x10, 0x1C), ((0x0D, "Enter"), 1.5))
    row(0, 3.25, ((0x14, "Caps"), 1.75), *range(0x1E, 0x29), 0x2B, ((0x0D, "Enter"), 1.25))
    row(0, 4.25, ((0xA0, "Shift"), 1.25), 0x56, *range(0x2C, 0x36), ((0xA1, "Shift"), 2.75))
    row(0, 5.25, ((0xA2, "Ctrl"), 1.25), ((0x5B, "Win"), 1.25), ((0xA4, "Alt"), 1.25),
        ((0x20, "Space"), 6.25), ((0xA5, "AltGr"), 1.25), ((0x5C, "Win"), 1.25),
        ((0x5D, "Menu"), 1.25), ((0xA3, "Ctrl"), 1.25))
    row(15.25, 0, (0x2C, "PrtSc"), (0x91, "ScrLk"), (0x13, "Pause"))
    row(15.25, 1.25, (0x2D, "Ins"), (0x24, "Home"), (0x21, "PgUp"))
    row(15.25, 2.25, (0x2E, "Del"), (0x23, "End"), (0x22, "PgDn"))
    row(16.25, 4.25, (0x26, "\N{UPWARDS ARROW}"))
    row(15.25, 5.25, (0x25, "\N{LEFTWARDS ARROW}"), (0x28, "\N{DOWNWARDS ARROW}"),
        (0x27, "\N{RIGHTWARDS ARROW}"))
    row(18.5, 1.25, (0x90, "Num"), (0x6F, "/"), (0x6A, "*"), (0x6D, "\N{MINUS SIGN}"))
    for y, first in ((2.25, 7), (3.25, 4), (4.25, 1)):
        row(18.5, y, *[(0x60 + first + n, str(first + n)) for n in range(3)])
    row(21.5, 2.25, (0x6B, "+"))
    row(21.5, 4.25, (0x0D, "Enter"))
    row(18.5, 5.25, ((0x60, "0"), 2.0), (0x6E, "."))
    return keys


# The mouse: the same, but by Unreal's names of its keys.
MOUSE = [
    (23.0, 1.25, 1.5, ("LeftMouseButton",), "Left"),
    (24.5, 1.25, 1.5, ("MiddleMouseButton",), "Middle"),
    (26.0, 1.25, 1.5, ("RightMouseButton",), "Right"),
    (23.0, 2.25, 2.25, ("MouseScrollUp", "MouseWheelAxis", "MouseWheelSpin"), "Wheel \N{UPWARDS ARROW}"),
    (25.25, 2.25, 2.25, ("MouseScrollDown", "MouseWheelAxis", "MouseWheelSpin"), "Wheel \N{DOWNWARDS ARROW}"),
    (23.0, 3.25, 2.25, ("ThumbMouseButton",), "Thumb 1"),
    (25.25, 3.25, 2.25, ("ThumbMouseButton2",), "Thumb 2"),
    (23.0, 4.25, 4.5, ("MouseX", "MouseY", "Mouse2D"), "Moving it"),
]
WIDTH, HEIGHT = 27.5, 6.25
