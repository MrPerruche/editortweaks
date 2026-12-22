//! The editor's modes of the mod (`docs/editor-modes.md`): [`Mode::Select`], the game's editing as it
//! is, and modes of ours in its place: [`Mode::FastEditing`], and [`Mode::Engineering`], which has
//! nothing of its own yet. One is on at a time, per editor; every editor opens in Select.
//!
//! How: the mod answers for the game's default mode (`game::default_mode`), so the game itself asks
//! which keys there are, what the side panel shows, whether bricks light up under the mouse and what
//! a click does, and gets the current mode's answers: what [`Mode`] says, and for the clicks, the
//! [`Tool`] of the feature the mode belongs to, if it has one ([`set_tool`]). Moving bricks, placing
//! one or picking one for a property stay the game's own modes: they interrupt ours, which is back
//! after them.
//!
//! A switch asked for ([`ask`]) happens at the editor's next tick outside of those
//! (`::editor_modes::Switch`). A mode that isn't about bricks keeps none selected: whatever selected
//! one (a brick placed, the right click's menu) is undone at the next tick.
//!
//! The modes are picked in a row of buttons ([`Act`]), the last of the editor's bottom bar
//! (`editor_menu`): the modes on the left, on the right what the one that's on offers. Moving bricks
//! has a button among them, although it's the game's: the row has to show all there is. It starts and
//! ends as with the game's keys (`game::editor_actions`).
//!
//! If the game's mode can't be answered for (after a game update, say), the editor stays in Select,
//! without those buttons.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard, Once, OnceLock, PoisonError};
use std::time::Instant;

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::fname::FName;
use editor_modes::tap::Tap;
use editor_modes::{Event, Switch};

use super::brick_resize;
use super::editor_menu::{self, BarButton};
use super::keybinds::{self, Keybind};
use crate::game::brick_editor;
use crate::game::default_mode::{self, Answers, Attached, DefaultMode};
use crate::game::editor_actions::{self, MoveActions};
use crate::game::editor_mode::{self, EditorModes as GameModes, Moving, Selector};
use crate::game::editor_object::{self, Selection};
use crate::game::editor_view::{self, Bricks};
use crate::game::kismet;
use crate::game::weak_object::WeakObject;
use crate::platform::keyboard;
use crate::prelude::*;

/// What the editor is for now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Mode {
    /// Selecting and editing bricks: the game's editor.
    Select,
    /// The same with fast editing on, without holding its key (`brick_resize`).
    FastEditing,
    /// How the vehicle works: its wiring and physics. Nothing of its own yet: the same as Select.
    Engineering,
}

impl Mode {
    const ALL: [Self; 3] = [Self::Select, Self::FastEditing, Self::Engineering];

    /// Whether it's about bricks: they can be selected, the side panel shows their properties, and
    /// tools acting on them work.
    fn is_about_bricks(self) -> bool {
        match self {
            Mode::Select | Mode::FastEditing | Mode::Engineering => true,
        }
    }
}

/// The submodes of [`Mode::FastEditing`]: what dragging a brick does there (`brick_resize`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Submode {
    /// Its faces, edges and corners resize it, a spinner's shape it.
    Resize,
    /// It moves, with the selection.
    Move,
    /// Clicks on two pieces of bricks make a brick spanning them.
    Bridge,
    /// Dragging a piece of a brick lays copies of it out.
    Array,
    /// Clicking a piece of a brick makes a shape the other tools keep what they drag on.
    Constraints,
}

impl Submode {
    const ALL: [Self; 5] = [
        Self::Resize,
        Self::Move,
        Self::Bridge,
        Self::Array,
        Self::Constraints,
    ];
}

/// Something a feature asks of the editor, done at the editor's next tick with no lock held.
pub enum Request {
    /// Selects `objects` (adding them with `add`); none and not adding: leaves the selection as it
    /// is. With `then_move`, starts moving the selection after, with the gizmo (the mouse free),
    /// as the Move button does.
    Select {
        objects: Vec<WeakObject>,
        add: bool,
        then_move: bool,
    },
    /// Applies the move going on, if one is (the game then goes back to the mode it came from).
    Commit,
    /// Has the side panel list its rows again (a mode's own rows changed).
    RefreshPanel,
}

// SAFETY: weak pointers, only used on the game thread (the mutex just satisfies statics).
unsafe impl Send for Request {}

/// What clicks do in a mode of ours, given by the feature it belongs to ([`set_tool`]). Called on
/// the game thread, with no lock of this module held.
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

/// What a button of the modes' row does, or its key (none by default).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Act {
    /// Goes to a mode of ours, applying the move going on.
    Go(Mode),
    /// Moves the selected bricks: the game's move mode, starting with the gizmo. The mouse stays
    /// free, to go on from the button (with the game's key it's the bricks that follow the mouse).
    Move,
    /// While moving bricks, changes how.
    MoveBy(By),
    /// In Fast Edit, goes to one of its submodes.
    Sub(Submode),
}

/// How bricks are moved: the two submodes of the game's move mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum By {
    Mouse,
    Gizmo,
}

impl By {
    /// `None` if it isn't known.
    fn of(moving: Moving) -> Option<Self> {
        match moving {
            Moving::Freely => Some(By::Mouse),
            Moving::ByGizmo | Moving::Precisely => Some(By::Gizmo),
            Moving::Somehow => None,
        }
    }
}

const ACTS: [(&Keybind, Act); 11] = [
    (&keybinds::MODE_FAST_EDITING, Act::Go(Mode::FastEditing)),
    (&keybinds::MODE_SELECT, Act::Go(Mode::Select)),
    (&keybinds::MODE_MOVE, Act::Move),
    (&keybinds::MODE_ENGINEERING, Act::Go(Mode::Engineering)),
    (&keybinds::MOVE_MOUSE, Act::MoveBy(By::Mouse)),
    (&keybinds::MOVE_GIZMO, Act::MoveBy(By::Gizmo)),
    (&keybinds::SUBMODE_RESIZE, Act::Sub(Submode::Resize)),
    (&keybinds::SUBMODE_MOVE, Act::Sub(Submode::Move)),
    (&keybinds::SUBMODE_BRIDGE, Act::Sub(Submode::Bridge)),
    (&keybinds::SUBMODE_ARRAY, Act::Sub(Submode::Array)),
    (
        &keybinds::SUBMODE_CONSTRAINTS,
        Act::Sub(Submode::Constraints),
    ),
];

/// The button of the modes' row for `ACTS[INDEX]`.
const fn button<const INDEX: usize>() -> BarButton {
    BarButton {
        keybind: ACTS[INDEX].0,
        // During the game's event: done at the editor's next tick.
        handler: || *PRESSED.lock().unwrap_or_else(PoisonError::into_inner) = Some(ACTS[INDEX].1),
        shown: || Now::get().is_some_and(|now| now.shows(ACTS[INDEX].1)),
        available: || Now::get().is_some_and(|now| now.can(ACTS[INDEX].1)),
        active: || Now::get().is_some_and(|now| now.is_on(ACTS[INDEX].1)),
    }
}

pub struct EditorModes;

/// What the modes need of the game (after engine init).
struct Game {
    default_mode: DefaultMode,
    modes: GameModes,
    selector: Selector,
    bricks: Bricks,
    selection: Selection,
    /// `None` (logged): the row only has modes of ours, and they wait for the end of a move.
    moves: Option<MoveActions>,
}

static GAME: OnceLock<Game> = OnceLock::new();
/// [`BRICK_ACTIONS`], as the game names them.
static BRICK_ACTION_NAMES: OnceLock<Vec<FName>> = OnceLock::new();
static TOOLS: Mutex<Vec<(Mode, &'static dyn Tool)>> = Mutex::new(Vec::new());
static STATE: Mutex<State> = Mutex::new(State::new());
/// The mode that's on, as [`State::switch`] has it: asked from anywhere, also while that's used.
static CURRENT: AtomicU8 = AtomicU8::new(Mode::Select as u8);
/// What the button clicked last does, until the editor's next tick.
static PRESSED: Mutex<Option<Act>> = Mutex::new(None);
/// Fast Edit's submode, kept while the game runs.
static SUBMODE: AtomicU8 = AtomicU8::new(Submode::Resize as u8);
/// What features asked for, until the editor's next tick.
static REQUESTS: Mutex<Vec<Request>> = Mutex::new(Vec::new());

struct State {
    /// The editor the rest is about.
    editor: Option<WeakObject>,
    switch: Switch<Mode>,
    /// Its default mode asks us; `Err` if that can't be (logged).
    attached: Result<bool, ()>,
    /// The keys of [`ACTS`] that were held at the last tick.
    held: [bool; ACTS.len()],
    /// What the modes' row last showed.
    row: Option<Look>,
    /// Taps of the Fast Edit mode's key ([`keybinds::FAST_EDIT_MODE`]).
    fast_edit_key: Tap,
    /// The mode a tap of that key went to Fast Edit from: the next tap goes back to it.
    before_fast_edit: Mode,
}

/// What the buttons of the modes' row look like: the same as long as this is.
type Look = [(bool, bool, bool); ACTS.len()];

// SAFETY: a weak pointer, only used on the game thread.
unsafe impl Send for State {}

impl State {
    const fn new() -> Self {
        Self {
            editor: None,
            switch: Switch::new(Mode::Select),
            attached: Ok(false),
            held: [false; ACTS.len()],
            row: None,
            fast_edit_key: Tap::new(),
            before_fast_edit: Mode::Select,
        }
    }
}

/// What's going on in the editor, as the buttons need it.
struct Now {
    editor: *mut UObjectBase,
    game: &'static Game,
    /// The game's default mode is on: no move, pick, or brick being placed.
    idle: bool,
    /// How bricks are being moved, if they are.
    moving: Option<Moving>,
}

impl Now {
    /// `None` without an editor whose default mode asks us. Takes [`STATE`]'s lock. Game thread only.
    fn get() -> Option<Self> {
        let game = GAME.get()?;
        let editor = {
            let state = state();
            if state.attached != Ok(true) {
                return None;
            }
            state.editor.as_ref()?.get_live()?
        };
        // SAFETY: a live editor, on the game thread.
        unsafe {
            Some(Self {
                editor,
                game,
                idle: game.modes.is_editing(editor),
                moving: game.modes.moving(editor),
            })
        }
    }

    /// Whether the row has `act`'s button.
    fn shows(&self, act: Act) -> bool {
        match act {
            Act::Go(mode) => is_offered(mode),
            Act::Move => self.game.moves.is_some(),
            Act::MoveBy(_) => self.game.moves.is_some() && self.moving.is_some(),
            Act::Sub(_) => current() == Mode::FastEditing && self.moving.is_none(),
        }
    }

    /// Whether `act` can be done now.
    fn can(&self, act: Act) -> bool {
        let Some(moves) = &self.game.moves else {
            return self.idle && matches!(act, Act::Go(_) | Act::Sub(_));
        };
        match act {
            Act::Go(_) => self.idle || self.moving.is_some(),
            Act::Sub(_) => self.idle,
            Act::MoveBy(_) => self.moving.is_some(),
            // SAFETY: the live editor, on the game thread.
            Act::Move => {
                self.moving.is_some()
                    || (self.idle && unsafe { moves.toggle.is_enabled(self.editor) })
            }
        }
    }

    /// Whether what `act` is for is on.
    fn is_on(&self, act: Act) -> bool {
        match act {
            Act::Go(mode) => self.moving.is_none() && mode == current(),
            Act::Move => self.moving.is_some(),
            Act::MoveBy(by) => self.moving.and_then(By::of) == Some(by),
            Act::Sub(submode) => submode == self::submode(),
        }
    }

    fn look(&self) -> Look {
        ACTS.map(|(_, act)| (self.shows(act), self.can(act), self.is_on(act)))
    }

    /// Does `act`.
    ///
    /// # Safety
    /// From the editor's tick, holding no lock.
    unsafe fn act(&self, act: Act) {
        if !self.shows(act) || !self.can(act) {
            return;
        }
        if let Act::Go(mode) = act {
            ask(mode);
        }
        if let Act::Sub(submode) = act {
            SUBMODE.store(submode as u8, Ordering::Relaxed);
            log!("Fast Edit submode: {submode:?}");
            return;
        }
        let Some(moves) = &self.game.moves else {
            return;
        };
        let by = self.moving.and_then(By::of);
        // SAFETY: per the contract; the editor is live.
        let ran = unsafe {
            match act {
                // The mode asked for waits until the move is over.
                Act::Go(_) if self.moving.is_some() => moves.commit.run(self.editor),
                Act::Move if self.moving.is_none() => {
                    let started = moves.toggle.run(self.editor);
                    // Right away: the mouse hasn't moved them yet.
                    if self.game.modes.moving(self.editor) == Some(Moving::Freely) {
                        moves.toggle.run(self.editor)
                    } else {
                        started
                    }
                }
                Act::MoveBy(wanted) if by != Some(wanted) => moves.toggle.run(self.editor),
                _ => return,
            }
        };
        // Each time: it's a click, or a key.
        log!("{act:?}, moving {:?} before: {ran:?}", self.moving);
    }
}

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The mode that's on. During a move (or another operation of the game's), the one it interrupted.
pub fn current() -> Mode {
    let current = CURRENT.load(Ordering::Relaxed);
    Mode::ALL
        .into_iter()
        .find(|&mode| mode as u8 == current)
        .unwrap_or(Mode::Select)
}

/// Fast Edit's submode (kept while in other modes).
pub fn submode() -> Submode {
    let submode = SUBMODE.load(Ordering::Relaxed);
    Submode::ALL
        .into_iter()
        .find(|&each| each as u8 == submode)
        .unwrap_or(Submode::Resize)
}

/// Goes to Fast Edit's `submode` (the Fast Edit panel), as its button does.
pub fn set_submode(submode: Submode) {
    if SUBMODE.swap(submode as u8, Ordering::Relaxed) != submode as u8 {
        log!("Fast Edit submode: {submode:?} (panel)");
    }
}

/// Has the side panel list its rows again at the editor's next tick.
pub fn refresh_panel() {
    request(Request::RefreshPanel);
}

/// Asks for `request` at the editor's next tick.
pub fn request(request: Request) {
    REQUESTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(request);
}

/// Whether the mode that's on is about bricks: tools selecting or editing them work only then.
pub fn is_about_bricks() -> bool {
    current().is_about_bricks()
}

/// Asks for `mode` from the editor's next tick, or the end of the move if bricks are being moved.
/// Nothing happens if it can't be on.
pub fn ask(mode: Mode) {
    if is_offered(mode) {
        state().switch.ask(mode);
    }
}

/// Whether `mode` can be on: the feature it's about works.
fn is_offered(mode: Mode) -> bool {
    match mode {
        Mode::Select | Mode::Engineering => true,
        Mode::FastEditing => brick_resize::is_active(),
    }
}

/// Gives the clicks in `mode` to `tool` instead of the game. In the feature's `on_engine_init`, once
/// it has all it needs.
#[expect(
    dead_code,
    reason = "for Engineering, whose clicks won't be about selecting bricks"
)]
pub fn set_tool(mode: Mode, tool: &'static dyn Tool) {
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
        .find(|(its_mode, _)| *its_mode == mode)
        .map(|&(_, tool)| tool)
}

impl Feature for EditorModes {
    fn id(&self) -> &'static str {
        "editor_modes"
    }

    fn on_load(&self) -> LoadResult {
        brick_editor::after_tick(after_tick)?;
        editor_menu::set_mode_row(
            &[button::<0>(), button::<1>(), button::<2>(), button::<3>()],
            &[
                button::<4>(),
                button::<5>(),
                button::<6>(),
                button::<7>(),
                button::<8>(),
                button::<9>(),
                button::<10>(),
            ],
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
        moves: editor_actions::moves()
            .inspect_err(|reason| log!("no Move button: {reason}"))
            .ok(),
        // Last: it can't be tried again.
        default_mode: default_mode::take_over(&AnswerForMode)?,
    };
    let _ = GAME.set(game);
    Ok(())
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
    if state.attached == Ok(false) {
        // SAFETY: per the contract.
        state.attached = match unsafe { game.default_mode.attach(editor) } {
            Ok(Attached::NotYet) => Ok(false),
            Ok(Attached::Now) => {
                log!("a new editor, in {:?}", state.switch.current());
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
    let mut pressed = PRESSED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    for (index, (key, act)) in ACTS.into_iter().enumerate() {
        let held = key.is_held();
        if held && !state.held[index] {
            pressed = Some(act);
        }
        state.held[index] = held;
    }
    let tapped = fast_edit_key(&mut state);
    // What it does can have the bar list its buttons, which asks for the state.
    drop(state);
    // Not during a move: going to another mode would apply it.
    if let Some(act) = tapped
        && Now::get().is_some_and(|now| now.moving.is_none())
    {
        pressed = Some(act);
    }
    if let (Some(act), Some(now)) = (pressed, Now::get()) {
        // SAFETY: per the contract, no lock is held.
        unsafe { now.act(act) };
    }
    let requests = core::mem::take(&mut *REQUESTS.lock().unwrap_or_else(PoisonError::into_inner));
    for request in requests {
        // SAFETY: per the contract, no lock is held.
        unsafe { answer(game, editor, request) };
    }

    // SAFETY: per the contract.
    let mode_object = unsafe { game.modes.default_mode(editor) };
    let (events, mode) = {
        let switch = &mut self::state().switch;
        (switch.tick(mode_object.is_some()), switch.current())
    };
    CURRENT.store(mode as u8, Ordering::Relaxed);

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
    // The bar only asks about its buttons as it lists them.
    let look = Now::get().map(|now| now.look());
    if look != core::mem::replace(&mut self::state().row, look) {
        editor_menu::refresh_bottom_bar();
    }
}

/// Does what a feature asked for (see [`Request`]).
///
/// # Safety
/// `editor` must be the live editor, from its tick. Game thread only, holding no lock.
unsafe fn answer(game: &Game, editor: *mut UObjectBase, request: Request) {
    match request {
        Request::Select {
            objects,
            add,
            then_move,
        } => {
            let objects: Vec<_> = objects.iter().filter_map(WeakObject::get_live).collect();
            // SAFETY: per the contract.
            let Some(mode_object) = (unsafe { game.modes.default_mode(editor) }) else {
                return;
            };
            if !objects.is_empty() || !add {
                // SAFETY: per the contract; the mode object is the editor's default mode, the
                // objects live ones of the editor.
                unsafe { game.selector.select(mode_object, &objects, add) };
            }
            if then_move && let Some(now) = Now::get() {
                // SAFETY: per the contract.
                unsafe { now.act(Act::Move) };
            }
        }
        Request::RefreshPanel => {
            // SAFETY: per the contract.
            unsafe { game.default_mode.refresh(editor) };
        }
        Request::Commit => {
            if let (Some(now), Some(moves)) = (Now::get(), &game.moves)
                && now.moving.is_some()
            {
                // SAFETY: per the contract.
                let ran = unsafe { moves.commit.run(editor) };
                log!("move applied for Fast Edit: {ran:?}");
            }
        }
    }
}

/// Follows the Fast Edit mode's key for a frame: a tap goes to Fast Edit, or back to the mode the
/// last tap left (Select if that's not offered). Only a tap, so that Alt (its default) still works
/// for Alt + Tab, Alt + a drag and the like.
fn fast_edit_key(state: &mut State) -> Option<Act> {
    let interrupted = keyboard::is_mouse_button_down()
        || keyboard::is_middle_button_down()
        || !keyboard::is_game_focused();
    let tapped = state.fast_edit_key.step(
        Instant::now(),
        keybinds::FAST_EDIT_MODE.is_held(),
        interrupted,
    );
    if !tapped {
        return None;
    }
    let now = state.switch.current();
    let to = if now == Mode::FastEditing {
        Some(state.before_fast_edit)
            .filter(|&mode| is_offered(mode) && mode != now)
            .unwrap_or(Mode::Select)
    } else {
        state.before_fast_edit = now;
        Mode::FastEditing
    };
    log!("Fast Edit mode key tapped: to {to:?}");
    Some(Act::Go(to))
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

    fn shows_selection(&self) -> bool {
        // Fast Edit's panel is its own (`brick_resize::panel`).
        is_about_bricks() && current() != Mode::FastEditing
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
