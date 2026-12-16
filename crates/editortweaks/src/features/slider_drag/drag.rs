//! What the mod knows about the drag going on: one [`Drag`], made at the drag's first move and
//! dropped when it ends, so nothing of a drag carries over into the next.
//!
//! Borrowed only for a moment, never while game code runs (which may call back into this
//! feature); a borrow that's already taken is skipped rather than panicking (a panic would end the
//! game).

use core::ffi::c_void;
use std::cell::RefCell;
use std::time::Instant;

use slider_math::{Absolute, Button, ButtonWatch, Move, Step};

use super::alt::AltDrag;
use crate::game::weak_object::WeakObject;

pub(super) struct Drag {
    pub slider: WeakObject,
    /// How the mouse button is (a lost release ends the drag).
    button: ButtonWatch,
    /// An absolute drag, maybe taken over past the slider's end (or after an Alt-drag).
    pub absolute: Absolute,
    /// The Alt-drag going on, if Alt is held.
    pub alt: Option<AltDrag>,
    /// The slider's property row (its `UNumericPropertyWidget`), once looked up: none outside of
    /// property panels (e.g. settings).
    pub row: Option<Option<WeakObject>>,
}

thread_local! {
    static DRAG: RefCell<Option<Drag>> = const { RefCell::new(None) };
}

/// Runs `f` with the drag of `slider`, made now if the drag going on is another's (or none). `None`
/// if the drag is borrowed already.
pub(super) fn with<R>(slider: *mut c_void, f: impl FnOnce(&mut Drag) -> R) -> Option<R> {
    DRAG.with(|drag| {
        let mut drag = drag.try_borrow_mut().ok()?;
        let current = drag
            .as_ref()
            .is_some_and(|drag| drag.slider.is(slider.cast()));
        if !current {
            *drag = Some(Drag {
                // SAFETY: the slider whose drag is being handled, so alive.
                slider: unsafe { WeakObject::new(slider.cast()) },
                button: ButtonWatch::default(),
                absolute: Absolute::default(),
                alt: None,
                row: None,
            });
        }
        drag.as_mut().map(f)
    })
}

/// Runs `f` with the drag going on, if any (and not borrowed already).
pub(super) fn with_current<R>(f: impl FnOnce(&mut Drag) -> R) -> Option<R> {
    DRAG.with(|drag| drag.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Forgets the drag of `slider`, if it's the one known: it's over.
pub(super) fn forget(slider: *mut c_void) {
    let dropped = DRAG.with(|drag| {
        let mut drag = drag.try_borrow_mut().ok()?;
        drag.as_ref()
            .is_some_and(|drag| drag.slider.is(slider.cast()))
            .then(|| drag.take())
            .flatten()
    });
    // Dropped out of the borrow (its Alt-drag's timer stops).
    drop(dropped);
}

/// Whether a mouse move of `slider`'s drag should drag, by its mouse button being `up` at `now`.
pub(super) fn button(slider: *mut c_void, up: bool, now: Instant) -> Button {
    with(slider, |drag| drag.button.check(up, now)).unwrap_or(Button::Down)
}

/// What to do with a mouse move of `slider`'s absolute drag ([`Absolute::step`]).
pub(super) fn absolute(slider: *mut c_void, event: &Move) -> Step {
    with(slider, |drag| drag.absolute.step(event)).unwrap_or(Step::Game)
}

/// Stops the Alt-drag going on, if any.
pub(super) fn stop_alt() {
    let stopped = with_current(|drag| drag.alt.take()).flatten();
    // Dropped out of the borrow: its timer stops.
    drop(stopped);
}
