//! A drag carrying on from a property's limit: when a property stops a dragged value at its limit
//! (`property_limits`), the drag goes on from the value kept, so moving back takes effect right
//! away instead of first undoing the movement past the limit. The row's other sliders show the
//! values kept too (with the axes locked, the game gave them the dragged value).
//!
//! `property_limits` tells every value a property stores ([`stored`]); during a drag step
//! ([`drag_step`]) the last one is kept.

use core::ffi::c_void;
use std::cell::Cell;

use super::{Sliders, drag};
use crate::game::numeric_property::NumericValue;
use crate::game::slider;
use crate::game::weak_object::WeakObject;

/// A value a property stored: the one asked for, and the one it kept.
#[derive(Clone, Copy)]
struct Store {
    requested: NumericValue,
    stored: NumericValue,
}

thread_local! {
    /// While a drag step runs: the last value a property stored during it, if any.
    static STEP: Cell<Option<Option<Store>>> = const { Cell::new(None) };
}

/// Called by `property_limits` for every numeric value a property stores: `requested` is the value
/// asked for, `stored` the one kept.
pub(crate) fn stored(requested: &NumericValue, stored: &NumericValue) {
    if STEP.get().is_some() {
        STEP.set(Some(Some(Store {
            requested: *requested,
            stored: *stored,
        })));
    }
}

/// Runs `step`, a drag step of `slider` that may store its value into properties. If a property
/// stopped that value at its limit, the drag carries on from the value kept.
pub(super) fn drag_step<R>(sliders: &Sliders, slider: *mut c_void, step: impl FnOnce() -> R) -> R {
    let outer = STEP.replace(Some(None));
    let result = step();
    let store = STEP.replace(outer).flatten();
    if let Some(store) = store {
        // SAFETY: the slider this step dragged, alive during the step.
        unsafe { follow(sliders, slider, store) };
    }
    result
}

/// # Safety
/// `slider` must be a live slider being dragged. Game thread only.
unsafe fn follow(sliders: &Sliders, slider: *mut c_void, store: Store) {
    let used = usize::from(store.requested.num_used).min(3);
    let (requested, stored) = (&store.requested.data[..used], &store.stored.data[..used]);
    // The value the slider sent: `OnSliderValueChanged` put it into its component of the
    // property's value, and with the axes locked into every component and the row's other sliders.
    // SAFETY: per the contract.
    let (sent, row) = unsafe { (sliders.fields.value(slider), row_sliders(sliders, slider)) };
    let in_row = row.map(|row| row.iter().position(|&other| other == slider.cast_const()));
    let Some(component) = slider_math::kept_component(requested, stored, sent, in_row) else {
        return;
    };

    let kept = stored[component];
    if kept != sent {
        // SAFETY: per the contract.
        unsafe { sliders.drag.set_drag_value(slider, kept) };
    }
    // Show the values kept.
    // SAFETY: the dragged slider and its row's sliders are live.
    unsafe {
        match row {
            Some(row) => {
                for (&other, &value) in row.iter().zip(stored) {
                    show(sliders, other.cast_mut(), value);
                }
            }
            None => show(sliders, slider, kept),
        }
    }
}

/// Shows `value` in `slider` without sending it on (it's stored already).
///
/// # Safety
/// `slider` must be a live slider. Game thread only.
unsafe fn show(sliders: &Sliders, slider: *mut c_void, value: f32) {
    // SAFETY: per the contract; without clamping, `property_limits` leaves the value alone.
    unsafe {
        if sliders.fields.value(slider) != value {
            (sliders.set_value_internal)(slider, value, 0, 0, usize::from(slider::INTERACTIVE));
        }
    }
}

/// The sliders of `slider`'s property row, by component, if it's in one. The row is looked up once
/// per drag.
///
/// # Safety
/// `slider` must be a live slider. Game thread only. The slice is only valid during this frame.
unsafe fn row_sliders<'a>(sliders: &Sliders, slider: *mut c_void) -> Option<&'a [*const c_void]> {
    let rows = sliders.rows.as_ref()?;
    let look_up = || {
        rows.row_of(slider)
            // SAFETY: `row_of` only returns live objects.
            .map(|widget| unsafe { WeakObject::new(widget) })
    };
    let widget = drag::with(slider, |drag| {
        drag.row
            .get_or_insert_with(look_up)
            .as_ref()
            .and_then(WeakObject::get)
    })
    // The drag is borrowed already (it never is here): looked up anew.
    .unwrap_or_else(|| look_up().and_then(|row| row.get()))?;
    // SAFETY: a live NumericPropertyWidget, its sliders read now.
    let row = unsafe { rows.sliders(widget) };
    row.contains(&slider.cast_const()).then_some(row)
}
