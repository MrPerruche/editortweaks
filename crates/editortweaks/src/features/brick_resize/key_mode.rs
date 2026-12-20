//! Whether fast editing is on: while the fast editing key ([`keybinds::RESIZE_BRICKS`]) is held,
//! or, as the "Fast editing key" setting ([`KEY_MODE`]) can have it, also while a tap of the key
//! has toggled it on; and always in the editor mode for it (`editor_modes`), where the key does
//! nothing.
//!
//! A tap: the key goes down and up again within [`TAP_MS`], with no mouse button pressed meanwhile
//! and the game focused when it comes up. So Alt + Tab (which takes the focus away) and Alt + a
//! click or a drag (Alt is the key by default) don't toggle. Holding the key longer still fast
//! edits while it's held, without changing the toggle.
//!
//! While fast editing is on, the middle button's camera pivot stays taken, as while the key is held
//! (see [`super::State::pivot_click`]): with the toggle on, the middle button (the model key and the
//! copy keys by default) doesn't pivot the camera until it's toggled off.
//!
//! [`update`] follows the key once per editor frame; [`is_on`] tells the result to everything that
//! used to ask whether the key was held.

use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::features::editor_modes::{self, Mode};
use crate::features::keybinds;
use crate::framework::settings::{Alternative, Choice};
use crate::platform::keyboard;

/// How long the key may be held for it to be a tap (milliseconds).
const TAP_MS: u64 = 300;

/// The index of the toggle option in [`KEY_MODE`].
const TOGGLE: u8 = 1;

/// How the fast editing key works, a setting (see `super::SETTINGS`): the options of [`is_on`], in
/// order.
///
/// With "Tap to toggle", the middle button's camera pivot stays taken for as long as fast editing is
/// on (see the module's doc).
pub(super) static KEY_MODE: Choice = Choice::new(
    "FastEditingKey",
    "Fast editing key",
    "Whether you must hold the key to fast edit, or tap to toggle fast editing.",
    &[
        Alternative {
            key: "Hold",
            name: "Hold",
        },
        Alternative {
            key: "Toggle",
            name: "Tap to toggle",
        },
    ],
    0,
);

static TAP: Mutex<Tap> = Mutex::new(Tap::new());

/// Whether fast editing is on now: the editor is in the mode for it, or in another one about bricks
/// (`editor_modes`) with the key held, or (with the key a toggle) tapped on.
/// Game thread only, like [`keybinds::Keybind::is_held`].
pub fn is_on() -> bool {
    if !editor_modes::is_about_bricks() {
        return false;
    }
    if in_its_mode() || keybinds::RESIZE_BRICKS.is_held() {
        return true;
    }
    KEY_MODE.get() == TOGGLE && TAP.lock().unwrap_or_else(PoisonError::into_inner).toggled
}

/// Whether the editor is in the mode for fast editing.
fn in_its_mode() -> bool {
    editor_modes::current() == Mode::FastEditing
}

/// Whether the key was held at the last [`update`], and whether the editor was in the mode.
static WAS_HELD: AtomicBool = AtomicBool::new(false);
static WAS_IN_ITS_MODE: AtomicBool = AtomicBool::new(false);

/// Follows the key for one editor frame: flips the toggle on a tap, and clears it while the key is
/// a hold or the editor in the mode for fast editing (leaving the mode then turns it off). Called
/// once per frame, before anything asks [`is_on`]. Whether the key went down (held or tapped) or
/// the mode was entered since the last frame.
pub(super) fn update() -> bool {
    let held = keybinds::RESIZE_BRICKS.is_held();
    let was_held = WAS_HELD.swap(held, Ordering::Relaxed);
    let in_mode = in_its_mode();
    let was_in_mode = WAS_IN_ITS_MODE.swap(in_mode, Ordering::Relaxed);
    let started = (held && !was_held) || (in_mode && !was_in_mode);
    let mut tap = TAP.lock().unwrap_or_else(PoisonError::into_inner);
    if KEY_MODE.get() != TOGGLE || in_mode {
        *tap = Tap::new();
        return started;
    }
    let interrupted = keyboard::is_mouse_button_down()
        || keyboard::is_middle_button_down()
        || !keyboard::is_game_focused();
    tap.step(Instant::now(), held, interrupted);
    started
}

/// The key between frames.
struct Tap {
    /// Whether a tap has turned fast editing on.
    toggled: bool,
    /// While the key is held: when it went down, and whether it can still end as a tap.
    down: Option<Down>,
}

struct Down {
    since: Instant,
    tapping: bool,
}

impl Tap {
    const fn new() -> Self {
        Self {
            toggled: false,
            down: None,
        }
    }

    /// One frame: the key is `held` (or not) at `now`, and `interrupted` says a mouse button is down
    /// or the game isn't focused. A key that comes up as a tap flips the toggle.
    fn step(&mut self, now: Instant, held: bool, interrupted: bool) {
        match (&mut self.down, held) {
            (None, true) => {
                self.down = Some(Down {
                    since: now,
                    tapping: !interrupted,
                });
            }
            (Some(down), true) => down.tapping &= !interrupted,
            (Some(down), false) => {
                let quick = now.duration_since(down.since) <= Duration::from_millis(TAP_MS);
                if down.tapping && quick && !interrupted {
                    self.toggled = !self.toggled;
                }
                self.down = None;
            }
            (None, false) => {}
        }
    }
}
