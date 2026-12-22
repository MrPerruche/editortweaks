//! Fast Edit's constraints in the sidecar (`brick_resize::constraints` makes and uses them): kept
//! with the references, as they go to the same file and the same undo history.
//!
//! Fast Edit asks for them ([`changed_since`]) whenever they changed otherwise than by it: another
//! vehicle, an undo, the file edited. What it changes ([`set`]) is written like changes of the
//! references, a moment later, and is a step to undo. Constraints that only went along with their
//! bricks ([`Change::Followed`]) are neither: the game undoes its bricks' moves, and until the
//! vehicle is saved its file has them where they were, so the constraints are written once it is
//! ([`write_with_vehicle`]).

use core::sync::atomic::{AtomicU64, Ordering};
use std::path::Path;

use model_io::sidecar::Constraint;

use super::{State, state, vehicle};

/// The last version given: each is given once, whatever the editor.
static VERSIONS: AtomicU64 = AtomicU64::new(0);

/// What a change of the constraints is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
    /// The player's.
    Edited,
    /// They went along with their bricks.
    Followed,
}

/// The constraints as they changed otherwise than by [`set`].
pub struct Changed {
    pub constraints: Vec<Constraint>,
    pub version: u64,
    /// Counts the vehicles they were of: another one than before, their history is over.
    pub vehicle: u64,
}

/// The constraints, if their version isn't `seen`. `None` too while the references are busy. Game
/// thread only.
pub fn changed_since(seen: Option<u64>) -> Option<Changed> {
    let state = state()?;
    (seen != Some(state.constraints_version)).then(|| Changed {
        constraints: state.constraints_told.clone(),
        version: state.constraints_version,
        vehicle: state.constraints_vehicle,
    })
}

/// Keeps `constraints` as Fast Edit just changed them. Whether they were (not while the references
/// are busy). Game thread only.
pub fn set(constraints: Vec<Constraint>, change: Change) -> bool {
    let Some(mut state) = state() else {
        return false;
    };
    if change == Change::Followed {
        // What the player changed before is its own step.
        state.commit();
    }
    state.constraints_told.clone_from(&constraints);
    state.sidecar.constraints = constraints;
    match change {
        Change::Edited => state.save(),
        Change::Followed => {
            state.baseline.constraints = state.sidecar.constraints.clone();
            state.constraints_moved = true;
        }
    }
    true
}

/// Notices constraints changed otherwise than by [`set`], for Fast Edit to ask for them.
pub(super) fn tell(state: &mut State) {
    let folder_changed = core::mem::take(&mut state.folder_changed);
    if state.constraints_told != state.sidecar.constraints {
        state
            .constraints_told
            .clone_from(&state.sidecar.constraints);
        state.constraints_version = VERSIONS.fetch_add(1, Ordering::Relaxed) + 1;
        if folder_changed {
            // Not a Save As, which keeps them.
            state.constraints_vehicle = state.constraints_version;
        }
    }
}

/// Writes constraints that moved with their bricks once the vehicle in `folder` was saved.
pub(super) fn write_with_vehicle(state: &mut State, folder: &Path) {
    let stamp = vehicle::stamp(&folder.join(vehicle::VEHICLE_FILE));
    let saved =
        matches!(&state.vehicle_stamp, Some((known, seen)) if known == folder && *seen != stamp);
    state.vehicle_stamp = Some((folder.to_owned(), stamp));
    if saved && state.constraints_moved {
        state.write();
    }
}
