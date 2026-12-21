//! Tells `et.py keys` what every key does right now: a window drawing the keyboard with what's bound
//! to each key, the game's actions and the mod's, live ones apart from those that do nothing at the
//! moment. A tool to choose keys by, for whoever works on the mod.
//!
//! The window makes the [shared memory](SharedMemory) called [`NAME`]; every second, this looks for
//! it. While it's there and the window is alive, [`INTERVAL_MS`] apart, this writes to it, as JSON:
//!
//! - what's bound: every row of the input tables with its keys ([`PlayerInputs::bindings`]), and
//!   which of the input components that get keys now ([`PlayerInputs::stack`]) handle it
//!   ([`PlayerInputs::handled`]). Put together again when the components change, and every
//!   [`LISTING_LASTS`];
//! - whether each does something now: for the game's, what the component answers when asked as the
//!   game's buttons ask ([`key_context`], for the mod's too).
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

use super::key_context::{self, KeyContext, Now};
use super::keybinds::{self, Keybind};
use super::{
    brick_resize, click_swap, drag_select, editor_modes, key_combos, ortho_view, slider_drag,
};
use crate::framework::timings;
use crate::game::editor_mode::Moving;
use crate::game::kismet::{self, Texts};
use crate::game::player_input::{Binding, Handled};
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
const MARK: u32 = 0x4B45_5902;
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

static TEXTS: OnceLock<Texts> = OnceLock::new();

thread_local! {
    /// The game thread's.
    static LINK: RefCell<Link> = const { RefCell::new(Link::new()) };
}

impl Feature for LiveKeys {
    fn id(&self) -> &'static str {
        "live_keys"
    }

    fn on_load(&self) -> LoadResult {
        key_context::prepare()
    }

    fn on_engine_init(&self) {
        let started = key_context::get().and_then(|_| {
            let _ = TEXTS.set(kismet::texts()?);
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
    let Ok(game) = key_context::get() else { return };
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
unsafe fn look(game: &KeyContext, listing: &mut Option<Listing>) -> Result<String, String> {
    // SAFETY: per the contract; components on their way out are left out (an actor destroyed since
    // the last frame), and so are those that aren't the game's own (which have no actions).
    unsafe {
        let input = game.players.local().ok_or("no player yet")?;
        let stack = game.stack(input)?;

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

        let editor = game.editor(input, &stack);
        let answers: String = current
            .questions
            .iter()
            .map(|question| {
                let state = match question {
                    Question::Game { name, component } => {
                        game.test.state(stack[*component], *name).1
                    }
                    Question::Mod(keybind) => match &editor {
                        None => NOT_HERE,
                        Some(editor) if game.does_something(keybind, editor) => LIVE,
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
        quote(&mut json, &place(editor.as_ref().map(|editor| &editor.now)));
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
    game: &KeyContext,
    input: *mut UObjectBase,
    stack: &[*mut UObjectBase],
) -> Result<Listing, String> {
    let (tables, manager) = keybinds::input_tables().ok_or("the input tables aren't in yet")?;
    // SAFETY: per the contract; the manager is the live asset manager. A binding's name is only
    // compared with the rows', its key's only read if it's a row's.
    let (rows, bindings) = unsafe {
        (
            tables.rows(manager, TEXTS.get().ok_or("no texts")?)?,
            game.players.bindings(input),
        )
    };
    let mut keys: HashMap<(u32, u32), Vec<Binding>> = HashMap::new();
    for binding in bindings {
        keys.entry(id(binding.name)).or_default().push(binding);
    }
    let handled: Vec<Vec<Handled>> = stack
        .iter()
        // SAFETY: per the contract.
        .map(|&component| unsafe { game.players.handled(component) })
        .collect::<Result<_, _>>()?;

    let mut json = String::from("{\"layout\":");
    let _ = write!(json, "{}", keyboard::layout());
    // Whether combinations cover the key alone, also between the game's and ours.
    let _ = write!(json, ",\"combos\":{}", key_combos::is_on());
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
                key_context::condition(keybind).map_or("", |condition| condition.when),
            );
        } else {
            json += ",\"asked\":[";
            let asked = handled
                .iter()
                .enumerate()
                .filter_map(|(component, handled)| {
                    let by = handled.iter().find(|by| id(by.name) == id(row.name))?;
                    Some((component, by.takes))
                });
            for (place, (component, takes)) in asked.enumerate() {
                if place > 0 {
                    json.push(',');
                }
                let _ = write!(json, "[{component},{}]", u8::from(takes));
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

/// Where the player is, for people.
fn place(now: Option<&Now>) -> String {
    let Some(now) = now else {
        return "Not in the editor".into();
    };
    let mut place = match now.moving {
        Some(Moving::ByGizmo | Moving::Precisely) => "Editor, moving bricks by the gizmo".into(),
        Some(_) => "Editor, moving bricks with the mouse".into(),
        None if brick_resize::is_fast_editing() => {
            format!("Editor, Fast Edit mode ({:?})", editor_modes::submode())
        }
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
