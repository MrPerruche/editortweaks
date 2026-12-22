//! The steps dragged values go by in every Fast Edit tool: the editor's own snapping, with its grid
//! and angle steps (`game::grid_snapping`), as when moving bricks in the game's move mode. Off,
//! nothing dragged is rounded. A button of the bottom bar and [`super::keybinds::GAME_SNAPPING`]
//! switch it; the Fast Edit panel has its steps.

use std::sync::OnceLock;

pub use crate::game::grid_snapping::{ANGLE, DISTANCE, ENABLED, Snapping};

use crate::game::grid_snapping::{self, GridSnapping};

static GAME: OnceLock<GridSnapping> = OnceLock::new();

/// Finds the game's settings; without them, only moves go by steps. After engine init.
pub fn install() -> Result<(), String> {
    let _ = GAME.set(grid_snapping::find()?);
    Ok(())
}

/// The game's settings now (off if they weren't found). Game thread only.
pub fn settings() -> Snapping {
    // SAFETY: on the game thread, as every caller (ticks, input handlers, a panel's rows).
    GAME.get()
        .and_then(|game| unsafe { game.get() })
        .unwrap_or(Snapping {
            enabled: false,
            distance: 0.0,
            angle: 0.0,
        })
}

/// Changes the game's settings. Game thread only.
pub fn change(change: impl FnOnce(&mut Snapping)) {
    let mut now = settings();
    change(&mut now);
    if let Some(game) = GAME.get() {
        // SAFETY: on the game thread, per the contract.
        unsafe { game.set(now) };
    }
}

pub fn is_on() -> bool {
    settings().enabled
}

/// The steps dragged lengths (cm) and angles (degrees) go by now; 0: any value.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Steps {
    pub distance: f64,
    pub angle: f64,
}

/// See [`Steps`]. Game thread only.
pub fn steps() -> Steps {
    let now = settings();
    if now.enabled {
        Steps {
            distance: f64::from(now.distance.max(0.0)),
            angle: f64::from(now.angle.max(0.0)),
        }
    } else {
        Steps::default()
    }
}
