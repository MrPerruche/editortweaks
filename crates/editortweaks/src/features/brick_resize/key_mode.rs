//! Whether fast editing is on, and its switches on keys (`docs/fast-edit-mode.md`):
//!
//! - fast editing is on in its editor mode (`editor_modes`), only there: until 1.0 a key held (Alt)
//!   or tapped turned it on in the other modes;
//! - snapping ([`keybinds::SNAP`], Space), models ([`keybinds::USE_MODELS`], Tab) and whether
//!   constraints count ([`keybinds::USE_CONSTRAINTS`], Ctrl + Tab) are [`Latch`]es: a tap toggles
//!   them, holding the key flips them while held. A mouse button pressed while the key is down makes
//!   it a hold;
//! - in the mode, the game doesn't get the keys fast editing takes from it ([`keeps_from_game`]):
//!   the snap key (Space is the game's snapping and camera pivot), and the ways' keys on the mouse
//!   wheel (zoom), which only this sees turning ([`take_way_steps`]).
//!
//! [`update`] follows the keys once per editor frame; [`is_on`] tells whether fast editing is on to
//! everything that used to ask whether its key was held.

use core::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use ::editor_modes::tap::Latch;

use crate::features::editor_modes::{self, Mode};
use crate::features::keybinds::{self, Keybind};
use crate::game::player_input;
use crate::platform::keyboard;

static SNAPPING: Mutex<Latch> = Mutex::new(Latch::new(false));
static MODELS: Mutex<Latch> = Mutex::new(Latch::new(false));
static CONSTRAINTS: Mutex<Latch> = Mutex::new(Latch::new(true));

/// Whether fast editing is on now: the editor is in its mode. Game thread only.
pub fn is_on() -> bool {
    editor_modes::is_about_bricks() && editor_modes::current() == Mode::FastEditing
}

/// Whether the editor was in the mode at the last [`update`].
static WAS_ON: AtomicBool = AtomicBool::new(false);

/// Follows the keys for one editor frame. Called once per frame, before anything asks [`is_on`],
/// [`snapping`] or [`models`]. Whether the mode was entered since the last frame.
pub(super) fn update() -> bool {
    let on = is_on();
    let was_on = WAS_ON.swap(on, Ordering::Relaxed);
    let now = Instant::now();
    let interrupted = keyboard::is_mouse_button_down()
        || keyboard::is_middle_button_down()
        || !keyboard::is_game_focused();
    for (latch, key) in [
        (&SNAPPING, &keybinds::SNAP),
        (&MODELS, &keybinds::USE_MODELS),
        (&CONSTRAINTS, &keybinds::USE_CONSTRAINTS),
    ] {
        let mut latch = latch.lock().unwrap_or_else(PoisonError::into_inner);
        latch.step(now, on && key.is_held(), interrupted);
    }
    if !on {
        WAY_STEPS.store(0, Ordering::Relaxed);
    }
    on && !was_on
}

/// Whether drags snap to other bricks now (as of the last [`update`]).
pub fn snapping() -> bool {
    SNAPPING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_on()
}

/// Whether bricks' models replace their boxes now (as of the last [`update`]).
pub fn models() -> bool {
    MODELS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_on()
}

/// Whether the constraints switched on count now (as of the last [`update`]).
pub fn constraints() -> bool {
    CONSTRAINTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_on()
}

/// Has constraints count or not (the Fast Edit panel, the bottom bar), as a tap of their key would.
pub fn set_constraints(on: bool) {
    CONSTRAINTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .set(on);
}

/// Turns snapping on or off (the Fast Edit panel), as a tap of its key would.
pub fn set_snapping(on: bool) {
    SNAPPING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .set(on);
}

/// Turns models on or off (the Fast Edit panel), as a tap of their key would.
pub fn set_models(on: bool) {
    MODELS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .set(on);
}

/// Steps of the ways' keys since they were last taken: + for the next way, - for the previous one.
static WAY_STEPS: AtomicI32 = AtomicI32::new(0);

/// The ways' keys turned since the last call: + for the next way, - for the previous one.
pub(super) fn take_way_steps() -> i32 {
    WAY_STEPS.swap(0, Ordering::Relaxed)
}

/// The keys whose press fast editing kept from the game, to keep their release too.
static KEPT: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether the press of some key was kept from the game, and not its release yet.
pub(super) fn keeps_any() -> bool {
    !KEPT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_empty()
}

/// The keys fast editing takes from the game in its mode (the ways' before the array's: Ctrl + the
/// wheel is a way, the wheel alone the array's). The array's only while laying copies out
/// ([`super::array_tool::takes_wheel`]).
const TAKEN: [&Keybind; 5] = [
    &keybinds::SNAP,
    &keybinds::NEXT_WAY,
    &keybinds::PREVIOUS_WAY,
    &keybinds::ARRAY_MORE,
    &keybinds::ARRAY_FEWER,
];

/// The player's input gets `event` for the key Unreal calls `name`: whether the game is kept from
/// it, as one of the keys fast editing takes in its mode (counting the ways' steps as they come).
/// Game thread only.
pub fn keeps_from_game(name: &str, event: i32) -> bool {
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    match event {
        player_input::PRESSED | player_input::DOUBLE_CLICK => {
            if !is_on() {
                return false;
            }
            let wheel = super::array_tool::takes_wheel();
            let Some(key) = TAKEN.iter().find(|key| {
                let array = core::ptr::eq(**key, &keybinds::ARRAY_MORE)
                    || core::ptr::eq(**key, &keybinds::ARRAY_FEWER);
                (wheel || !array) && key.is_pressed_by(name)
            }) else {
                return false;
            };
            if core::ptr::eq(*key, &keybinds::NEXT_WAY) {
                WAY_STEPS.fetch_add(1, Ordering::Relaxed);
            } else if core::ptr::eq(*key, &keybinds::PREVIOUS_WAY) {
                WAY_STEPS.fetch_sub(1, Ordering::Relaxed);
            } else if core::ptr::eq(*key, &keybinds::ARRAY_MORE) {
                super::array_tool::add_wheel_step(1);
            } else if core::ptr::eq(*key, &keybinds::ARRAY_FEWER) {
                super::array_tool::add_wheel_step(-1);
            }
            if !kept.iter().any(|known| known == name) {
                kept.push(name.to_owned());
            }
            true
        }
        player_input::RELEASED => match kept.iter().position(|known| known == name) {
            Some(index) => {
                kept.swap_remove(index);
                true
            }
            None => false,
        },
        // Repeats of a key kept.
        _ => kept.iter().any(|known| known == name),
    }
}
