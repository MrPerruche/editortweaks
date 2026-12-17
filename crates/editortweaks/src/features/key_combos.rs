//! Key combinations cover the key alone: with Ctrl held, a key having something on Ctrl + it (the
//! game's or the mod's) does only that. A setting ([`COMBINATIONS_FIRST`], on by default), to turn
//! off if another mod changes how keys work.
//!
//! The game does so among its own actions (`docs/re/input-bindings.md`), but the mod's keys aren't
//! among them, so without this Ctrl + X of the mod's would also do what the game has on X. When a key
//! goes down in the editor with a modifier key held, this looks at what's bound to it:
//!
//! - if a combination of the mod's that does something now needs more modifier keys than anything the
//!   game has on the key, the press, its repeats and its release are kept from the game
//!   ([`keeps_from_game`], called by the hook of `UPlayerInput::InputKey` in `click_swap`);
//! - a key of the mod's isn't held for what a combination covers ([`is_covered`], asked by
//!   `keybinds`), again only if that combination does something now.
//!
//! Which, and until when, is decided in the crate `key_combos`. Mouse buttons are left alone: the
//! features using them already share them with the game (`editor_buttons`).

use std::sync::{Mutex, Once, PoisonError};

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::fname::FName;
use key_combos::{Bound, Modifiers, Presses};

use super::key_context;
use super::keybinds;
use crate::framework::settings::{Section, Setting, Toggle};
use crate::framework::timings;
use crate::game::player_input::{self, Chord};
use crate::game::reflection;
use crate::platform::keyboard;
use crate::prelude::*;

static COMBINATIONS_FIRST: Toggle = Toggle::new(
    "CombinationsFirst",
    "Key combinations block single keys",
    "With a combination like Ctrl + X, only what is on Ctrl + X happens, not what is on X alone, be it the game's or Editor tweaks'. Turn this off if another mod changes how keys work.",
    true,
);

pub static SETTINGS: [Section; 1] = [Section {
    title: "Compatibility",
    settings: &[Setting::Toggle(&COMBINATIONS_FIRST)],
    unlisted: &[],
}];

/// The keys held, created with the first one pressed along modifier keys.
static PRESSES: Mutex<Option<Presses>> = Mutex::new(None);

pub struct KeyCombos;

impl Feature for KeyCombos {
    fn id(&self) -> &'static str {
        "key_combos"
    }

    fn on_load(&self) -> LoadResult {
        key_context::prepare()
    }

    fn on_engine_init(&self) {
        match key_context::get() {
            Ok(_) => log!(
                "active: key combinations cover single keys while the setting is on (now {})",
                if is_on() { "on" } else { "off" }
            ),
            Err(reason) => log!("inactive: {reason}"),
        }
    }
}

/// Whether combinations cover single keys.
pub fn is_on() -> bool {
    COMBINATIONS_FIRST.get()
}

/// The player's input gets `event` for `key`: whether that's kept from the game.
///
/// # Safety
/// `input` must be the live player input getting it, `key` a valid name. Game thread only, outside
/// of the input's handling.
pub unsafe fn keeps_from_game(input: *mut UObjectBase, key: &FName, event: i32) -> bool {
    let _span = timings::span("key_combos::keeps_from_game");
    let held = held();
    let pressed = event == player_input::PRESSED;
    // Nothing to decide, and nothing decided before.
    if (pressed && held == Modifiers::NONE || !pressed) && presses(|presses| presses.is_none()) {
        return false;
    }
    // SAFETY: per the contract.
    let name = unsafe { reflection::name_text(key) };
    let Some(code) = keyboard::virtual_key(&name).filter(|&code| key_combos::is_ordinary(code))
    else {
        return false;
    };
    match event {
        player_input::PRESSED => {
            let bound = if is_on() && held != Modifiers::NONE {
                // SAFETY: per the contract.
                unsafe { bound(input, key, held) }.unwrap_or_default()
            } else {
                Bound::default()
            };
            let kept = presses(|presses| presses.get_or_insert_default().pressed(code, bound));
            if kept {
                static LOG_FIRST: Once = Once::new();
                LOG_FIRST.call_once(|| log!("first key kept from the game: {name} with {held:?}"));
            }
            kept
        }
        player_input::REPEAT => {
            presses(|presses| presses.as_ref().is_some_and(|keys| keys.repeated(code)))
        }
        player_input::RELEASED => {
            presses(|presses| presses.as_mut().is_some_and(|keys| keys.released(code)))
        }
        _ => false,
    }
}

/// Whether the press of the key Unreal calls `name`, held now, was for something else than a key of
/// the mod's bound as `chord`.
pub fn is_covered(name: &str, needs: Modifiers) -> bool {
    presses(|presses| {
        presses.as_ref().is_some_and(|presses| {
            keyboard::virtual_key(name).is_some_and(|code| presses.is_covered(code, needs))
        })
    })
}

/// The modifier keys `chord` needs.
pub fn needs(chord: &Chord) -> Modifiers {
    Modifiers::new(chord.shift, chord.ctrl, chord.alt, chord.cmd)
}

/// What's bound to `key` in the editor, as far as `held` reaches it. `None` outside of the editor,
/// where the mod has no keys, or if it can't be told.
///
/// # Safety
/// As for [`keeps_from_game`].
unsafe fn bound(input: *mut UObjectBase, key: &FName, held: Modifiers) -> Option<Bound> {
    let context = key_context::get().ok()?;
    // SAFETY: per the contract; the input is checked to be the local player's, and the stack's
    // components are live.
    unsafe {
        if context.players.local() != Some(input) {
            return None;
        }
        let stack = context.stack(input).ok()?;
        let editor = context.editor(input, &stack)?;
        let mut handled = Vec::new();
        for &component in &stack {
            for by in context.players.handled(component).ok()? {
                handled.push((component, by.name));
            }
        }
        let mut bound = Bound::default();
        for binding in context.players.bindings(input) {
            let needs = needs(&binding.chord);
            if !same(&binding.chord.key, key) || !needs.reached_with(held) {
                continue;
            }
            let ours = keybinds::all().find(|keybind| {
                keybind
                    .action()
                    .is_some_and(|action| same(&action, &binding.name))
            });
            if let Some(keybind) = ours {
                if context.does_something(keybind, &editor) {
                    bound.ours.push(needs);
                }
                continue;
            }
            let mut by = handled
                .iter()
                .filter(|(_, name)| same(name, &binding.name))
                .peekable();
            if by.peek().is_none() {
                continue;
            }
            if by.any(|&(component, name)| context.is_enabled(component, name)) {
                bound.games.push(needs);
            } else {
                bound.games_idle.push(needs);
            }
        }
        Some(bound)
    }
}

/// The modifier keys held.
fn held() -> Modifiers {
    Modifiers::new(
        keyboard::is_shift_down(),
        keyboard::is_control_down(),
        keyboard::is_alt_down(),
        keyboard::is_command_down(),
    )
}

/// Runs `look` with the keys held.
fn presses<R>(look: impl FnOnce(&mut Option<Presses>) -> R) -> R {
    look(&mut PRESSES.lock().unwrap_or_else(PoisonError::into_inner))
}

fn same(a: &FName, b: &FName) -> bool {
    a.comparison_index == b.comparison_index && a.number == b.number
}
