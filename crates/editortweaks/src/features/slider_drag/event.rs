//! Running the game's mouse move handler with the event changed, and ending a drag as the game
//! does.

use core::ffi::c_void;

use super::{Sliders, drag};
use crate::game::reflection::{self, Parameters};
use crate::game::slate::{self, PointerEvent};
use crate::game::slider;
use crate::prelude::*;

/// Runs `call` with `event`'s modifier keys replaced by `modifier_keys`.
///
/// # Safety
/// `event` must be a valid event that nothing else uses during `call`, other than through it.
pub(super) unsafe fn with_modifier_keys<R>(
    event: *mut PointerEvent,
    modifier_keys: u16,
    call: impl FnOnce() -> R,
) -> R {
    // SAFETY: per the contract.
    unsafe {
        let saved = (*event).modifier_keys;
        (*event).modifier_keys = modifier_keys;
        let result = call();
        (*event).modifier_keys = saved;
        result
    }
}

/// Runs `call` with `event` turned into a Shift-drag that didn't move: the game then keeps the
/// drag's value (sending it on once per frame) and keeps the hidden cursor over the slider.
///
/// # Safety
/// `event` must be a valid event that nothing else uses during `call`, other than through it.
pub(super) unsafe fn as_still_shift_drag<R>(
    event: *mut PointerEvent,
    call: impl FnOnce() -> R,
) -> R {
    // SAFETY: per the contract.
    unsafe {
        let saved = ((*event).modifier_keys, (*event).cursor_delta);
        (*event).modifier_keys = slate::SHIFT;
        (*event).cursor_delta = [0.0; 2];
        let result = call();
        ((*event).modifier_keys, (*event).cursor_delta) = saved;
        result
    }
}

/// Runs `call`, the game's handling of a mouse move over `slider`, as if `slider` weren't being
/// dragged: the move changes nothing.
///
/// # Safety
/// `slider` must be a live slider being dragged. Game thread only.
pub(super) unsafe fn as_not_dragging<R>(
    sliders: &Sliders,
    slider: *mut c_void,
    call: impl FnOnce() -> R,
) -> R {
    // SAFETY: per the contract; the flag is put back right after.
    unsafe {
        sliders.drag.set_dragging(slider, false);
        let result = call();
        sliders.drag.set_dragging(slider, true);
        result
    }
}

/// Ends the drag of `slider` as the game's `OnReleased` does: commits its value, stops dragging and
/// tells its Blueprint.
///
/// # Safety
/// `slider` must be a live slider being dragged. Game thread only.
pub(super) unsafe fn end_drag(sliders: &Sliders, slider: *mut c_void) {
    log!("a slider was still dragged with the mouse button up: drag ended");
    drag::forget(slider);
    // SAFETY: per the contract; `OnReleased` makes the same calls.
    unsafe {
        let value = sliders.fields.value(slider);
        (sliders.set_value_internal)(slider, value, 1, 1, usize::from(slider::COMMITTED));
        sliders.drag.set_dragging(slider, false);
        if let Some((function, parameter)) = &sliders.update_is_dragging {
            let mut parameters = Parameters::new();
            reflection::put(&mut parameters, *parameter, false);
            if let Err(reason) = function.call_event(slider.cast(), &mut parameters) {
                log!("UpdateIsDragging: {reason}");
            }
        }
    }
}
