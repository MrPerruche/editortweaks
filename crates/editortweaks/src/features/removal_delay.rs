//! The match settings' "Vehicle auto-removal delay" (Esc > Match, host or admin) goes down to
//! [`MIN_SECONDS`] instead of the game's 30 s. Only what the menu lets you pick: the game itself
//! takes any value (the server removes empty vehicles after it, at least 0.1 s later), so a vanilla
//! server honours it. Offline matches never remove vehicles anyway.
//!
//! How (`docs/re/auto-removal-delay.md`): the game makes the row's property once per run, holding
//! its limits as two `FTimespan`s (30 s and 1 h, in ticks of 100 ns) followed by `bAllowInfinite`.
//! When the row is added (`settings_list::watch`), those two numbers are looked for in the property
//! and the minimum is lowered. If they aren't found (a game update changed the property), nothing is
//! written and it's logged once.

use core::ffi::c_void;
use std::sync::Once;

use super::settings_list;
use crate::prelude::*;

/// The lowest delay the slider allows, in seconds.
const MIN_SECONDS: i64 = 1;

/// The row's field in `FMatchSettings`.
const FIELD: &str = "VehicleRemovalDelay";
/// `FTimespan` ticks per second.
const TICKS_PER_SECOND: i64 = 10_000_000;
/// The game's limits, in ticks: 30 s and 1 h.
const GAME_MIN: i64 = 30 * TICKS_PER_SECOND;
const GAME_MAX: i64 = 3_600 * TICKS_PER_SECOND;
/// Where in the property its limits are looked for, in bytes: after its vtable, and so that the
/// limits and the flag after them stay within the game's 0x30-byte object (they're at +0x18; BRMK's
/// larger object has them at +0x20).
const SEARCHED: core::ops::RangeInclusive<usize> = 0x08..=0x18;

pub struct RemovalDelay;

impl Feature for RemovalDelay {
    fn id(&self) -> &'static str {
        "removal_delay"
    }

    fn on_engine_init(&self) {
        match settings_list::watch(FIELD, lower_minimum) {
            Ok(()) => log!("active: the vehicle auto-removal delay goes down to {MIN_SECONDS} s"),
            Err(reason) => log!("inactive: {reason}"),
        }
    }
}

/// Lowers the minimum of the row's `property` (a `TSharedRef<FBrickProperty>`), if it holds the
/// game's limits.
fn lower_minimum(property: *const c_void) {
    static NOT_FOUND: Once = Once::new();
    // SAFETY: a live shared reference, whose first field is the object pointer.
    let object = unsafe { property.cast::<*mut u8>().read() };
    if object.is_null() {
        return;
    }
    let lowered = MIN_SECONDS * TICKS_PER_SECOND;
    // SAFETY: the property object is 0x30 bytes large: every read is within it (see `SEARCHED`),
    // where its 8-aligned fields are.
    let found = SEARCHED.step_by(8).find(|&at| unsafe {
        let limits = object.add(at).cast::<i64>();
        let min = limits.read_unaligned();
        let max = limits.add(1).read_unaligned();
        let allow_infinite = object.add(at + 16).read();
        (min == GAME_MIN || min == lowered) && max == GAME_MAX && allow_infinite == 1
    });
    match found {
        // SAFETY: the minimum just read there, in the game's own property object (made once per
        // run, used on the game thread only).
        Some(at) => unsafe { object.add(at).cast::<i64>().write_unaligned(lowered) },
        None => NOT_FOUND.call_once(|| {
            log!("the delay's limits weren't found in its row: it stays at 30 s at least")
        }),
    }
}
