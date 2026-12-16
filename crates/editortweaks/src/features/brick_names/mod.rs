//! Distinct brick names: the editor calls every scalable brick "Scalable brick" and every light
//! brick "Light brick", whatever their shape. This gives the bricks listed in [`names`] their own
//! names, and logs the bricks that still share one.
//!
//! The name comes from each kind of brick's static info (see `docs/re/brick-names.md`), so
//! changing it there changes every place the editor shows it. Only the editor's display changes.
//!
//! [`RENAME_BRICKS`] (a setting) turns it off: the bricks renamed get the game's own names back
//! (kept as the game made them, translated or not), checked after every editor tick so a change in
//! the options shows at once.

mod names;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::sync::{Mutex, OnceLock, PoisonError};

use brickrust::ue::coreuobject::UObjectBase;

use crate::framework::settings::Toggle;
use crate::game::brick_editor;
use crate::game::brick_static_info::{self, StaticInfos};
use crate::game::kismet::{self, Texts};
use crate::game::text::Text;
use crate::prelude::*;

pub struct BrickNames;

/// Give bricks that share a name in the game their own (see [`names`]).
pub static RENAME_BRICKS: Toggle = Toggle::new(
    "RenameBricks",
    "Distinct brick names",
    "Bricks the game gives the same name get their own, e.g. \"Scalable wedge\" instead of \
     \"Scalable brick\". Off shows the game's names.",
    true,
);

thread_local! {
    /// The game's own names of the bricks renamed, by class: one reference to each text, kept for
    /// the whole game to give it back.
    static ORIGINALS: RefCell<HashMap<String, Text>> = RefCell::new(HashMap::new());
    /// What [`RENAME_BRICKS`] was when the names were last set, if they were.
    static APPLIED: Cell<Option<bool>> = const { Cell::new(None) };
}

struct Code {
    infos: StaticInfos,
    texts: Texts,
}

// SAFETY: reflection records living as long as the game; only used on the game thread.
unsafe impl Send for Code {}
unsafe impl Sync for Code {}

static CODE: OnceLock<Option<Code>> = OnceLock::new();
/// The last list of shared names logged, so each change is logged once.
static REPORTED: Mutex<String> = Mutex::new(String::new());

impl Feature for BrickNames {
    fn id(&self) -> &'static str {
        "brick_names"
    }

    fn on_load(&self) -> LoadResult {
        if let Err(reason) = brick_editor::after_tick(after_tick) {
            log!("the setting applies from the next map: {reason}");
        }
        Ok(())
    }

    fn on_engine_init(&self) {
        rename(false);
    }

    // Blueprint classes load with the maps that use them: more of them may be there each time.
    fn on_map_load(&self) {
        rename(true);
    }
}

fn code() -> Option<&'static Code> {
    CODE.get_or_init(|| {
        let found = brick_static_info::find().and_then(|infos| {
            Ok(Code {
                infos,
                texts: kismet::texts()?,
            })
        });
        found.map_err(|reason| log!("inactive: {reason}")).ok()
    })
    .as_ref()
}

/// A kind of brick as the editor shows it.
struct Shown {
    class: String,
    /// The name, with the size if the game appends one.
    name: String,
}

/// Applies [`RENAME_BRICKS`] once it changed.
fn after_tick(_editor: *mut UObjectBase, _delta: f32) {
    if APPLIED.get() != Some(RENAME_BRICKS.get()) {
        rename(false);
    }
}

/// Gives every loaded kind of brick listed in [`names`] its name (or with [`RENAME_BRICKS`] off,
/// its own back), and logs the ones still sharing a name if `report`.
fn rename(report: bool) {
    let Some(code) = code() else { return };
    let wanted_on = RENAME_BRICKS.get();
    APPLIED.set(Some(wanted_on));
    let mut shown = Vec::new();
    let mut renamed = 0;
    let mut restored = 0;
    for kind in code.infos.blueprints() {
        // SAFETY: `blueprints` only returns live static infos; on the game thread.
        let (name, size) = unsafe {
            let mut name = code.infos.name(&code.texts, &kind);
            let wanted = names::of(&kind.class).filter(|&wanted| wanted_on && name != wanted);
            if let Some(wanted) = wanted {
                ORIGINALS.with_borrow_mut(|originals| {
                    if !originals.contains_key(&kind.class) {
                        originals.insert(kind.class.clone(), code.infos.name_text(&kind));
                    }
                });
                code.infos.set_name(&code.texts, &kind, wanted);
                name = wanted.to_owned();
                renamed += 1;
            } else if !wanted_on && names::of(&kind.class) == Some(name.as_str()) {
                let given_back = ORIGINALS.with_borrow(|originals| {
                    let original = originals.get(&kind.class)?;
                    code.infos.set_name_text(&kind, original);
                    Some(())
                });
                if given_back.is_some() {
                    name = code.infos.name(&code.texts, &kind);
                    restored += 1;
                }
            }
            (name, code.infos.size_in_name(&kind))
        };
        let name = match size {
            Some([x, y, z]) => format!("{name} [size {x} x {y} x {z}]"),
            None => name,
        };
        shown.push(Shown {
            class: kind.class,
            name,
        });
    }
    if renamed > 0 {
        log!("renamed {renamed} bricks");
    }
    if restored > 0 {
        log!("gave {restored} bricks the game's names back");
    }
    if report && wanted_on {
        log_report(&shown);
    }
}

/// Logs the names several kinds of brick share and the entries of [`names`] without a brick, if
/// they differ from the last time.
fn log_report(shown: &[Shown]) {
    let mut by_name: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for brick in shown {
        by_name.entry(&brick.name).or_default().push(&brick.class);
    }
    let mut report = String::new();
    for (name, classes) in by_name.iter().filter(|(_, classes)| classes.len() > 1) {
        let _ = writeln!(report, "  '{name}': {}", classes.join(", "));
    }
    let missing: Vec<&str> = names::NAMES
        .iter()
        .map(|&(class, _)| class)
        .filter(|&class| !shown.iter().any(|brick| brick.class == class))
        .collect();
    if !missing.is_empty() {
        let _ = writeln!(report, "  no brick for entries: {}", missing.join(", "));
    }
    let mut reported = REPORTED.lock().unwrap_or_else(PoisonError::into_inner);
    if *reported != report {
        if !report.is_empty() {
            log!(
                "bricks sharing a name, to name in features/brick_names/names.rs:\n{}",
                report.trim_end()
            );
        }
        *reported = report;
    }
}
