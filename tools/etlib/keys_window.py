"""`et.py keys`: a window over the game drawing the keyboard, with what each key does right now.

The mod tells it through shared memory this makes (`features/live_keys.rs`). It never takes the
keyboard from the game: keys held for the game stay held while it's clicked.
"""

from __future__ import annotations

import ctypes
import json
import mmap
import random
import struct
import time
import tkinter as tk
from ctypes import wintypes
from pathlib import Path
from tkinter import font as tkfont

from . import keys
from .keys import ALT, COVERED, CTRL, ELSEWHERE, LIVE, OFF, OTHER, SHIFT, THROUGH

# The shared memory, as in `features/live_keys.rs`.
NAME, SIZE = "EditorTweaksKeys", 1 << 19
MARK, MARK_AT, ALIVE_AT, SEQUENCE_AT, LENGTH_AT, JSON_AT = 0x4B455902, 0, 4, 8, 12, 16
# Without news for this long (seconds), the game is gone or busy.
STALE = 1.5
POLL_MS = 50

BACKGROUND, FREE, FREE_EDGE, LEGEND = "#15171b", "#23272e", "#353b45", "#a9b2c0"
TEXT, DIM = "#f2f4f8", "#7d8695"
# By who does it: firing exactly, firing though modifier keys are held, and not now.
GAME = {LIVE: "#2c6be0", THROUGH: "#22406f", OFF: "#4a6ea8"}
MOD = {LIVE: "#d67a1f", THROUGH: "#6c4420", OFF: "#a8713a"}
RESERVED = "#7a3b86"
STATES = {
    LIVE: "does something now", THROUGH: "also fires with these modifiers held",
    COVERED: "another binding takes this press", OFF: "nothing right now",
    ELSEWHERE: "not used here",
}

user32 = ctypes.WinDLL("user32")
user32.MapVirtualKeyExW.argtypes = [wintypes.UINT, wintypes.UINT, ctypes.c_void_p]
user32.GetKeyboardLayout.restype = ctypes.c_void_p
user32.GetKeyboardLayout.argtypes = [wintypes.DWORD]
user32.GetWindowLongPtrW.restype = ctypes.c_ssize_t
user32.GetWindowLongPtrW.argtypes = [wintypes.HWND, ctypes.c_int]
user32.SetWindowLongPtrW.restype = ctypes.c_ssize_t
user32.SetWindowLongPtrW.argtypes = [wintypes.HWND, ctypes.c_int, ctypes.c_ssize_t]
user32.GetAsyncKeyState.restype = ctypes.c_short


class Link:
    """The shared memory, and the last thing the mod told."""

    def __init__(self, saved: Path | None):
        self.memory = mmap.mmap(-1, SIZE, tagname=NAME)
        self.alive = random.getrandbits(32)
        self.sequence = self.number(SEQUENCE_AT)
        self.heard = 0.0
        self.text = b""
        self.snapshot = keys.Snapshot({})
        self.saved, self.saved_at, self.from_file = saved, 0.0, None
        if saved and saved.exists():
            try:
                self.snapshot = keys.Snapshot(json.loads(saved.read_text(encoding="utf-8")))
                self.from_file = saved.stat().st_mtime
            except (ValueError, KeyError, TypeError):
                pass  # An older version's: the game tells again.
        struct.pack_into("<I", self.memory, MARK_AT, MARK)

    def number(self, at: int) -> int:
        return struct.unpack_from("<I", self.memory, at)[0]

    def is_live(self) -> bool:
        return time.monotonic() - self.heard < STALE

    def poll(self) -> bool:
        """Whether there's something new."""
        self.alive = (self.alive + 1) & 0xFFFFFFFF
        struct.pack_into("<I", self.memory, ALIVE_AT, self.alive)
        before = self.number(SEQUENCE_AT)
        if before == self.sequence or before & 1:
            return False
        text = bytes(self.memory[JSON_AT:JSON_AT + min(self.number(LENGTH_AT), SIZE - JSON_AT)])
        if self.number(SEQUENCE_AT) != before:
            return False  # Written meanwhile: next time.
        self.sequence = before
        self.heard = time.monotonic()
        if text == self.text:
            return False
        try:
            data = json.loads(text or b"{}")
        except ValueError:
            return False
        self.text = text
        if data.get("actions"):
            self.snapshot, self.from_file = keys.Snapshot(data), None
            if self.saved and self.heard - self.saved_at > 10:
                self.saved_at = self.heard
                self.saved.parent.mkdir(parents=True, exist_ok=True)
                self.saved.write_bytes(text)
        return True


class Window:
    def __init__(self, link: Link):
        self.link = link
        self.root = root = tk.Tk()
        root.title("Keys: Brick Rigs and Editor tweaks")
        root.configure(bg=BACKGROUND)
        root.attributes("-topmost", True)
        width = min(1240, root.winfo_screenwidth() - 80)
        root.geometry(f"{width}x{int(width * 0.385)}+40+40")
        root.minsize(760, 300)
        self.canvas = tk.Canvas(root, bg=BACKGROUND, highlightthickness=0)
        self.canvas.pack(fill="both", expand=True)
        self.locked = 0
        self.elsewhere = False
        self.hovered: str | None = None
        self.drawn: object = None
        # What's under the mouse: (x0, y0, x1, y1, what).
        self.spots: list[tuple[float, float, float, float, str]] = []
        self.tiles: dict[str, tuple[str, list[keys.Binding], int]] = {}
        self.canvas.bind("<Motion>", lambda event: self.hover(self.at(event)))
        self.canvas.bind("<Leave>", lambda _: self.hover(None))
        self.canvas.bind("<Button-1>", self.click)
        self.canvas.bind("<Configure>", lambda _: self.draw())
        root.update_idletasks()
        self.keep_focus_in_game()
        self.poll()

    def keep_focus_in_game(self) -> None:
        extended_style, no_activate, on_taskbar = -20, 0x08000000, 0x00040000
        window = int(self.root.wm_frame(), 16)
        style = user32.GetWindowLongPtrW(window, extended_style)
        user32.SetWindowLongPtrW(window, extended_style, style | no_activate | on_taskbar)

    def poll(self) -> None:
        self.link.poll()
        self.draw()
        self.root.after(POLL_MS, self.poll)

    def held(self) -> int:
        down = self.locked
        for key, bit in ((0x10, SHIFT), (0x11, CTRL), (0x12, ALT)):
            if user32.GetAsyncKeyState(key) < 0:
                down |= bit
        return down

    def at(self, event) -> str | None:
        for x0, y0, x1, y1, what in self.spots:
            if x0 <= event.x < x1 and y0 <= event.y < y1:
                return what
        return None

    def hover(self, what: str | None) -> None:
        self.hovered = what
        self.draw()

    def click(self, event) -> None:
        what = self.at(event) or ""
        if what == "elsewhere":
            self.elsewhere = not self.elsewhere
        elif what.startswith("lock"):
            self.locked ^= int(what[4:])
        elif what in self.tiles:
            own = {0x10: SHIFT, 0xA0: SHIFT, 0xA1: SHIFT, 0xA2: CTRL, 0xA3: CTRL, 0xA4: ALT, 0xA5: ALT}
            self.locked ^= own.get(self.tiles[what][2], 0)
        self.draw()

    # Drawing: everything again whenever something changed.

    def draw(self) -> None:
        size = (self.canvas.winfo_width(), self.canvas.winfo_height())
        held = self.held()
        now = (size, held, self.locked, self.elsewhere, self.hovered, self.link.is_live(),
               self.link.text, self.link.from_file)
        if now == self.drawn or size[0] < 50:
            return
        self.drawn = now
        self.canvas.delete("all")
        self.spots, self.tiles = [], {}
        margin = 10
        self.unit = min((size[0] - 2 * margin) / keys.WIDTH, (size[1] - 46) / (keys.HEIGHT + 3.1))
        self.small = tkfont.Font(family="Segoe UI", size=-max(9, int(self.unit * 0.235)))
        self.normal = tkfont.Font(family="Segoe UI", size=-max(11, int(self.unit * 0.29)))
        self.bold = tkfont.Font(family="Segoe UI Semibold", size=-max(11, int(self.unit * 0.28)))
        self.bar(margin, size[0] - margin, held)
        top = 40
        for x, y, width, what in keys.keyboard():
            key, legend = what if isinstance(what, tuple) else self.typed(what)
            # Two keys can be the same one (Enter): told apart by where they are.
            self.tile(f"{key}@{x},{y}", margin + x * self.unit, top + y * self.unit, width, legend,
                      self.link.snapshot.by_vk.get(key, []) if key else [], key, held)
        for x, y, width, names, legend in keys.MOUSE:
            bindings = [b for name in names for b in self.link.snapshot.by_name.get(name, [])]
            self.tile(legend, margin + x * self.unit, top + y * self.unit, width, legend, bindings, 0, held)
        self.details(margin, top + keys.HEIGHT * self.unit + 8, size[0] - margin, size[1] - 6, held)

    def typed(self, scan_code: int) -> tuple[int, str]:
        """The virtual key at a scan code in the game's keyboard layout, and what's on it."""
        layout = self.link.snapshot.layout or user32.GetKeyboardLayout(0)
        key = user32.MapVirtualKeyExW(scan_code, 3, layout)
        # The high bit marks a dead key (an accent waiting for its letter).
        letter = chr(user32.MapVirtualKeyExW(key, 2, layout) & 0xFFFF).strip("\0").upper()
        if 0x30 <= key <= 0x39 and letter != chr(key):
            letter = f"{letter}  {chr(key)}"
        return key, letter

    def bar(self, left: float, right: float, held: int) -> None:
        x, y0, y1 = left, 8, 32
        for bit, name in ((CTRL, "Ctrl"), (SHIFT, "Shift"), (ALT, "Alt")):
            on, locked = held & bit, self.locked & bit
            width = self.normal.measure(name) + 34
            self.canvas.create_rectangle(x, y0, x + width, y1, fill="#e8ebf0" if on else FREE,
                                         outline="#ffffff" if locked else FREE_EDGE, width=2 if locked else 1)
            self.canvas.create_text(x + width / 2, (y0 + y1) / 2, text=name, font=self.bold,
                                    fill=BACKGROUND if on else LEGEND)
            self.spots.append((x, y0, x + width, y1, f"lock{bit}"))
            x += width + 6
        x += 10
        text = "Show keys used elsewhere"
        width = self.normal.measure(text) + 30
        self.canvas.create_rectangle(x, y0 + 5, x + 14, y1 - 5, outline=LEGEND,
                                     fill=LEGEND if self.elsewhere else BACKGROUND)
        self.canvas.create_text(x + 22, (y0 + y1) / 2, text=text, font=self.normal, fill=LEGEND, anchor="w")
        self.spots.append((x, y0, x + width, y1, "elsewhere"))
        x += width + 16

        if self.link.is_live() and self.link.snapshot.bindings:
            color, text = "#4fc36a", self.link.snapshot.where
        elif self.link.from_file:
            when = time.strftime("%d %b %H:%M", time.localtime(self.link.from_file))
            color, text = "#e0b341", f"Game not found: as it last was ({when})"
        elif self.link.snapshot.bindings:
            color, text = "#e0b341", "The game stopped answering: as it last was"
        else:
            color, text = "#e05252", "Waiting for the game"
        text = self.fit(text, self.normal, right - x - 20)
        start = right - self.normal.measure(text)
        self.canvas.create_oval(start - 16, 15, start - 6, 25, fill=color, outline="")
        self.canvas.create_text(start, (y0 + y1) / 2, text=text, font=self.normal, fill=TEXT, anchor="w")

    def tile(self, what: str, x: float, y: float, width: float, legend: str,
             bindings: list[keys.Binding], key: int, held: int) -> None:
        self.tiles[what] = (legend, bindings, key)
        gap = 1.5
        x0, y0, x1, y1 = x + gap, y + gap, x + width * self.unit - gap, y + self.unit - gap
        self.spots.append((x0, y0, x1, y1, what))
        does = keys.on_key(bindings, held, self.link.snapshot.combos)
        firing = [(state, b) for state, b in does if state in (LIVE, THROUGH)]
        idle = [b for state, b in does if state == OFF]
        away = [b for state, b in does if state == ELSEWHERE and self.elsewhere]
        taken = keys.reserved(key, held)
        canvas = self.canvas
        edge = "#ffffff" if what == self.hovered else FREE_EDGE
        label, color = "", TEXT
        if firing:
            # The game's on the left half and the mod's on the right one, if both do something.
            sides = [side for side in ([i for i in firing if not i[1].mod], [i for i in firing if i[1].mod]) if side]
            step = (x1 - x0) / len(sides)
            for index, side in enumerate(sides):
                state, binding = side[0]
                canvas.create_rectangle(x0 + index * step, y0, x0 + (index + 1) * step, y1, width=0,
                                        fill=(MOD if binding.mod else GAME)[state])
            canvas.create_rectangle(x0, y0, x1, y1, outline=edge)
            label = firing[0][1].title()
        elif taken:
            canvas.create_rectangle(x0, y0, x1, y1, fill=RESERVED, outline=edge)
            label = taken.split(": ", 1)[1]
        else:
            if idle and what != self.hovered:
                edge = (MOD if idle[0].mod else GAME)[OFF]
            canvas.create_rectangle(x0, y0, x1, y1, fill=FREE, outline=edge, dash=(3, 2) if idle else ())
            if idle or away:
                label, color = (idle or away)[0].title(), LEGEND if idle else DIM
        canvas.create_text(x0 + 4, y0 + 2, text=self.fit(legend, self.bold, x1 - x0 - 6), font=self.bold,
                           fill=TEXT if firing or taken else LEGEND, anchor="nw")
        count = len({b.action for _, b in firing})
        room = x0 + 6 + self.bold.measure(legend)
        if count > 1:
            canvas.create_text(x1 - 4, y0 + 2, text=f"\N{MULTIPLICATION SIGN}{count}", font=self.small,
                               fill=TEXT, anchor="ne")
            self.combos(does, x1 - 10 - self.small.measure("\N{MULTIPLICATION SIGN}2"), y0 + 2, room, TEXT)
        else:
            self.combos(does, x1 - 4, y0 + 2, room, TEXT if firing else "")
        line = self.small.metrics("linespace")
        for index, part in enumerate(self.wrap(label, x1 - x0 - 6, 2)):
            canvas.create_text(x0 + 4, y1 - 2 - 2 * line + index * line, text=part, font=self.small,
                               fill=color, anchor="nw")

    def combos(self, does: list[tuple[str, keys.Binding]], x: float, y: float, left: float,
               color: str) -> None:
        """Which other modifier keys give this key something to do: C, S, A, CS... (in `color`, else
        whose it is), as many as fit between `left` and `x`."""
        seen = {}
        for state, binding in does:
            if state == OTHER:
                letters = "".join(name[0] for bit, name in keys.MODIFIERS if binding.needs & bit)
                seen.setdefault(letters, MOD if binding.mod else GAME)
        for letters, colors in sorted(seen.items(), key=lambda item: (len(item[0]), item[0])):
            if x - self.small.measure(letters) < left:
                break
            self.canvas.create_text(x, y, text=letters, font=self.small,
                                    fill=color or colors[OFF], anchor="ne")
            x -= self.small.measure(letters) + 4

    def details(self, left: float, top: float, right: float, bottom: float, held: int) -> None:
        canvas, line = self.canvas, self.normal.metrics("linespace") + 1
        tile = self.tiles.get(self.hovered or "")
        if tile is None:
            x = left
            for color, dash, text in (
                (GAME[LIVE], False, "The game's"), (MOD[LIVE], False, "Editor tweaks'"),
                (GAME[THROUGH], False, "Not bound to this combo, but fires too"), (GAME[OFF], True, "Used, but not right now"),
                (RESERVED, False, "Windows'"), (FREE, False, "Free"),
            ):
                canvas.create_rectangle(x, top + 5, x + 18, top + 19, dash=(3, 2) if dash else (),
                                        fill=FREE if dash else color, outline=color if dash else FREE_EDGE)
                canvas.create_text(x + 24, top + 12, text=text, font=self.normal, fill=LEGEND, anchor="w")
                x += 24 + self.normal.measure(text) + 22
            canvas.create_text(
                left, top + 30, anchor="nw", font=self.normal, fill=DIM, width=right - left,
                text="Hold Ctrl, Shift or Alt, or click them here to keep them on. Small letters in a key's "
                     "corner: what else to hold with it for something (C, S, A). Point at a key for all it does.")
            return
        legend, bindings, key = tile
        does = [(state, b) for state, b in keys.on_key(bindings, held, self.link.snapshot.combos)]
        title = keys.modifier_text(held) + legend
        taken = keys.reserved(key, held)
        canvas.create_text(left, top, text=title, font=self.bold, fill=TEXT, anchor="nw")
        note = taken or ("" if any(s in (LIVE, THROUGH) for s, _ in does) else
                         "Nothing right now" if any(s == OFF for s, _ in does) else
                         "Free here" if does else "Free")
        canvas.create_text(left + self.bold.measure(title) + 14, top, text=note, font=self.normal,
                           fill=LEGEND, anchor="nw")
        rows = max(1, int((bottom - top - line - 4) // line))
        columns = min(3, -(-len(does) // rows)) or 1
        width = (right - left) / columns
        for index, (state, binding) in enumerate(does[:rows * columns]):
            x = left + (index // rows) * width
            y = top + line + 4 + (index % rows) * line
            colors = MOD if binding.mod else GAME
            fires = state in (LIVE, THROUGH)
            canvas.create_rectangle(x, y + 4, x + 9, y + line - 5, outline=colors[OFF],
                                    fill=colors[state] if fires else BACKGROUND)
            told = STATES.get(state) or ("free to fire then" if binding.state == LIVE else STATES[OFF])
            if state == OTHER:
                told = "does something then" if binding.state == LIVE else "nothing right now"
            if binding.when and binding.state != LIVE:
                told = f"only {binding.when}"
            combo = keys.modifier_text(binding.needs) + legend if binding.needs else ""
            text = f"{combo + ': ' if combo else ''}{binding.title()}  \N{MIDDLE DOT}  {binding.category}" \
                   f"  \N{MIDDLE DOT}  {told}"
            canvas.create_text(x + 16, y, text=self.fit(text, self.normal, width - 26), font=self.normal,
                               fill=TEXT if fires else LEGEND if state != ELSEWHERE else DIM, anchor="nw")

    def fit(self, text: str, font: tkfont.Font, width: float) -> str:
        if font.measure(text) <= width:
            return text
        while text and font.measure(text + "\N{HORIZONTAL ELLIPSIS}") > width:
            text = text[:-1]
        return text.rstrip() + "\N{HORIZONTAL ELLIPSIS}" if text else ""

    def wrap(self, text: str, width: float, lines: int) -> list[str]:
        """`text` on up to `lines` lines, aligned to the last of them."""
        words, parts = text.split(), [""]
        for word in words:
            longer = f"{parts[-1]} {word}".strip()
            if not parts[-1] or self.small.measure(longer) <= width:
                parts[-1] = longer
            elif len(parts) < lines:
                parts.append(word)
            else:
                parts[-1] = longer
        fitted = [self.fit(part, self.small, width) for part in parts]
        return [""] * (lines - len(fitted)) + fitted


def run(saved: Path | None) -> None:
    ctypes.WinDLL("shcore").SetProcessDpiAwareness(2)
    Window(Link(saved)).root.mainloop()
