//! Which folder the open vehicle is saved in, and noticing when its sidecar or a reference's file
//! changes on disk.
//!
//! The game autosaves an unsaved vehicle into a folder of its own, `Vehicles\AutoSave` (its file
//! browser lists it as the "dedicated autosave", `bInIsDedicatedAutoSave`, and recovers it from
//! there), whichever vehicle it is: each autosave of another unsaved vehicle replaces the last. So
//! a sidecar there is marked with the autosave it was written with ([`mark_for`]), and belongs to
//! the vehicle there only while that's still the one autosaved ([`belongs`]). Coop's autosave
//! folder works the same way: each session's vehicle replaces the last one's.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use model_io::sidecar::{self, Mark, Reference, Sidecar};

use crate::features::coop::AUTOSAVE_FOLDER as COOP_AUTOSAVE_FOLDER;
use crate::game::editor_file::FileInfo;

/// The game's autosave folder's name in the vehicles' folder, and the vehicle file in an autosave
/// folder.
const AUTOSAVE_FOLDER: &str = "AutoSave";
const AUTOSAVE_FILE: &str = "Autosave.brv";
/// A saved vehicle's file in its folder.
pub const VEHICLE_FILE: &str = "Vehicle.brv";

/// Where the game saves vehicles: `SavedRemastered\Vehicles` in its local data, one folder per
/// vehicle named after its local id.
pub fn vehicles_folder() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(local).join(r"BrickRigs\SavedRemastered\Vehicles"))
}

/// The folder of the vehicle `info` describes, if it's saved on this computer.
pub fn folder_of(info: &FileInfo) -> Option<PathBuf> {
    let id = info.local_id.as_str();
    if id.is_empty() {
        return None;
    }
    let path = Path::new(id);
    let folder = if path.is_absolute() {
        // A full path: the folder itself, or the folder of the vehicle's file.
        if path.is_dir() {
            path.to_path_buf()
        } else {
            path.parent()?.to_path_buf()
        }
    } else if id.contains(['/', '\\', ':']) || id == "." || id == ".." {
        return None;
    } else {
        vehicles_folder()?.join(id)
    };
    folder.is_dir().then_some(folder)
}

/// The folder the game autosaves unsaved vehicles in (it may not exist).
pub fn autosave_folder() -> Option<PathBuf> {
    Some(vehicles_folder()?.join(AUTOSAVE_FOLDER))
}

/// Whether `folder` is `name` in the vehicles' folder (told by name, as Windows does: any case).
fn is_vehicles_folder(folder: &Path, name: &str) -> bool {
    vehicles_folder().is_some_and(|vehicles| {
        vehicles
            .join(name)
            .to_string_lossy()
            .eq_ignore_ascii_case(&folder.to_string_lossy())
    })
}

/// Whether `folder` is the game's autosave folder.
pub fn is_game_autosave(folder: &Path) -> bool {
    is_vehicles_folder(folder, AUTOSAVE_FOLDER)
}

/// Whether `folder` is coop's autosave folder.
pub fn is_coop_autosave(folder: &Path) -> bool {
    is_vehicles_folder(folder, COOP_AUTOSAVE_FOLDER)
}

/// Whether `folder` is an autosave folder, where one vehicle replaces another.
pub fn is_autosave(folder: &Path) -> bool {
    is_game_autosave(folder) || is_coop_autosave(folder)
}

/// The stamp of the vehicle in the game's autosave folder, `None` if there's none.
pub fn autosave_stamp() -> Option<Stamp> {
    stamp(&autosave_folder()?.join(AUTOSAVE_FILE))
}

/// The stamp of the vehicle in coop's autosave folder, `None` if there's none.
pub fn coop_autosave_stamp() -> Option<Stamp> {
    stamp(
        &vehicles_folder()?
            .join(COOP_AUTOSAVE_FOLDER)
            .join(AUTOSAVE_FILE),
    )
}

/// The mark a sidecar written into `folder` gets: in an autosave folder, the vehicle autosaved
/// there now; elsewhere none (the folder is the vehicle's own).
pub fn mark_for(folder: &Path) -> Option<Mark> {
    is_autosave(folder)
        .then(|| Mark::of(folder, AUTOSAVE_FILE))
        .flatten()
}

/// Whether `sidecar`, read in `folder`, belongs to the vehicle there: in an autosave folder only
/// if it's marked with the vehicle autosaved there now (one unmarked was written before marks).
pub fn belongs(sidecar: &Sidecar, folder: &Path) -> bool {
    !is_autosave(folder)
        || sidecar
            .vehicle
            .as_ref()
            .is_some_and(|mark| mark.file == AUTOSAVE_FILE && mark.matches(folder))
}

/// Whether `folder` was created after `time` (give or take a moment for clocks and rounding): the
/// game just saved a vehicle into it, rather than opening one saved before.
pub fn created_after(folder: &Path, time: SystemTime) -> bool {
    const SLACK: Duration = Duration::from_secs(2);
    std::fs::metadata(folder)
        .and_then(|metadata| metadata.created())
        .is_ok_and(|created| created + SLACK >= time)
}

/// A file's size and modification time: when either changes, the file changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    bytes: u64,
    modified: Option<SystemTime>,
}

/// The stamp of `path`, `None` if there's no file.
pub fn stamp(path: &Path) -> Option<Stamp> {
    let metadata = std::fs::metadata(path).ok()?;
    metadata.is_file().then(|| Stamp {
        bytes: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

/// The sidecar's path in `folder`.
pub fn sidecar_path(folder: &Path) -> PathBuf {
    folder.join(sidecar::FILE_NAME)
}

/// The file `reference` shows, best candidate first (relative paths are relative to the vehicle's
/// folder; an unsaved vehicle has none, so only full paths count), with its stamp; `None` if none
/// of them is there.
pub fn find_file(reference: &Reference, folder: Option<&Path>) -> Option<(PathBuf, Stamp)> {
    let candidates = match folder {
        Some(folder) => reference.file_candidates(folder),
        None => vec![PathBuf::from(&reference.source.path)],
    };
    candidates
        .into_iter()
        .filter(|candidate| !candidate.as_os_str().is_empty())
        .filter_map(|candidate| match folder {
            _ if candidate.is_absolute() => Some(candidate),
            Some(folder) => Some(folder.join(candidate)),
            None => None,
        })
        .find_map(|path| stamp(&path).map(|stamp| (path, stamp)))
}
