//! The mod's menu in the vehicle editor's top bar, "Editor tweaks", next to the game's File,
//! Modify, Selection and Groups, before the exit buttons. Its entries are keybinds made for it ([`keybinds::menu_keybinds`]),
//! each run by the function a feature gives [`on_click`]; they show like the game's actions, with
//! their key.
//!
//! How (`game::input_help`, `docs/re/editor-menu.md`): after the top bar's Blueprint adds the game's
//! categories (`PopulateDashboard`, hooked), the menu's category ([`keybinds::menu_category`]) is
//! added the same way. Opened, the input help lists the editor's bound actions of the category,
//! which ours has none of: after it updates (`UpdateActions`, hooked) the menu's actions are shown
//! instead, run through the editor's input component (remembered from the editor's tick). That
//! component doesn't know them, so `ExecuteAction` (hooked) answers for them: enabled, and on a
//! click the feature's function runs.
//!
//! An entry given [`on_click_when`] is grey while it isn't available, and while it is it also shows
//! as a button of the editor's bottom bar, added right after the bar's own the same way;
//! [`refresh_bottom_bar`] has the bar list its widgets again when that changes.
//!
//! The bottom bar also has the row of the editor's modes ([`set_mode_row`], for `editor_modes`)
//! above the game's: narrower buttons, the modes from the left and what the current one offers from
//! the right, run the same way. The bar's grid gets more columns for it (`::editor_modes::bar`), and
//! what the game lists is spread over them. With that row the bar isn't at the bottom: it's moved
//! right under the top one (`game::editor_bars`).
//!
//! Entries made for the game's File menu ([`keybinds::file_menu_keybinds`]) go there instead: the
//! stub of the input help's `AddCategoriesAndActions` is hooked, and when it lists the File
//! category, ours are put after the game's Save actions ([`file_position`]). Without the stub they
//! stay in the Editor tweaks menu.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Once, OnceLock, PoisonError};

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::fname::FName;
use editor_modes::bar::{self, Cell};

use super::keybinds::{self, Keybind};
use crate::framework::{hook, timings};
use crate::game::brick_editor;
use crate::game::editor_bars::{self, Bars, Place};
use crate::game::input_help::{
    self, AddActionsFn, ExecuteActionFn, InfoArray, InputHelp, Listed, PopulateFn, UpdateActionsFn,
};
use crate::game::reflection;
use crate::game::weak_object::WeakObject;
use crate::prelude::*;

/// What a click on a menu entry runs. During the click (the input help's event): keep it short,
/// e.g. note a request for the editor's next tick.
pub type Handler = fn();

/// Runs `handler` when `keybind`'s menu entry is clicked. Entries without one aren't shown. Before
/// engine init (in `on_load`).
pub fn on_click(keybind: &'static Keybind, handler: Handler) {
    add_entry(Entry {
        keybind,
        handler,
        available: None,
        button: None,
    });
}

/// [`on_click`] for an entry that only applies at times, as `available` tells: otherwise it's grey,
/// and when it is it also shows in the editor's bottom bar. `available` runs whenever the game asks
/// about the entry, and while the bottom bar lists its widgets: keep it short. Call
/// [`refresh_bottom_bar`] when its answer changes. Before engine init (in `on_load`).
pub fn on_click_when(keybind: &'static Keybind, handler: Handler, available: fn() -> bool) {
    add_entry(Entry {
        keybind,
        handler,
        available: Some(available),
        button: None,
    });
}

/// A button of the modes' row ([`set_mode_row`]).
///
/// Its questions are asked whenever the bar lists its widgets or the game asks about the button, on
/// the game thread: keep them short. Call [`refresh_bottom_bar`] when an answer changes.
pub struct BarButton {
    pub keybind: &'static Keybind,
    /// Run by a click, as for [`on_click`].
    pub handler: Handler,
    /// Whether the row has it.
    pub shown: fn() -> bool,
    /// Whether it can be clicked: grey otherwise.
    pub available: fn() -> bool,
    /// Whether it shows selected: what it's for is on.
    pub active: fn() -> bool,
}

/// Gives the editor's bottom bar a first row of its own: `left` from its left end, `right` up to its
/// right end. Before engine init (in `on_load`), once.
pub fn set_mode_row(left: &[BarButton], right: &[BarButton]) {
    let sides = [(Side::Left, left), (Side::Right, right)];
    for (side, buttons) in sides {
        for button in buttons {
            add_entry(Entry {
                keybind: button.keybind,
                handler: button.handler,
                available: Some(button.available),
                button: Some(Button {
                    side,
                    shown: button.shown,
                    active: button.active,
                }),
            });
        }
    }
}

/// Has the bottom bar of every editor from now on right under the top one, e.g. because the modes'
/// row works. From `on_engine_init`.
pub fn raise_bottom_bar() {
    RAISE.store(true, Ordering::Relaxed);
}

fn add_entry(entry: Entry) {
    ENTRIES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(entry);
}

/// Has the editor's bottom bar list its widgets again, ours among them as they're available now.
/// Game thread only, not while it's listing them.
pub fn refresh_bottom_bar() {
    let bar = BOTTOM_BAR
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|bar| bar.0.get_live());
    if let (Some(game), Some(bar)) = (GAME.get(), bar) {
        // SAFETY: a live dashboard, on the game thread, per the contract not while it populates.
        unsafe { game.update_dashboard(bar) };
    }
}

pub struct EditorMenu;

/// An entry of a menu, or a button of the bottom bar, that something runs.
#[derive(Clone, Copy)]
struct Entry {
    keybind: &'static Keybind,
    handler: Handler,
    /// `None`: always.
    available: Option<fn() -> bool>,
    /// For a button of the modes' row.
    button: Option<Button>,
}

/// What a [`BarButton`] has that a menu entry doesn't.
#[derive(Clone, Copy)]
struct Button {
    side: Side,
    shown: fn() -> bool,
    active: fn() -> bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

impl Entry {
    fn is_available(&self) -> bool {
        self.available.is_none_or(|available| available())
    }
}

static ENTRIES: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
static GAME: OnceLock<InputHelp> = OnceLock::new();
/// The editor's input component, which the menu's actions are shown run through (any input
/// component would do: [`execute_action`] answers for them first).
static EDITOR_INPUT: Mutex<Option<Kept>> = Mutex::new(None);
/// The editor's bottom bar, last seen populating.
static BOTTOM_BAR: Mutex<Option<Kept>> = Mutex::new(None);
/// Whether it goes under the top bar ([`raise_bottom_bar`]), and the last one that did, or that
/// couldn't.
static RAISE: AtomicBool = AtomicBool::new(false);
static RAISED: Mutex<Option<Kept>> = Mutex::new(None);
static BARS: OnceLock<Bars> = OnceLock::new();

/// How wide a button of the modes' row is: an eighth of the bar.
const BUTTON_SHARE: i32 = 8;

/// A weak pointer to an object kept between calls.
struct Kept(WeakObject);

// SAFETY: a weak pointer, only used on the game thread.
unsafe impl Send for Kept {}

static ORIGINAL_POPULATE: OnceLock<PopulateFn> = OnceLock::new();
static ORIGINAL_UPDATE_ACTIONS: OnceLock<UpdateActionsFn> = OnceLock::new();
static ORIGINAL_EXECUTE: OnceLock<ExecuteActionFn> = OnceLock::new();
static ORIGINAL_ADD_ACTIONS: OnceLock<AddActionsFn> = OnceLock::new();
/// The File menu's entries go there (its listing is hooked); else they're in the Editor tweaks menu.
static FILE_HOOKED: AtomicBool = AtomicBool::new(false);
static LOG_FILE: Once = Once::new();

static LOG_ADDED: Once = Once::new();
static LOG_NOT_MOVED: Once = Once::new();
static LOG_SHOWN: Once = Once::new();
static LOG_NO_CATEGORY: Once = Once::new();
static LOG_NO_ACTIONS: Once = Once::new();
static LOG_BAR: Once = Once::new();
static LOG_ROW: Once = Once::new();
static LOG_RAISED: Once = Once::new();

impl Feature for EditorMenu {
    fn id(&self) -> &'static str {
        "editor_menu"
    }

    fn on_load(&self) -> LoadResult {
        brick_editor::after_tick(|editor, _delta| {
            remember_input(editor);
            raise_bar();
        })
    }

    fn on_engine_init(&self) {
        match engine_init() {
            Ok(()) => log!("active: Editor tweaks menu in the editor's top bar"),
            Err(reason) => log!("inactive: {reason}"),
        }
        match editor_bars::find() {
            Ok(bars) => {
                let _ = BARS.set(bars);
            }
            Err(reason) => log!("the editor's bottom bar can't be moved: {reason}"),
        }
    }
}

fn engine_init() -> Result<(), String> {
    let execute = input_help::EXECUTE_ACTION.resolve()?;
    let found = InputHelp::find()?;
    let game = GAME.get_or_init(|| found);
    // SAFETY: each target is the start of the function its detour matches (see
    // `game::input_help`), only called on the game thread.
    unsafe {
        hook::install_typed(
            "UDashboardWidget::PopulateDashboard",
            game.populate,
            populate as PopulateFn,
            &ORIGINAL_POPULATE,
        )?;
        hook::install_typed(
            "UInputHelpWidget::UpdateActions",
            game.update_actions,
            update_actions as UpdateActionsFn,
            &ORIGINAL_UPDATE_ACTIONS,
        )?;
        hook::install_typed(
            input_help::EXECUTE_ACTION.name,
            execute,
            execute_action as ExecuteActionFn,
            &ORIGINAL_EXECUTE,
        )?;
        let file_hooked = game.add_actions_stub.clone().and_then(|stub| {
            hook::install_typed(
                "UInputHelpWidget::AddCategoriesAndActions",
                stub,
                add_actions as AddActionsFn,
                &ORIGINAL_ADD_ACTIONS,
            )
        });
        match file_hooked {
            Ok(()) => FILE_HOOKED.store(true, Ordering::Relaxed),
            Err(reason) => log!("File menu entries go in the Editor tweaks menu: {reason}"),
        }
    }
    Ok(())
}

/// The menu's actions that something runs, in the menu's order (with the File menu's when that
/// isn't hooked).
fn menu_actions() -> Vec<FName> {
    let file_hooked = FILE_HOOKED.load(Ordering::Relaxed);
    let file = keybinds::file_menu_keybinds().filter(|_| !file_hooked);
    handled_actions(keybinds::menu_keybinds().chain(file))
}

/// The File menu's actions that something runs, in their order, if it's hooked.
fn file_actions() -> Vec<FName> {
    if !FILE_HOOKED.load(Ordering::Relaxed) {
        return Vec::new();
    }
    handled_actions(keybinds::file_menu_keybinds())
}

/// The actions of `keybinds` that something runs.
fn handled_actions(keybinds: impl Iterator<Item = &'static Keybind>) -> Vec<FName> {
    let entries = ENTRIES.lock().unwrap_or_else(PoisonError::into_inner);
    keybinds
        .filter(|keybind| {
            entries
                .iter()
                .any(|entry| core::ptr::eq(entry.keybind, *keybind))
        })
        .filter_map(Keybind::action)
        .collect()
}

/// `name`'s menu entry, if it's one.
fn entry_of(name: &FName) -> Option<Entry> {
    let entries = ENTRIES.lock().unwrap_or_else(PoisonError::into_inner);
    entries
        .iter()
        .find(|entry| {
            entry
                .keybind
                .action()
                .is_some_and(|action| same(&action, name))
        })
        .copied()
}

/// How many of the bottom bar's columns an entry takes: as many as each of the game's buttons.
const BAR_ENTRY_SPAN: i32 = 1;

/// The actions of the menu entries shown in the bottom bar now.
fn bottom_bar_actions() -> Vec<FName> {
    entries_of(|entry| entry.button.is_none() && entry.available.is_some())
        .iter()
        .filter(|entry| entry.is_available())
        .filter_map(|entry| entry.keybind.action())
        .collect()
}

/// The modes' row as it is now: its buttons' actions, the left ones first, and how many those are.
fn mode_row() -> (Vec<FName>, usize) {
    let shown: Vec<_> = entries_of(|entry| entry.button.is_some())
        .into_iter()
        .filter_map(|entry| Some((entry.button?, entry.keybind.action()?)))
        .filter(|(button, _)| (button.shown)())
        .collect();
    let left = shown
        .iter()
        .filter(|(button, _)| button.side == Side::Left)
        .count();
    (shown.into_iter().map(|(_, action)| action).collect(), left)
}

/// The entries `wanted`, copied out: what they ask may need the lock.
fn entries_of(wanted: fn(&Entry) -> bool) -> Vec<Entry> {
    ENTRIES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|entry| wanted(entry))
        .copied()
        .collect()
}

/// The editor's input component, if it ticked already.
fn live_input() -> Option<*mut UObjectBase> {
    EDITOR_INPUT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|input| input.0.get_live())
}

/// The bottom bar lists its widgets: the modes' row, the game's own with `original`, then the menu
/// entries available now.
///
/// # Safety
/// `dashboard` must be the live bottom bar, populating. Game thread only.
unsafe fn populate_bottom_bar(
    game: &InputHelp,
    dashboard: *mut UObjectBase,
    original: impl FnOnce(),
) {
    // SAFETY: per the contract.
    *BOTTOM_BAR.lock().unwrap_or_else(PoisonError::into_inner) =
        Some(Kept(unsafe { WeakObject::new(dashboard) }));
    // SAFETY: per the contract, before anything is listed.
    let widened = unsafe { add_mode_row(game, dashboard) };
    original();
    // SAFETY: per the contract, after the game's widgets.
    unsafe { add_available_entries(game, dashboard) };
    let Some(Widened { row, times }) = widened else {
        return;
    };
    // The last row's blank cell, which the bar would add itself after this, has to be widened too.
    // SAFETY: per the contract.
    let spread = unsafe {
        game.end_row(dashboard, false)
            .and_then(|()| game.widen_columns(dashboard, &row, times))
    };
    if let Err(reason) = spread {
        static LOG: Once = Once::new();
        LOG.call_once(|| log!("the game's buttons under the modes are too narrow: {reason}"));
    }
}

/// The bar has the modes' row: what's listed after `row` needs `times` more columns.
struct Widened {
    row: Listed,
    times: i32,
}

/// Adds the modes' row to the bottom bar, if it shows now. The game's widgets go on the rows below,
/// counted in its own columns.
///
/// # Safety
/// `dashboard` must be the live bottom bar, populating, with nothing listed yet. Game thread only.
unsafe fn add_mode_row(game: &InputHelp, dashboard: *mut UObjectBase) -> Option<Widened> {
    let (actions, left) = mode_row();
    let input = live_input().filter(|_| !actions.is_empty())?;
    // SAFETY: per the contract; the component is alive, the names are an input table's rows'.
    let added = unsafe {
        (|| {
            let columns = game.columns(dashboard)?;
            let times = bar::finer(columns, BUTTON_SHARE);
            let cells = bar::row(columns * times, BUTTON_SHARE, left, actions.len() - left);
            game.set_columns(dashboard, columns * times)?;
            let row = cells.iter().try_for_each(|&(cell, span)| match cell {
                Cell::Button(index) => game.add_bar_action(dashboard, input, actions[index], span),
                Cell::Blank => game.add_blank(dashboard, span),
            });
            // Even with a button missing: what follows is counted in the game's columns.
            let ended = game.end_row(dashboard, true);
            game.set_columns(dashboard, columns)?;
            let widened = Widened {
                row: game.listed(dashboard)?,
                times,
            };
            Ok::<_, String>((widened, row.and(ended)))
        })()
    };
    let (widened, row) = match added {
        Ok((widened, row)) => (Some(widened), row),
        Err(reason) => (None, Err(reason)),
    };
    LOG_ROW.call_once(|| match row {
        Ok(()) => log!("the modes' row added to the editor's bar, {left} from the left"),
        Err(reason) => log!("the modes' row isn't complete: {reason}"),
    });
    widened
}

/// Adds the menu entries available now to the bottom bar, right after the game's last button.
///
/// # Safety
/// `bar` must be the live bottom bar, populating. Game thread only.
unsafe fn add_available_entries(game: &InputHelp, bar: *mut UObjectBase) {
    let actions = bottom_bar_actions();
    let Some(input) = live_input().filter(|_| !actions.is_empty()) else {
        return;
    };
    // SAFETY: per the contract.
    if let Err(reason) = unsafe { game.reopen_row(bar) } {
        static LOG: Once = Once::new();
        LOG.call_once(|| log!("the bottom bar's entries go on a row of their own: {reason}"));
    }
    for action in actions {
        // SAFETY: per the contract; the component is alive, the name is a table's row's.
        match unsafe { game.add_bar_action(bar, input, action, BAR_ENTRY_SPAN) } {
            Ok(()) => LOG_BAR.call_once(|| log!("an entry added to the editor's bottom bar")),
            Err(reason) => LOG_BAR.call_once(|| log!("bottom bar entry not added: {reason}")),
        }
    }
}

fn same(a: &FName, b: &FName) -> bool {
    a.comparison_index == b.comparison_index && a.number == b.number
}

/// Moves the bottom bar under the top one ([`raise_bottom_bar`]), if it's a new one. Between frames
/// of its widgets: from the editor's tick.
fn raise_bar() {
    let Some(bars) = BARS.get().filter(|_| RAISE.load(Ordering::Relaxed)) else {
        return;
    };
    let live = |kept: &Mutex<Option<Kept>>| {
        kept.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|kept| kept.0.get_live())
    };
    let Some(bar) = live(&BOTTOM_BAR).filter(|&bar| live(&RAISED) != Some(bar)) else {
        return;
    };
    // SAFETY: the live bar, on the game thread; nothing lists or makes its widgets in the editor's
    // tick.
    let place = unsafe { bars.move_up(bar) };
    if place == Ok(Place::NotYet) {
        return;
    }
    // SAFETY: as above.
    *RAISED.lock().unwrap_or_else(PoisonError::into_inner) =
        Some(Kept(unsafe { WeakObject::new(bar) }));
    LOG_RAISED.call_once(|| match place {
        Ok(_) => log!("the editor's bottom bar moved under the top one"),
        Err(reason) => log!("the editor's bottom bar left where it is: {reason}"),
    });
}

/// A dashboard adds its widgets: after the top bar's, the menu; around the bottom bar's, ours.
unsafe extern "C" fn populate(dashboard: *mut UObjectBase) {
    let _span = timings::span("editor_menu::populate");
    let Some(original) = ORIGINAL_POPULATE.get() else {
        return;
    };
    let original = || {
        // SAFETY: forwards the caller's argument.
        timings::game("UDashboardWidget::PopulateDashboard", || unsafe {
            original(dashboard)
        });
    };
    let Some(game) = GAME.get() else {
        original();
        return;
    };
    // SAFETY: the live dashboard populating, on the game thread.
    if unsafe { game.is_bottom_bar(dashboard) } {
        // SAFETY: as above.
        unsafe { populate_bottom_bar(game, dashboard, original) };
        return;
    }
    original();
    let Some(menu) = keybinds::menu_category() else {
        LOG_NO_CATEGORY.call_once(|| log!("menu not added: its category isn't made yet"));
        return;
    };
    if menu_actions().is_empty() {
        LOG_NO_ACTIONS.call_once(|| log!("menu not added: no entry has a handler"));
        return;
    }
    // SAFETY: the live dashboard populating, on the game thread; the category lives for the whole
    // game.
    unsafe {
        if !game.is_top_bar(dashboard) {
            return;
        }
        if let Err(reason) = game.add_category(dashboard, menu) {
            LOG_ADDED.call_once(|| log!("menu not added: {reason}"));
            return;
        }
        LOG_ADDED.call_once(|| log!("menu added to the editor's top bar"));
        if let Err(reason) = game.move_before_actions(dashboard) {
            LOG_NOT_MOVED.call_once(|| log!("menu left after the exit buttons: {reason}"));
        }
    }
}

/// The editor ticked: remembers its input component, if it's a new one, and has the bottom bar,
/// listed before that, get the modes' row.
fn remember_input(editor: *mut UObjectBase) {
    let Some(game) = GAME.get() else {
        return;
    };
    // SAFETY: the ticking editor, on the game thread.
    let Some(input) = (unsafe { game.editor_input(editor) }) else {
        return;
    };
    let mut remembered = EDITOR_INPUT.lock().unwrap_or_else(PoisonError::into_inner);
    if remembered
        .as_ref()
        .is_some_and(|known| known.0.is(input) && known.0.get_live().is_some())
    {
        return;
    }
    // SAFETY: the editor's live component.
    *remembered = Some(Kept(unsafe { WeakObject::new(input) }));
    drop(remembered);
    if !mode_row().0.is_empty() {
        refresh_bottom_bar();
    }
}

/// The input help lists its actions (each frame, from its tick; the game's code only lists them
/// again when the input stack changed): for the menu, ours, whenever the game's listed its own
/// (none) in their place.
unsafe extern "C" fn update_actions(help: *mut UObjectBase, force: bool) {
    let _span = timings::span("editor_menu::update_actions");
    let Some(original) = ORIGINAL_UPDATE_ACTIONS.get() else {
        return;
    };
    // SAFETY: forwards the caller's arguments.
    unsafe { timings::game("UInputHelpWidget::UpdateActions", || original(help, force)) };
    let (Some(game), Some(menu)) = (GAME.get(), keybinds::menu_category()) else {
        return;
    };
    // SAFETY: the live input help, on the game thread.
    if unsafe { game.shown_category(help) } != Some(menu) {
        return;
    }
    let actions = menu_actions();
    // SAFETY: as above.
    let shown = unsafe { game.shown_action_count(help) };
    if shown == Some(actions.len() as i32) {
        // Ours still.
        return;
    }
    let input = EDITOR_INPUT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|input| input.0.get_live());
    let Some(input) = input else {
        LOG_SHOWN.call_once(|| log!("menu opened without the editor's input component"));
        return;
    };
    // SAFETY: as above; the component is alive, the names are the tables' rows'.
    match unsafe { game.show_actions(help, input, &actions) } {
        Ok(()) => LOG_SHOWN.call_once(|| log!("menu opened: {} entries", actions.len())),
        Err(reason) => LOG_SHOWN.call_once(|| log!("menu entries not shown: {reason}")),
    }
}

/// Where the File menu's entries go among the game's `actions` there: after its last Save action
/// (Save, Save as), else in the middle.
fn file_position(actions: &[String]) -> usize {
    actions
        .iter()
        .rposition(|name| name.to_ascii_lowercase().contains("save"))
        .map_or(actions.len() / 2, |last| last + 1)
}

/// The input help lists a category's actions: in the File category, ours are put among the game's.
unsafe extern "C" fn add_actions(
    help: *mut UObjectBase,
    categories: *const u8,
    actions: *const u8,
) {
    let _span = timings::span("editor_menu::add_actions");
    let Some(original) = ORIGINAL_ADD_ACTIONS.get() else {
        return;
    };
    // SAFETY: the caller's live help and arrays, on the game thread.
    let mut ours = unsafe { file_listing(help, actions) };
    let actions = ours.as_mut().map_or(actions, InfoArray::as_array);
    // SAFETY: forwards the caller's arguments, or its info array with ours added (alive until the
    // call returns; the stub only copies it).
    unsafe {
        timings::game("UInputHelpWidget::AddCategoriesAndActions", || {
            original(help, categories, actions)
        })
    };
}

/// The File category's actions with ours added, if `help` lists it.
///
/// # Safety
/// `help` must be a live input help, `actions` its live info array. Game thread only.
unsafe fn file_listing(help: *mut UObjectBase, actions: *const u8) -> Option<InfoArray> {
    let game = GAME.get()?;
    // SAFETY: per the contract.
    if !unsafe { game.shows_file(help) } {
        return None;
    }
    let ours = file_actions();
    if ours.is_empty() {
        return None;
    }
    let input = EDITOR_INPUT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|input| input.0.get_live())?;
    // SAFETY: per the contract; names of the live name pool.
    let names: Vec<String> = unsafe { game.action_names(actions) }
        .iter()
        .map(|name| unsafe { reflection::name_text(name) })
        .collect();
    let at = file_position(&names);
    LOG_FILE.call_once(|| {
        log!(
            "File menu: {} entries of ours after {at} of the game's ({})",
            ours.len(),
            names.join(", ")
        )
    });
    // SAFETY: per the contract; the component is alive.
    Some(unsafe { game.insert_actions(actions, at, input, &ours) })
}

/// An action widget runs or asks about its action: the menu's are enabled while available, and run
/// their handler.
unsafe extern "C" fn execute_action(
    component: *mut UObjectBase,
    result: *mut u8,
    name: *const FName,
    params: *const u8,
) -> *mut u8 {
    let _span = timings::span("editor_menu::execute_action");
    let Some(original) = ORIGINAL_EXECUTE.get() else {
        return result;
    };
    // SAFETY: forwards the caller's arguments: it writes the result (`State` 2 for ours, which no
    // component binds).
    let returned = unsafe {
        timings::game(input_help::EXECUTE_ACTION.name, || {
            original(component, result, name, params)
        })
    };
    let Some(game) = GAME.get() else {
        return returned;
    };
    // SAFETY: the caller's name and parameters, valid for the call.
    let (entry, run) = unsafe { (entry_of(&*name), game.params(params)) };
    if let Some(entry) = entry.filter(Entry::is_available) {
        let active = entry.button.is_some_and(|button| (button.active)());
        // SAFETY: the result the original just made.
        unsafe { game.enable(returned, active) };
        // A click: not a held widget's run each frame.
        if run.real && !run.secondary && run.axis == 0.0 {
            // Each time: clicks are rare, and a click must run its entry once.
            log!("menu entry clicked");
            (entry.handler)();
        }
    }
    returned
}
