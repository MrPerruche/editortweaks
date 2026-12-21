//! The Move submode of Fast Edit (`docs/fast-edit-mode.md`): dragging a brick moves it with the
//! selection, as the moves of [`super::motion`] do, without starting a move first.
//!
//! A press on a brick waits ([`MovePress`]): let go without moving the mouse, it's a click, which
//! selects the brick as in Select (Shift: adds it). Once the mouse moves [`DRAG_PIXELS`], the brick
//! is selected if it isn't (alone, or added with Shift), the game's move of the selection starts
//! with the gizmo (the mouse free), and once the move shows, the drag goes on as a move's, from
//! where it was pressed: the mouse's way meanwhile is kept in the press's [`Pointer`]. Letting go
//! applies the move (one undo step): the selection and the editor are back as in the submode.
//!
//! The selection and the move are asked of `editor_modes` ([`editor_modes::request`]), which does
//! them at the editor's next tick, outside of this feature's lock.

use std::time::{Duration, Instant};

use crate::features::mouse_moves::Pointer;
use crate::game::weak_object::WeakObject;

/// How far the mouse must move (pixels) for a press to be a drag, not a click.
pub const DRAG_PIXELS: f32 = 4.0;

/// How long the game's move may take to show after it's asked for, before the press is dropped.
pub const START_WAIT: Duration = Duration::from_secs(1);

/// A press on a brick in the Move submode, until it's a click or a drag.
pub struct MovePress {
    /// The brick pressed on.
    pub object: WeakObject,
    /// Whether with Shift (the game's `AddToSelection`): the brick is added to the selection.
    pub add: bool,
    /// Where the drag points: from where it was pressed.
    pub pointer: Pointer,
    pub phase: Phase,
}

pub enum Phase {
    /// The button is down, the mouse hasn't moved far.
    Pressed,
    /// The move was asked for, since then: the drag starts once it shows.
    Starting(Instant),
}

impl MovePress {
    pub fn new(object: WeakObject, add: bool, at: [f32; 2]) -> Self {
        Self {
            object,
            add,
            pointer: Pointer::new(at),
            phase: Phase::Pressed,
        }
    }

    /// Follows the mouse for a frame (the cursor where it is, if known): whether it's gone far
    /// enough to be a drag.
    pub fn is_drag(&mut self, cursor: Option<[f32; 2]>) -> bool {
        let at = self.pointer.point(cursor);
        let start = self.pointer.start();
        (at[0] - start[0]).hypot(at[1] - start[1]) >= DRAG_PIXELS
    }

    /// Whether the move was asked for too long ago to still be waited for.
    pub fn waited_too_long(&self) -> bool {
        matches!(self.phase, Phase::Starting(since) if since.elapsed() > START_WAIT)
    }
}
