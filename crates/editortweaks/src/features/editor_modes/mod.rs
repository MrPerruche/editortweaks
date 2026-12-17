//! The editor's modes of the mod (`docs/editor-modes.md`): [`Mode::Select`], the game's editing as it
//! is, and modes of ours in its place, e.g. [`Mode::References`], where clicks and the side panel are
//! about references instead of bricks. One is on at a time, per editor; every editor opens in
//! Select.
//!
//! How: the mod answers for the game's default mode (`game::default_mode`), so the game itself asks
//! which keys there are, what the side panel shows, whether bricks light up under the mouse and what
//! a click does, and gets the current mode's answers: what [`Mode`] says, and for the clicks, the
//! [`Tool`] of the feature the mode belongs to ([`offer`]). Moving bricks, placing one or picking
//! one for a property stay the game's own modes: they interrupt ours, which is back after them.
//!
//! A switch asked for ([`ask`]) happens at the editor's next tick outside of those
//! (`::editor_modes::Switch`). A mode that isn't about bricks keeps none selected: whatever selected
//! one (a brick placed, the right click's menu) is undone at the next tick.
//!
//! If the game's mode can't be answered for (after a game update, say), the editor stays in Select
//! and there are no buttons to leave it. They're a row of the bottom bar for now: how modes are
//! picked is still to be designed.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard, Once, OnceLock, PoisonError};

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::fname::FName;
use editor_modes::{Event, Switch};

use super::editor_menu::{self, BarButton};
use super::keybinds::{self, Keybind};
use crate::game::brick_editor;
use crate::game::default_mode::{self, Answers, Attached, DefaultMode};
use crate::game::editor_mode::{self, EditorModes as GameModes, Selector};
use crate::game::editor_object::{self, Selection};
use crate::game::editor_view::{self, Bricks};
use crate::game::kismet;
use crate::game::weak_object::WeakObject;
use crate::prelude::*;

/// What the editor is for now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Mode {
    /// Selecting and editing bricks: the game's editor.
    Select,
    /// Selecting and editing references (`references`).
    References,
}

impl Mode {
    /// Whether it's about bricks: they can be selected, the side panel shows their properties, and
    /// tools acting on them work.
    fn is_about_bricks(self) -> bool {
        match self {
            Mode::Select => true,
            Mode::References => false,
        }
    }
}

/// What a mode of ours does, given by the feature it belongs to ([`offer`]). Called on the game
/// thread, with no lock of this module held.
pub trait Tool: Sync {
    /// The left button went down in the view (`add`: with Shift). In the game's place: no brick is
    /// pressed, so none gets selected or dragged.
    ///
    /// # Safety
    /// `editor` must be the live editor. Game thread only.
    unsafe fn press(&self, editor: *mut UObjectBase, add: bool);

    /// It came up there.
    ///
    /// # Safety
    /// As for [`Self::press`].
    unsafe fn release(&self, editor: *mut UObjectBase, add: bool);

    /// The mode is off from now on (not called for an editor that closes).
    ///
    /// # Safety
    /// As for [`Self::press`].
    unsafe fn left(&self, editor: *mut UObjectBase);
}

/// The actions that select bricks or work on the selected ones, whose keys a mode that isn't about
/// bricks doesn't have (the names of the game's input table). Delete, Duplicate, Hide and Cancel
/// stay: features take them over for what's theirs (`editor_buttons`), and with no brick selected
/// the game does nothing.
const BRICK_ACTIONS: [&str; 18] = [
    "ToggleSelection",
    "InvertSelection",
    "SelectAttached",
    "SelectAttachedRecursive",
    "SelectByType",
    "SelectByBrick",
    "SelectByColor",
    "SelectByMaterial",
    "SelectByPattern",
    "SelectByEditorGroup",
    "SelectByWeldGroup",
    "MoveSelection",
    "MirrorSelection",
    "DuplicateSelectionMirrored",
    "AddToEditorGroup",
    "RemoveFromEditorGroup",
    "AddToWeldGroup",
    "RemoveFromWeldGroup",
];

/// The keys going to a mode (none by default: the bottom bar's buttons do the same).
static KEYS: [(&Keybind, Mode); 2] = [
    (&keybinds::MODE_SELECT, Mode::Select),
    (&keybinds::MODE_REFERENCES, Mode::References),
];

pub struct EditorModes;

/// What the modes need of the game (after engine init).
struct Game {
    default_mode: DefaultMode,
    modes: GameModes,
    selector: Selector,
    bricks: Bricks,
    selection: Selection,
}

static GAME: OnceLock<Game> = OnceLock::new();
/// [`BRICK_ACTIONS`], as the game names them.
static BRICK_ACTION_NAMES: OnceLock<Vec<FName>> = OnceLock::new();
static TOOLS: Mutex<Vec<(Mode, &'static dyn Tool)>> = Mutex::new(Vec::new());
static STATE: Mutex<State> = Mutex::new(State::new());
/// The mode that's on, as [`State::switch`] has it: asked from anywhere, also while that's used.
static CURRENT: AtomicU8 = AtomicU8::new(Mode::Select as u8);

struct State {
    /// The editor the rest is about.
    editor: Option<WeakObject>,
    switch: Switch<Mode>,
    /// Its default mode asks us; `Err` if that can't be (logged).
    attached: Result<bool, ()>,
    /// The keys of [`KEYS`] that were held at the last tick.
    held: [bool; KEYS.len()],
}

// SAFETY: a weak pointer, only used on the game thread.
unsafe impl Send for State {}

impl State {
    const fn new() -> Self {
        Self {
            editor: None,
            switch: Switch::new(Mode::Select),
            attached: Ok(false),
            held: [false; KEYS.len()],
        }
    }
}

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The mode that's on. During a move (or another operation of the game's), the one it interrupted.
pub fn current() -> Mode {
    if CURRENT.load(Ordering::Relaxed) == Mode::References as u8 {
        Mode::References
    } else {
        Mode::Select
    }
}

/// Whether the mode that's on is about bricks: tools selecting or editing them work only then.
pub fn is_about_bricks() -> bool {
    current().is_about_bricks()
}

/// Asks for `mode` from the editor's next tick, or the end of the move if bricks are being moved.
/// Nothing happens if no feature [offers](offer) it.
pub fn ask(mode: Mode) {
    if mode == Mode::Select || tool_of(mode).is_some() {
        state().switch.ask(mode);
    }
}

/// Makes `mode` one that can be on, with `tool` for what it does. In the feature's
/// `on_engine_init`, once it has all it needs.
pub fn offer(mode: Mode, tool: &'static dyn Tool) {
    TOOLS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((mode, tool));
}

fn tool_of(mode: Mode) -> Option<&'static dyn Tool> {
    TOOLS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(offered, _)| *offered == mode)
        .map(|&(_, tool)| tool)
}

impl Feature for EditorModes {
    fn id(&self) -> &'static str {
        "editor_modes"
    }

    fn on_load(&self) -> LoadResult {
        brick_editor::after_tick(after_tick)?;
        editor_menu::add_bar_row(
            &[
                BarButton {
                    keybind: &keybinds::MODE_SELECT,
                    handler: || ask(Mode::Select),
                    active: || current() == Mode::Select,
                },
                BarButton {
                    keybind: &keybinds::MODE_REFERENCES,
                    handler: || ask(Mode::References),
                    active: || current() == Mode::References,
                },
            ],
            shows_buttons,
        );
        Ok(())
    }

    fn on_engine_init(&self) {
        match engine_init() {
            Ok(()) => log!("active: the editor's default mode asks the mod"),
            Err(reason) => log!("inactive, the editor only has the game's mode: {reason}"),
        }
    }
}

fn engine_init() -> Result<(), String> {
    let names = BRICK_ACTIONS
        .iter()
        .map(|name| kismet::string_to_name(name))
        .collect::<Result<_, _>>()?;
    let _ = BRICK_ACTION_NAMES.set(names);
    let game = Game {
        modes: editor_mode::find()?,
        selector: editor_mode::selector()?,
        bricks: editor_view::bricks()?,
        selection: editor_object::selection()?,
        // Last: it can't be tried again.
        default_mode: default_mode::take_over(&AnswerForMode)?,
    };
    let _ = GAME.set(game);
    Ok(())
}

/// Whether the bottom bar has the modes' buttons: there's another mode than Select, and the game
/// isn't doing something else (the bar then shows what that needs).
fn shows_buttons() -> bool {
    let Some(game) = GAME.get() else {
        return false;
    };
    let editor = {
        let state = state();
        if state.attached != Ok(true) {
            return false;
        }
        state.editor.as_ref().and_then(WeakObject::get_live)
    };
    // SAFETY: a live editor, on the game thread (the bar lists its widgets, or asks about one).
    editor.is_some_and(|editor| unsafe { game.modes.is_editing(editor) })
        && tool_of(Mode::References).is_some()
}

fn after_tick(editor: *mut UObjectBase, _delta: f32) {
    let Some(game) = GAME.get() else {
        return;
    };
    // SAFETY: the live editor ticking, on the game thread.
    unsafe { tick(game, editor) };
}

/// A frame of `editor`: attaches to a new one, switches modes as asked, and keeps bricks unselected
/// in a mode that isn't about them.
///
/// # Safety
/// `editor` must be the live editor, outside of its mode's functions. Game thread only, holding no
/// lock.
unsafe fn tick(game: &Game, editor: *mut UObjectBase) {
    let mut state = state();
    if !state
        .editor
        .as_ref()
        .is_some_and(|known| known.is(editor) && known.get_live().is_some())
    {
        *state = State {
            // SAFETY: per the contract.
            editor: Some(unsafe { WeakObject::new(editor) }),
            ..State::new()
        };
        CURRENT.store(Mode::Select as u8, Ordering::Relaxed);
    }
    let mut relist = false;
    if state.attached == Ok(false) {
        // SAFETY: per the contract.
        state.attached = match unsafe { game.default_mode.attach(editor) } {
            Ok(Attached::NotYet) => Ok(false),
            Ok(Attached::Now) => {
                log!("a new editor, in {:?}", state.switch.current());
                // The bottom bar listed its buttons already, without ours.
                relist = true;
                Ok(true)
            }
            Ok(Attached::Already) => Ok(true),
            Err(reason) => {
                log!("this editor only has the game's mode: {reason}");
                Err(())
            }
        };
    }
    if state.attached != Ok(true) {
        return;
    }
    for (index, (key, mode)) in KEYS.iter().enumerate() {
        let held = key.is_held();
        if held && !state.held[index] && (*mode == Mode::Select || tool_of(*mode).is_some()) {
            state.switch.ask(*mode);
        }
        state.held[index] = held;
    }
    // SAFETY: per the contract.
    let mode_object = unsafe { game.modes.default_mode(editor) };
    let events = state.switch.tick(mode_object.is_some());
    let mode = state.switch.current();
    CURRENT.store(mode as u8, Ordering::Relaxed);
    // What follows asks for the mode, the buttons and the panel's rows.
    drop(state);

    let mut switched = false;
    for event in events {
        match event {
            Event::Left(left) => {
                if let Some(tool) = tool_of(left) {
                    // SAFETY: per the contract.
                    unsafe { tool.left(editor) };
                }
            }
            Event::Entered(entered) => {
                log!("{entered:?}");
                switched = true;
            }
            Event::Resumed(resumed) => {
                static LOG_RESUMED: Once = Once::new();
                LOG_RESUMED.call_once(|| log!("back in {resumed:?} after an operation"));
            }
        }
    }
    if let Some(mode_object) = mode_object
        && !mode.is_about_bricks()
    {
        // SAFETY: per the contract; the mode object is the editor's default mode.
        unsafe {
            if switched {
                game.default_mode.unhover(editor);
            }
            if any_selected(game, editor) {
                game.selector.select(mode_object, &[], false);
            }
        }
    }
    if switched {
        // SAFETY: per the contract.
        unsafe { game.default_mode.refresh(editor) };
    }
    if switched || relist {
        editor_menu::refresh_bottom_bar();
    }
}

/// Whether any brick of `editor` is selected.
///
/// # Safety
/// `editor` must be the live editor. Game thread only.
unsafe fn any_selected(game: &Game, editor: *mut UObjectBase) -> bool {
    // SAFETY: per the contract; the editor's objects are live.
    unsafe {
        game.bricks
            .editor_objects(editor)
            .iter()
            .any(|&object| game.selection.is_selected(object))
    }
}

/// What the game's default mode is told, for the mode that's on.
struct AnswerForMode;

impl Answers for AnswerForMode {
    fn left_out(&self) -> &[FName] {
        match BRICK_ACTION_NAMES.get() {
            Some(names) if !is_about_bricks() => names,
            _ => &[],
        }
    }

    fn is_about_bricks(&self) -> bool {
        is_about_bricks()
    }

    unsafe fn press(&self, editor: *mut UObjectBase, add: bool) -> bool {
        let tool = tool_of(current());
        if let Some(tool) = tool {
            // SAFETY: per the contract.
            unsafe { tool.press(editor, add) };
        }
        tool.is_some()
    }

    unsafe fn release(&self, editor: *mut UObjectBase, add: bool) -> bool {
        let tool = tool_of(current());
        if let Some(tool) = tool {
            // SAFETY: per the contract.
            unsafe { tool.release(editor, add) };
        }
        tool.is_some()
    }
}
