//! Vehicle files (`.brv`) from the editor's "Editor tweaks" menu:
//!
//! - **Save and copy .brv** ([`keybinds::SAVE_AND_COPY`], no key by default): saves the vehicle as
//!   Ctrl+S does (`game::editor_save`), then puts its file on the clipboard, to paste into Discord
//!   or Explorer. A copy named after the vehicle goes on it (the saved file is always called
//!   `Vehicle.brv`), in `SavedRemastered\EditorTweaks\Copied`. A vehicle never saved first opens the
//!   game's Save dialog: once it's saved there, the file is copied.
//! - **Import .brv file** ([`keybinds::QUICK_IMPORT`], no key by default): picks a `.brv` anywhere
//!   (Windows' Open dialog) and adds its bricks to the open vehicle, as the vehicle browser's Import
//!   does (`game::editor_import`), without making it a vehicle of the browser first. The game loads
//!   only saved vehicles, so the file is copied to `Vehicles\ET_Import\Vehicle.brv` for the
//!   (synchronous) load and that folder deleted right after (and at start-up, if a crash left it).
//!
//! Each shows a notification of how it went (and logs it). The game says nothing about a file it
//! refuses, so when an import adds no brick, the reason the game gives when such a file doesn't
//! spawn is shown the way it does then ([`refusal`]).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use brickrust::ue::coreuobject::UObjectBase;

use super::references::vehicle;
use super::{editor_menu, keybinds};
use crate::game::brick_editor;
use crate::game::editor_file::{EditorFile, FileInfo};
use crate::game::editor_import::ImportAction;
use crate::game::editor_save::SaveAction;
use crate::game::editor_view::{self, Bricks};
use crate::game::kismet;
use crate::game::zoom_notification::{self, ZoomNotification};
use crate::platform::{clipboard, file_dialog};
use crate::prelude::*;

pub struct BrvFiles;

/// How long a vehicle never saved before is waited for, once the Save dialog opened.
const SAVE_DIALOG_WAIT: Duration = Duration::from_secs(300);
/// How often that wait looks at the file.
const POLL: Duration = Duration::from_millis(500);
/// The notification's slot.
const NOTE: &str = "EditorTweaksBrvFiles";
/// The folder an imported file is loaded from, in the vehicles' folder (its name the item's id).
const IMPORT_FOLDER: &str = "ET_Import";

/// The game code this feature uses (after engine init).
struct Game {
    /// Save, or why it wasn't found (Import works without it).
    save: Result<SaveAction, String>,
    file: EditorFile,
    /// Import, or why it wasn't found (Save and copy works without it).
    import: Result<ImportAction, String>,
    /// The editor's bricks, to see whether an import added any; `None` (logged) if not found:
    /// a file the game refuses isn't told then.
    bricks: Option<Bricks>,
    /// Notifications; `None` (logged) if not found: only the log tells.
    notes: Option<ZoomNotification>,
}

static GAME: OnceLock<Game> = OnceLock::new();
/// Save and copy was picked in the menu: done at the editor's next tick.
static SAVE_AND_COPY: AtomicBool = AtomicBool::new(false);
/// Import was picked in the menu: the dialog opens at the editor's next tick.
static IMPORT: AtomicBool = AtomicBool::new(false);
/// Whether the keybinds were held last frame (a press is a change to held).
static SAVE_KEY_HELD: AtomicBool = AtomicBool::new(false);
static IMPORT_KEY_HELD: AtomicBool = AtomicBool::new(false);
/// The open dialog's answer, to come.
static DIALOG: Mutex<Option<Receiver<Option<PathBuf>>>> = Mutex::new(None);
/// A Save and copy waiting for the Save dialog: since when, and when it last looked.
static WAITING: Mutex<Option<Waiting>> = Mutex::new(None);

struct Waiting {
    since: Instant,
    started: SystemTime,
    last_poll: Instant,
}

impl Feature for BrvFiles {
    fn id(&self) -> &'static str {
        "brv_files"
    }

    fn on_load(&self) -> LoadResult {
        remove_import_folder();
        editor_menu::on_click(&keybinds::SAVE_AND_COPY, || {
            SAVE_AND_COPY.store(true, Ordering::Relaxed)
        });
        editor_menu::on_click(&keybinds::QUICK_IMPORT, || {
            IMPORT.store(true, Ordering::Relaxed)
        });
        brick_editor::after_tick(after_tick)
    }

    fn on_engine_init(&self) {
        match engine_init() {
            Ok(()) => log!("active: in the editor's Editor tweaks menu"),
            Err(reason) => log!("inactive: {reason}"),
        }
    }
}

fn engine_init() -> Result<(), String> {
    let game = Game {
        save: SaveAction::find().inspect_err(|reason| log!("no Save and copy .brv: {reason}")),
        file: EditorFile::find()?,
        import: ImportAction::find().inspect_err(|reason| log!("no Import .brv file: {reason}")),
        bricks: editor_view::bricks()
            .inspect_err(|reason| log!("refused files won't be told: {reason}"))
            .ok(),
        notes: zoom_notification::code()
            .and_then(zoom_notification::find)
            .inspect_err(|reason| log!("no notifications, only the log: {reason}"))
            .ok(),
    };
    let _ = GAME.set(game);
    Ok(())
}

fn after_tick(editor: *mut UObjectBase, _delta: f32) {
    let Some(game) = GAME.get() else {
        return;
    };
    if SAVE_AND_COPY.swap(false, Ordering::Relaxed)
        | pressed(&keybinds::SAVE_AND_COPY, &SAVE_KEY_HELD)
    {
        // SAFETY: the live editor ticking, on the game thread.
        unsafe { save_and_copy(game, editor) };
    }
    // SAFETY: as above.
    unsafe { keep_waiting(game, editor) };
    if IMPORT.swap(false, Ordering::Relaxed) | pressed(&keybinds::QUICK_IMPORT, &IMPORT_KEY_HELD) {
        // SAFETY: as above.
        unsafe { open_dialog(game) };
    }
    if let Some(picked) = dialog_answer() {
        // SAFETY: as above.
        unsafe { import(game, editor, &picked) };
    }
}

/// Whether `key` was pressed since last frame (`held` keeps whether it was held).
fn pressed(key: &keybinds::Keybind, held: &AtomicBool) -> bool {
    let now = key.is_held();
    now && !held.swap(now, Ordering::Relaxed)
}

/// Opens Windows' Open dialog for a `.brv` file.
///
/// # Safety
/// Game thread only.
unsafe fn open_dialog(game: &Game) {
    if let Err(reason) = &game.import {
        // SAFETY: per the contract.
        unsafe { note(game, &format!("Import .brv file is off: {reason}")) };
        return;
    }
    let filters = [file_dialog::Filter {
        name: "Brick Rigs vehicles (*.brv)",
        patterns: "*.brv",
    }];
    match file_dialog::open_file("Import a vehicle's bricks", &filters, None) {
        Some(answer) => *DIALOG.lock().unwrap_or_else(PoisonError::into_inner) = Some(answer),
        None => log!("Import .brv file: a file dialog is open already"),
    }
}

/// The file picked in the dialog, once it's closed with one.
fn dialog_answer() -> Option<PathBuf> {
    let mut dialog = DIALOG.lock().unwrap_or_else(PoisonError::into_inner);
    let answer = match dialog.as_ref()?.try_recv() {
        Err(TryRecvError::Empty) => return None,
        Ok(answer) => answer,
        Err(TryRecvError::Disconnected) => None,
    };
    *dialog = None;
    answer
}

/// Adds the bricks of the `.brv` file `picked` to the vehicle open in `editor`.
///
/// # Safety
/// `editor` must be the live editor. Game thread only.
unsafe fn import(game: &Game, editor: *mut UObjectBase, picked: &Path) {
    let Ok(action) = &game.import else {
        return;
    };
    // SAFETY: per the contract; only the count is kept.
    let count = || {
        let bricks = game.bricks.as_ref()?;
        Some(unsafe { bricks.editor_objects(editor) }.len())
    };
    let before = count();
    let result = stage(picked).and_then(|()| {
        // SAFETY: per the contract.
        unsafe { action.import(editor, IMPORT_FOLDER) }
    });
    remove_import_folder();
    match result {
        Ok(()) if before.is_some() && count() <= before => {
            let refusal = refusal(first_byte(picked));
            log!(
                "Import .brv file: {} added nothing: {}",
                picked.display(),
                refusal.english
            );
            // SAFETY: per the contract.
            unsafe { tell_refusal(game, &refusal) };
        }
        Ok(()) => log!("Import .brv file: {} loaded", picked.display()),
        Err(reason) => {
            log!(
                "Import .brv file: {} not imported: {reason}",
                picked.display()
            );
            // SAFETY: per the contract.
            unsafe { note(game, &format!("Not imported: {reason}")) };
        }
    }
}

/// Why the game refused a file: its own text for it.
#[derive(Debug, PartialEq, Eq)]
struct Refusal {
    /// The text's key in the string table [`TEXTS`].
    key: &'static str,
    /// What it reads in English, if the game's isn't found.
    english: &'static str,
}

/// The string table with the reasons a vehicle didn't spawn.
const TEXTS: &str = "Game";

const CORRUPT: Refusal = Refusal {
    key: "Name_PlayerSpawnResult_CorruptFile",
    english: "File is corrupt",
};
const TOO_NEW: Refusal = Refusal {
    key: "Name_PlayerSpawnResult_IncompatibleVersion",
    english: "File was created with a newer game version",
};

/// Why a file starting with `first_byte` was refused (`None`: an empty file). That byte is the
/// file's version: 0x12 for game 1.11.8, which refuses newer ones. Anything far past it is no
/// version but another kind of file (text starts at 0x20), so corrupt rather than too new.
fn refusal(first_byte: Option<u8>) -> Refusal {
    match first_byte {
        Some(0x13..0x20) => TOO_NEW,
        _ => CORRUPT,
    }
}

fn first_byte(file: &Path) -> Option<u8> {
    let mut byte = [0];
    std::fs::File::open(file)
        .and_then(|mut file| file.read_exact(&mut byte))
        .ok()
        .map(|()| byte[0])
}

/// Shows `refusal` as the game tells why a vehicle didn't spawn, or as a plain notification if that
/// fails.
///
/// # Safety
/// Game thread only.
unsafe fn tell_refusal(game: &Game, refusal: &Refusal) {
    let Some(notes) = &game.notes else {
        return;
    };
    let text = kismet::table_text(TEXTS, refusal.key).or_else(|reason| {
        log!("the game's own text isn't used: {reason}");
        kismet::string_to_text(refusal.english)
    });
    let shown = text.and_then(|text| {
        // SAFETY: per the contract; the overlay is live when found, the text just made.
        unsafe {
            match notes.overlay() {
                Some(overlay) => notes.show_failure(overlay, NOTE, text),
                None => {
                    text.release();
                    Err("the HUD isn't showing".into())
                }
            }
        }
    });
    if let Err(reason) = shown {
        log!("no failure notification: {reason}");
        // SAFETY: per the contract.
        unsafe { note(game, refusal.english) };
    }
}

/// Copies `picked` where the game loads the [`IMPORT_FOLDER`] item from.
fn stage(picked: &Path) -> Result<(), String> {
    let folder = import_folder().ok_or("the vehicles' folder wasn't found")?;
    std::fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let file = folder.join(vehicle::VEHICLE_FILE);
    std::fs::copy(picked, &file).map_err(|error| format!("{}: {error}", file.display()))?;
    Ok(())
}

fn import_folder() -> Option<PathBuf> {
    Some(vehicle::vehicles_folder()?.join(IMPORT_FOLDER))
}

/// Deletes the [`IMPORT_FOLDER`], if it's there.
fn remove_import_folder() {
    let Some(folder) = import_folder() else {
        return;
    };
    if folder.is_dir()
        && let Err(error) = std::fs::remove_dir_all(&folder)
    {
        log!("{} not deleted: {error}", folder.display());
    }
}

/// Saves the vehicle and copies its file, or waits for the Save dialog.
///
/// # Safety
/// `editor` must be the live editor. Game thread only.
unsafe fn save_and_copy(game: &Game, editor: *mut UObjectBase) {
    let save = match &game.save {
        Ok(save) => save,
        Err(reason) => {
            // SAFETY: per the contract.
            unsafe { note(game, &format!("Save and copy .brv is off: {reason}")) };
            return;
        }
    };
    // SAFETY: per the contract.
    let before = unsafe { game.file.read(editor) };
    let started = SystemTime::now();
    // SAFETY: per the contract.
    if let Err(reason) = unsafe { save.save(editor) } {
        log!("Save and copy: not saved: {reason}");
        // SAFETY: per the contract.
        unsafe { note(game, "Not saved: the game's Save didn't run") };
        return;
    }
    if saved_file(&before).is_some() {
        // Saved in place (or nothing to save): the file is the vehicle now.
        // SAFETY: per the contract.
        unsafe { copy(game, &before) };
        return;
    }
    // Never saved: the game asks for a name first.
    log!("Save and copy: waiting for the vehicle to be saved");
    *WAITING.lock().unwrap_or_else(PoisonError::into_inner) = Some(Waiting {
        since: Instant::now(),
        started,
        last_poll: Instant::now(),
    });
}

/// Copies the vehicle's file once the Save dialog saved it.
///
/// # Safety
/// `editor` must be the live editor. Game thread only.
unsafe fn keep_waiting(game: &Game, editor: *mut UObjectBase) {
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(wait) = waiting.as_mut() else {
        return;
    };
    if wait.last_poll.elapsed() < POLL {
        return;
    }
    wait.last_poll = Instant::now();
    if wait.since.elapsed() >= SAVE_DIALOG_WAIT {
        log!("Save and copy: the vehicle wasn't saved, nothing copied");
        *waiting = None;
        return;
    }
    // SAFETY: per the contract.
    let info = unsafe { game.file.read(editor) };
    let written = saved_file(&info)
        .and_then(|file| file.metadata().ok()?.modified().ok())
        .is_some_and(|modified| modified >= wait.started);
    if written {
        *waiting = None;
        drop(waiting);
        // SAFETY: per the contract.
        unsafe { copy(game, &info) };
    }
}

/// The saved file of the vehicle `info` describes, if it's saved (not only autosaved).
fn saved_file(info: &FileInfo) -> Option<PathBuf> {
    if info.local_id.is_empty() || info.local_id.eq_ignore_ascii_case("AutoSave") {
        return None;
    }
    let file = vehicle::folder_of(info)?.join(vehicle::VEHICLE_FILE);
    file.is_file().then_some(file)
}

/// Copies the saved file of the vehicle `info` describes under its name, and puts that on the
/// clipboard.
///
/// # Safety
/// Game thread only.
unsafe fn copy(game: &Game, info: &FileInfo) {
    let result = saved_file(info)
        .ok_or_else(|| "the saved file wasn't found".to_string())
        .and_then(|file| named_copy(&file, &info.title))
        .and_then(|copied| clipboard::put_files(&[&copied]).map(|()| copied));
    match result {
        Ok(copied) => {
            log!("Save and copy: {} on the clipboard", copied.display());
            // SAFETY: per the contract.
            unsafe { note(game, "Saved, .brv copied: paste it anywhere") };
        }
        Err(reason) => {
            log!("Save and copy: not copied: {reason}");
            // SAFETY: per the contract.
            unsafe { note(game, &format!("Saved, but not copied: {reason}")) };
        }
    }
}

/// Copies `file` to `SavedRemastered\EditorTweaks\Copied\<title>.brv`, replacing an older copy.
fn named_copy(file: &Path, title: &str) -> Result<PathBuf, String> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA isn't set")?;
    let folder = PathBuf::from(local).join(r"BrickRigs\SavedRemastered\EditorTweaks\Copied");
    std::fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let copied = folder.join(format!("{}.brv", file_name(title)));
    std::fs::copy(file, &copied).map_err(|error| format!("{}: {error}", copied.display()))?;
    Ok(copied)
}

/// `name` as a file name: characters Windows doesn't allow become `_`; "Vehicle" if empty.
fn file_name(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim_end_matches(['.', ' ']);
    if cleaned.is_empty() {
        "Vehicle".into()
    } else {
        cleaned.into()
    }
}

/// Shows `text` as a notification, if notifications were found.
///
/// # Safety
/// Game thread only.
unsafe fn note(game: &Game, text: &str) {
    let Some(notes) = &game.notes else {
        return;
    };
    // SAFETY: per the contract; the overlay is live when found.
    unsafe {
        if let Some(overlay) = notes.overlay()
            && let Err(reason) = notes.show_text(overlay, NOTE, text)
        {
            log!("no notification: {reason}");
        }
    }
}
