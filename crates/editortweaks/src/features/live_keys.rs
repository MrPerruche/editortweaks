//! Tells `et.py keys` what every key does right now: a window drawing the keyboard with what's bound
//! to each key, the game's actions and the mod's, live ones apart from those that do nothing at the
//! moment. A tool to choose keys by, for whoever works on the mod.
//!
//! The window makes the [shared memory](SharedMemory) called [`NAME`]; every second, this looks for
//! it. While it's there and the window is alive, [`INTERVAL_MS`] apart, this writes to it, as JSON:
//!
//! - what's bound: every row of the input tables with its keys ([`PlayerInputs::bindings`]), and
//!   which of the input components that get keys now ([`PlayerInputs::stack`]) have a function for it
//!   (`Action_<row>` or `Axis_<row>`, how the game binds them). Put together again when the
//!   components change, and every [`LISTING_LASTS`];
//! - whether each does something now: for the game's, what the component answers when asked as the
//!   game's buttons ask ([`ActionTest`]); for the mod's, [`CONDITIONS`].
//!
//! What a key does with Control, Shift or Alt held is the window's to work out. Without the window,
//! all this does is fail to open the memory once per second.

use core::fmt::Write as _;
use core::sync::atomic::Ordering;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Once, OnceLock};
use std::time::{Duration, Instant};

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::fname::FName;

use super::keybinds::{self, Keybind};
use super::{
    brick_resize, click_swap, drag_select, editor_modes, gun_preview, ortho_view, slider_drag,
};
use crate::framework::timings;
use crate::game::editor_actions::ActionTest;
use crate::game::editor_mode::{self, EditorModes, Moving};
use crate::game::input_help;
use crate::game::kismet::{self, Texts};
use crate::game::player_input::{self, Binding, PlayerInputs, ViewTargets};
use crate::game::reflection;
use crate::game::weak_object::WeakObject;
use crate::platform::keyboard;
use crate::platform::shared_memory::SharedMemory;
use crate::platform::timer::ThreadTimer;
use crate::prelude::*;

/// The shared memory's name, its size, and where its parts are: marks the window wrote when it made
/// the memory, a number it changes while it's alive, one this makes odd while it writes, how many
/// bytes of JSON there are, then the JSON. All the same in `tools/etlib/keys_window.py`.
const NAME: &str = "EditorTweaksKeys";
const SIZE: usize = 1 << 19;
const MARK_AT: usize = 0;
const MARK: u32 = 0x4B45_5901;
const ALIVE_AT: usize = 4;
const SEQUENCE_AT: usize = 8;
const LENGTH_AT: usize = 12;
const JSON_AT: usize = 16;

/// How often the keys are looked at while the window is there (milliseconds).
const INTERVAL_MS: u32 = 100;
/// How long between looks for the window, and after how long without a sign of life it's gone.
const LOOK_EVERY: Duration = Duration::from_secs(1);
const GONE_AFTER: Duration = Duration::from_secs(3);
/// How long what's bound is taken to stay so: rebinding a key shows this late.
const LISTING_LASTS: Duration = Duration::from_secs(2);

/// What a key does now, as the window is told: something, nothing (its action is greyed out),
/// nothing (hidden, or it can't be told apart from not bound), or nothing here (outside of the
/// editor, for the mod's). The first three are `EBrActionState`'s.
const LIVE: u8 = 0;
const NOT_NOW: u8 = 2;
const NOT_HERE: u8 = 3;

pub struct LiveKeys;

static GAME: OnceLock<Game> = OnceLock::new();
/// The start of `ExecuteAction`, looked up before it's hooked.
static EXECUTE: OnceLock<usize> = OnceLock::new();

thread_local! {
    /// The game thread's.
    static LINK: RefCell<Link> = const { RefCell::new(Link::new()) };
}

struct Game {
    players: PlayerInputs,
    view_targets: ViewTargets,
    modes: EditorModes,
    test: ActionTest,
    texts: Texts,
}

impl Feature for LiveKeys {
    fn id(&self) -> &'static str {
        "live_keys"
    }

    fn on_load(&self) -> LoadResult {
        let _ = EXECUTE.set(input_help::EXECUTE_ACTION.resolve()? as usize);
        Ok(())
    }

    fn on_engine_init(&self) {
        let started = find().and_then(|game| {
            let _ = GAME.set(game);
            ThreadTimer::start(INTERVAL_MS, tick).ok_or("Windows gives no timer".into())
        });
        match started {
            Ok(timer) => {
                // It runs for the whole game.
                core::mem::forget(timer);
                log!("active: the keys' state for et.py keys, once it's open");
            }
            Err(reason) => log!("inactive: {reason}"),
        }
    }
}

fn find() -> Result<Game, String> {
    let execute = *EXECUTE.get().ok_or("not loaded")? as *const u8;
    Ok(Game {
        players: player_input::find()?,
        view_targets: player_input::view_targets()?,
        modes: editor_mode::find()?,
        test: ActionTest::find(execute)?,
        texts: kismet::texts()?,
    })
}

/// The window's memory, and what was told last.
struct Link {
    memory: Option<SharedMemory>,
    /// When the window was last looked for.
    looked: Option<Instant>,
    /// The window's number that says it's alive, and when it last changed.
    alive: u32,
    changed: Option<Instant>,
    listing: Option<Listing>,
}

impl Link {
    const fn new() -> Self {
        Self {
            memory: None,
            looked: None,
            alive: 0,
            changed: None,
            listing: None,
        }
    }

    /// Whether the window is there and alive, looking for it once in a while.
    fn is_open(&mut self) -> bool {
        let now = Instant::now();
        let Some(memory) = &self.memory else {
            if self.looked.is_some_and(|at| now - at < LOOK_EVERY) {
                return false;
            }
            self.looked = Some(now);
            self.memory = SharedMemory::open(NAME, SIZE)
                .filter(|memory| memory.number(MARK_AT).load(Ordering::Acquire) == MARK);
            self.changed = None;
            if self.memory.is_some() {
                log!("et.py keys is open");
            }
            return false;
        };
        let alive = memory.number(ALIVE_AT).load(Ordering::Acquire);
        if self.changed.is_none() || alive != self.alive {
            self.alive = alive;
            self.changed = Some(now);
        } else if self.changed.is_some_and(|at| now - at > GONE_AFTER) {
            log!("et.py keys is gone");
            self.memory = None;
            self.listing = None;
            return false;
        }
        true
    }

    /// Tells the window `json`.
    fn tell(&self, json: &str) {
        let Some(memory) = &self.memory else { return };
        let sequence = memory.number(SEQUENCE_AT);
        let before = sequence.load(Ordering::Relaxed) & !1;
        // Odd while it's written: the window reads again.
        sequence.store(before + 1, Ordering::SeqCst);
        let fits = memory.write(JSON_AT, json.as_bytes());
        let length = if fits { json.len() as u32 } else { 0 };
        memory.number(LENGTH_AT).store(length, Ordering::SeqCst);
        sequence.store(before.wrapping_add(2), Ordering::SeqCst);
        if !fits {
            static LOG_TOO_LONG: Once = Once::new();
            LOG_TOO_LONG.call_once(|| log!("too much to tell et.py keys: {} bytes", json.len()));
        }
    }
}

/// What's bound, put together once in a while.
struct Listing {
    made: Instant,
    /// The components that got keys then, the first to get them first.
    stack: Vec<WeakObject>,
    /// The JSON object telling what's bound, without its end: what's live is added to it.
    json: String,
    /// What to ask, in the order the window expects the answers.
    questions: Vec<Question>,
}

enum Question {
    /// What the component `component` of the stack would do with the game's action `name`.
    Game {
        name: FName,
        component: usize,
    },
    Mod(&'static Keybind),
}

fn tick() {
    let Some(game) = GAME.get() else { return };
    LINK.with(|link| {
        // Borrowed: the game handles messages while it answers. Nothing to do then.
        let Ok(mut link) = link.try_borrow_mut() else {
            return;
        };
        if !link.is_open() {
            return;
        }
        let _span = timings::span("live_keys::tick");
        // SAFETY: timers run on the thread that started them, the game thread, between frames: what
        // the player's input lists is as alive as the checks in `look` tell.
        match unsafe { look(game, &mut link.listing) } {
            Ok(json) => link.tell(&json),
            Err(reason) => {
                static LOG_FAILED: Once = Once::new();
                LOG_FAILED.call_once(|| log!("nothing to tell et.py keys for now: {reason}"));
                link.tell("{}");
            }
        }
    });
}

/// What every key does now, as JSON. `listing` is what was bound when it was last put together.
///
/// # Safety
/// Game thread only, outside of the player's input handling.
unsafe fn look(game: &Game, listing: &mut Option<Listing>) -> Result<String, String> {
    // SAFETY: per the contract; components on their way out are left out (an actor destroyed since
    // the last frame), and so are those that aren't the game's own (which have no actions).
    unsafe {
        let input = game.players.local().ok_or("no player yet")?;
        let base = reflection::find_class("BaseInputComponent")
            .ok_or("class BaseInputComponent not found")?;
        let mut blocked = false;
        let mut stack = game.players.stack(input)?;
        // The first to get keys first, down to one that keeps them from the rest.
        stack.reverse();
        stack.retain(|&component| {
            if blocked || component.is_null() || WeakObject::new(component).get_live().is_none() {
                return false;
            }
            blocked = game.players.blocks(component);
            reflection::is_a(component, base.cast())
        });

        let current = listing.take().filter(|listing| {
            listing.made.elapsed() < LISTING_LASTS
                && listing.stack.len() == stack.len()
                && listing
                    .stack
                    .iter()
                    .zip(&stack)
                    .all(|(listed, &now)| listed.is(now))
        });
        let current = match current {
            Some(current) => current,
            None => list(game, input, &stack)?,
        };

        let editor_input = stack
            .iter()
            .copied()
            .find_map(|component| Some((component, game.modes.editor_of(component)?)))
            .filter(|_| game.view_targets.in_editor(input));
        let now = Now {
            moving: editor_input.and_then(|(_, editor)| game.modes.moving(editor)),
        };
        let answers: String = current
            .questions
            .iter()
            .map(|question| {
                let state = match question {
                    Question::Game { name, component } => {
                        game.test.state(stack[*component], *name).1
                    }
                    Question::Mod(keybind) => match editor_input {
                        None => NOT_HERE,
                        Some((component, _)) if does_something(game, keybind, component, &now) => {
                            LIVE
                        }
                        Some(_) => NOT_NOW,
                    },
                };
                char::from(b'0' + state.min(9))
            })
            .collect();

        let mut json = current.json.clone();
        json += ",\"live\":";
        quote(&mut json, &answers);
        json += ",\"where\":";
        quote(&mut json, &place(editor_input.is_some(), &now));
        json.push('}');
        *listing = Some(current);
        Ok(json)
    }
}

/// Puts together what's bound: the input tables' rows that have a key.
///
/// # Safety
/// `input` must be the local player's input, `stack` live input components. Game thread only.
unsafe fn list(
    game: &Game,
    input: *mut UObjectBase,
    stack: &[*mut UObjectBase],
) -> Result<Listing, String> {
    let (tables, manager) = keybinds::input_tables().ok_or("the input tables aren't in yet")?;
    // SAFETY: per the contract; the manager is the live asset manager. A binding's name is only
    // compared with the rows', its key's only read if it's a row's.
    let (rows, bindings) = unsafe {
        (
            tables.rows(manager, &game.texts)?,
            game.players.bindings(input),
        )
    };
    let mut keys: HashMap<(u32, u32), Vec<Binding>> = HashMap::new();
    for binding in bindings {
        keys.entry(id(binding.name)).or_default().push(binding);
    }
    // What each component has a function for, by its class.
    let handled: Vec<Vec<String>> = stack
        .iter()
        .map(|&component| {
            // SAFETY: per the contract; a live object's class.
            unsafe {
                reflection::function_names(reflection::class_of(component.cast()))
                    .map(full_name)
                    .filter_map(|name| {
                        ["Action_", "Axis_"]
                            .iter()
                            .find_map(|start| name.strip_prefix(start))
                            .map(str::to_owned)
                    })
                    .collect()
            }
        })
        .collect();

    let mut json = String::from("{\"layout\":");
    let _ = write!(json, "{}", keyboard::layout());
    json += ",\"stack\":[";
    for (index, &component) in stack.iter().enumerate() {
        if index > 0 {
            json.push(',');
        }
        // SAFETY: per the contract.
        let class = unsafe { reflection::struct_name(reflection::class_of(component.cast())) };
        quote(&mut json, &class.to_string());
    }
    json += "],\"actions\":[";
    let mut questions = Vec::new();
    let mut first = true;
    for row in &rows {
        let Some(bound) = keys.get(&id(row.name)) else {
            continue;
        };
        if !core::mem::take(&mut first) {
            json.push(',');
        }
        let name = full_name(row.name);
        json += "{\"name\":";
        quote(&mut json, &name);
        json += ",\"label\":";
        quote(&mut json, &row.label);
        json += ",\"in\":";
        quote(&mut json, &row.categories.join(" > "));
        let _ = write!(json, ",\"hidden\":{}", row.hidden);
        let ours = keybinds::all().find(|keybind| {
            keybind
                .action()
                .is_some_and(|action| id(action) == id(row.name))
        });
        if let Some(keybind) = ours {
            questions.push(Question::Mod(keybind));
            json += ",\"when\":";
            quote(
                &mut json,
                condition(keybind).map_or("", |condition| condition.when),
            );
        } else {
            json += ",\"asked\":[";
            let asked = (0..stack.len()).filter(|&index| handled[index].contains(&name));
            for (place, component) in asked.enumerate() {
                if place > 0 {
                    json.push(',');
                }
                let _ = write!(json, "{component}");
                questions.push(Question::Game {
                    name: row.name,
                    component,
                });
            }
            json.push(']');
        }
        json += ",\"keys\":[";
        for (index, binding) in bound.iter().enumerate() {
            if index > 0 {
                json.push(',');
            }
            key(&mut json, binding);
        }
        json += "]}";
    }
    json.push(']');
    Ok(Listing {
        made: Instant::now(),
        // SAFETY: per the contract.
        stack: stack
            .iter()
            .map(|&component| unsafe { WeakObject::new(component) })
            .collect(),
        json,
        questions,
    })
}

/// Adds a key bound to something to `json`: its name, its virtual key (0: none), the modifier keys it
/// needs (1 Shift, 2 Control, 4 Alt, 8 Windows), and for an axis what it adds to it.
fn key(json: &mut String, binding: &Binding) {
    let chord = &binding.chord;
    let name = chord.key.to_string();
    // The button to press, with the mouse buttons swapped.
    let pressed = click_swap::pressed_for(&name);
    json.push('[');
    quote(json, pressed);
    let modifiers = u8::from(chord.shift)
        | u8::from(chord.ctrl) << 1
        | u8::from(chord.alt) << 2
        | u8::from(chord.cmd) << 3;
    let _ = write!(
        json,
        ",{},{modifiers}",
        keyboard::virtual_key(pressed).unwrap_or(0)
    );
    // Not a number: not JSON.
    if let Some(scale) = binding.scale.filter(|scale| scale.is_finite()) {
        let _ = write!(json, ",{scale}");
    }
    json.push(']');
}

/// Adds `text` to `json` as a string.
fn quote(json: &mut String, text: &str) {
    json.push('"');
    for letter in text.chars() {
        match letter {
            '"' | '\\' => {
                json.push('\\');
                json.push(letter);
            }
            letter if letter < ' ' => {
                let _ = write!(json, "\\u{:04x}", u32::from(letter));
            }
            letter => json.push(letter),
        }
    }
    json.push('"');
}

/// `name` with its number ("Slot_1": the engine keeps them apart).
fn full_name(name: FName) -> String {
    match name.number {
        0 => name.to_string(),
        number => format!("{name}_{}", number - 1),
    }
}

fn id(name: FName) -> (u32, u32) {
    (name.comparison_index, name.number)
}

/// What the editor is doing, looked up once for every key of the mod.
struct Now {
    moving: Option<Moving>,
}

impl Now {
    fn gizmo(&self) -> bool {
        matches!(self.moving, Some(Moving::ByGizmo | Moving::Precisely))
    }
}

/// Where the player is, for people.
fn place(in_editor: bool, now: &Now) -> String {
    if !in_editor {
        return "Not in the editor".into();
    }
    let mut place = match now.moving {
        Some(Moving::ByGizmo | Moving::Precisely) => "Editor, moving bricks by the gizmo".into(),
        Some(_) => "Editor, moving bricks with the mouse".into(),
        None => format!("Editor, {:?} mode", editor_modes::current()),
    };
    for (on, name) in [
        (brick_resize::is_fast_editing(), "fast editing"),
        (ortho_view::pivot_depth().is_some(), "orthographic view"),
        (drag_select::dragging(), "drawing a selection box"),
        (slider_drag::is_dragging(), "dragging a slider"),
    ] {
        if on {
            place += ", ";
            place += name;
        }
    }
    place
}

/// When a key of the mod does something in the editor, if not always.
struct Condition {
    keybind: &'static Keybind,
    /// For people: "while fast editing".
    when: &'static str,
    holds: fn(&Now) -> bool,
}

/// Those of the keys that don't do something all the time. Buttons of the editor's aren't here: the
/// game asks whether they do (`editor_menu`), so does this.
static CONDITIONS: &[Condition] = &[
    Condition {
        keybind: &keybinds::RESIZE_BRICKS,
        when: "in the modes about bricks",
        holds: |_| editor_modes::is_about_bricks(),
    },
    Condition {
        keybind: &keybinds::MODEL_EDITING,
        when: "while fast editing",
        holds: |_| brick_resize::is_fast_editing(),
    },
    Condition {
        keybind: &keybinds::SNAP_RESIZE,
        when: "while fast editing",
        holds: |_| brick_resize::is_fast_editing(),
    },
    Condition {
        keybind: &keybinds::NEXT_ORIENTATION,
        when: "while fast editing moved bricks",
        holds: |now| brick_resize::is_fast_editing() && now.moving.is_some(),
    },
    Condition {
        keybind: &keybinds::NEXT_SPINNER_VARIANT,
        when: "while fast editing, over a spinner",
        holds: |now| brick_resize::is_fast_editing() && now.moving.is_none(),
    },
    Condition {
        keybind: &keybinds::NEXT_SPINNER_SHAPE,
        when: "while fast editing, over a spinner",
        holds: |now| brick_resize::is_fast_editing() && now.moving.is_none(),
    },
    Condition {
        keybind: &keybinds::LINE_POINT,
        when: "while fast editing moved bricks with the gizmo showing",
        holds: |now| brick_resize::is_fast_editing() && now.gizmo(),
    },
    Condition {
        keybind: &keybinds::SLIDE_ALONG_LINE,
        when: "while fast editing moved bricks with the gizmo showing",
        holds: |now| brick_resize::is_fast_editing() && now.gizmo(),
    },
    Condition {
        keybind: &keybinds::CLEAR_LINE,
        when: "while moving bricks",
        holds: |now| now.moving.is_some(),
    },
    Condition {
        keybind: &keybinds::TYPE_LENGTH,
        when: "over a face while fast editing, or with a line placed",
        holds: |_| brick_resize::takes_typed_keys(),
    },
    Condition {
        keybind: &keybinds::COPY_LOOKS,
        when: "while fast editing, not moving bricks",
        holds: |now| brick_resize::is_fast_editing() && now.moving.is_none(),
    },
    Condition {
        keybind: &keybinds::COPY_PROPERTIES,
        when: "while fast editing, not moving bricks",
        holds: |now| brick_resize::is_fast_editing() && now.moving.is_none(),
    },
    Condition {
        keybind: &keybinds::DRAG_SELECT,
        when: "in the modes about bricks, not moving any",
        holds: |now| editor_modes::is_about_bricks() && now.moving.is_none(),
    },
    Condition {
        keybind: &keybinds::ADD_TO_DRAG_SELECTION,
        when: "while drawing a selection box",
        holds: |_| drag_select::dragging(),
    },
    Condition {
        keybind: &keybinds::SLOW_MOVES,
        when: "while moving bricks",
        holds: |now| now.moving.is_some(),
    },
    Condition {
        keybind: &keybinds::SLOW_GIZMO_MOVES,
        when: "while moving bricks by the gizmo",
        holds: Now::gizmo,
    },
    Condition {
        keybind: &keybinds::PAN_VIEW,
        when: "in the orthographic view",
        holds: |_| ortho_view::pivot_depth().is_some(),
    },
    Condition {
        keybind: &keybinds::KEEP_DRAGGING_SLIDERS,
        when: "while dragging a slider",
        holds: |_| slider_drag::is_dragging(),
    },
    Condition {
        keybind: &keybinds::EXTENDED_TOOLTIP,
        when: "while a shot preview's tooltip shows",
        holds: |_| gun_preview::tooltip_shows(),
    },
];

fn condition(keybind: &Keybind) -> Option<&'static Condition> {
    CONDITIONS
        .iter()
        .find(|condition| core::ptr::eq(condition.keybind, keybind))
}

/// Whether `keybind` does something in the editor now, whose input component is `input`.
///
/// # Safety
/// `input` must be a live editor input component. Game thread only.
unsafe fn does_something(
    game: &Game,
    keybind: &Keybind,
    input: *mut UObjectBase,
    now: &Now,
) -> bool {
    if keybind.is_button() {
        // SAFETY: per the contract; the name is our row's.
        return keybind
            .action()
            .is_some_and(|action| unsafe { game.test.state(input, action).0 });
    }
    condition(keybind).is_none_or(|condition| (condition.holds)(now))
}
