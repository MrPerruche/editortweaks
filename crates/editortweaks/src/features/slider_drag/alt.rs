//! Alt-drag: while Alt is held during a drag, the value keeps changing as long as the mouse is away
//! from where Alt was pressed: faster the farther it is (four times as fast at twice the distance)
//! and the larger the value is (10 to 100 takes as long as 100 to 1000), see
//! `slider_math::alt_drag_target`. Shift and Control slow it down, as they do normal drags (the
//! game's own keys for that, which stay).
//!
//! Mouse moves only add up how far the mouse went (the game sees a Shift-drag that didn't move); a
//! timer (`platform::timer`, about once per frame) moves the value. Releasing Alt carries on as a
//! normal drag from the value reached.

use core::ffi::c_void;
use std::time::Instant;

use super::{SLIDERS, Sliders, drag, drag_bounds, limit};
use crate::features::keybinds;
use crate::game::slider;
use crate::platform::cursor;
use crate::platform::keyboard;
use crate::platform::timer::ThreadTimer;
use crate::prelude::*;

/// The Alt-drag timer's interval, in milliseconds. Windows runs it at most once per pass of the
/// game's message loop, i.e. once per frame.
const INTERVAL_MS: u32 = 10;
/// The longest time an Alt-drag step covers, in seconds, so a hitch doesn't make the value jump.
const MAX_STEP_SECONDS: f32 = 0.1;

/// An Alt-drag going on, part of the drag's [`drag::Drag`].
pub(super) struct AltDrag {
    /// The mouse movement along the slider since Alt was pressed, in pixels (raw mouse counts).
    offset: f32,
    /// The slider's width on screen, in pixels.
    width: f32,
    last_step: Instant,
    /// Runs [`tick`]; stops when the Alt-drag is dropped.
    _timer: ThreadTimer,
}

/// Adds the mouse movement of an Alt-drag of `slider`, starting the Alt-drag if needed.
pub(super) fn moved(slider: *mut c_void, moved: f32, width: f32) {
    drag::with(slider, |drag| {
        if drag.alt.is_none() {
            let Some(timer) = ThreadTimer::start(INTERVAL_MS, tick) else {
                log!("can't start a timer for Alt-dragging");
                return;
            };
            drag.alt = Some(AltDrag {
                offset: 0.0,
                width,
                last_step: Instant::now(),
                _timer: timer,
            });
        }
        if let Some(alt) = &mut drag.alt {
            alt.offset += moved;
            alt.width = width;
        }
        // The value isn't under the cursor any more: an absolute drag after it carries on by the
        // mouse's movement rather than jumping to the cursor (with lifted limits).
        drag.absolute.take_over();
    });
}

/// The Alt-drag timer: moves the value by the time since the last step.
fn tick() {
    let step = drag::with_current(|drag| {
        let slider = drag.slider.get()?;
        let alt = drag.alt.as_mut()?;
        let now = Instant::now();
        let seconds = (now - alt.last_step).as_secs_f32().min(MAX_STEP_SECONDS);
        alt.last_step = now;
        Some((slider.cast::<c_void>(), alt.offset / alt.width, seconds))
    })
    .flatten();
    let (Some(sliders), Some((slider, distance, seconds))) = (SLIDERS.get(), step) else {
        drag::stop_alt();
        return;
    };
    // SAFETY: still in the object array, so alive, and a slider (it was being dragged).
    let dragging = unsafe { sliders.drag.is_dragging(slider) };
    // With the button up, the drag ends at the next mouse move (or the game's late release).
    let button_up = !cursor::primary_button_down() && keyboard::is_game_focused();
    if !dragging || button_up || !keybinds::KEEP_DRAGGING_SLIDERS.is_held() {
        // Released: a further mouse move drags normally from here.
        drag::stop_alt();
        return;
    }
    // Shift and Control slow it down: as if less time had passed.
    let seconds = seconds
        * slider_math::alt_drag_factor(keyboard::is_shift_down(), keyboard::is_control_down());
    // SAFETY: as above; timers run on the thread that started them, the game thread.
    unsafe { step_by(sliders, slider, distance, seconds) };
}

/// Moves `slider`'s value as an Alt-drag held `distance` slider widths away does in `seconds`.
///
/// # Safety
/// `slider` must be a live slider being dragged. Game thread only.
unsafe fn step_by(sliders: &Sliders, slider: *mut c_void, distance: f32, seconds: f32) {
    // SAFETY: per the contract.
    let ((min, max), current, (low, high)) = unsafe {
        (
            sliders.range.get(slider),
            sliders.drag.drag_value(slider),
            drag_bounds(sliders, slider),
        )
    };
    let target = slider_math::alt_drag_target(current, min, max, distance, seconds)
        .max(low)
        .min(high);
    if !target.is_finite() || target == current {
        return;
    }
    // Like the game's own drag step (`game::slider_drag`), except for the once-per-frame check.
    // SAFETY: per the contract.
    unsafe { sliders.drag.set_drag_value(slider, target) };
    limit::drag_step(sliders, slider, || {
        // SAFETY: per the contract.
        unsafe {
            (sliders.set_value_internal)(slider, target, 1, 1, usize::from(slider::INTERACTIVE))
        }
    });
}
