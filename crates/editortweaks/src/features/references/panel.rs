//! The references' rows in the editor's side panel.
//!
//! With nothing selected, in the References section after the map's rows
//! (`features/map_in_editor/panel.rs`):
//!
//! - **Add reference**: Image... or Model..., opening the Windows file dialog; the new reference
//!   links to its file where it is, or copies it next to the vehicle, as the setting [`ADD_AS`]
//!   says (the File row changes it afterwards).
//! - **Show references**: Hidden (all of them for now, also the key `keybinds::SHOW_REFERENCES`),
//!   Not selectable or Visible (the setting [`select::SELECTABLE`] off or on), and **Hidden
//!   references** to show again those made invisible (opacity 0, or hidden in the sidecar), which
//!   can't be clicked.
//! - **Opacity of all references**: a percentage multiplying every reference's own opacity (the
//!   setting [`OPACITY_ALL`], kept for every vehicle, never in the sidecar). Hidden and ignored for
//!   now ([`OPACITY_ALL_SHOWN`]).
//!
//! With references selected (clicked, see [`select`]), the panel shows them instead of the
//! editor's settings, as it shows selected bricks (`settings_list::replace`): their color and
//! opacity (the game's color picker, alpha being the opacity), link or copy, position, rotation,
//! width (images) or scale and size (models, the size setting the scale); for models their pivot, and
//! for OBJ and STL files (glTF fixes them) the file's up and front axes and units. The first
//! selected reference's values show; a change goes to every selected reference the row fits:
//! positions move them together, the other values are set on each.
//!
//! In the References mode (`features/editor_modes`), the panel lists the References section alone
//! while no reference is selected.
//!
//! In a coop session a member's references are the host's ([`super::received`]): the rows change
//! their place and look (sent to the host, which makes the change for everyone), but not their file;
//! nothing is added, and a row says how far they arrived.
//!
//! Rows run on the game thread while the panel lists or changes them (never inside a tick of the
//! feature), so they use the feature's state directly; each change shows at the next tick and is
//! written to the sidecar a moment later ([`State::save`]). Rows that come and go with the
//! selection have the panel list its rows again at the next tick.

use std::path::Path;

use model_io::plane::View;
use model_io::readers::Format;
use model_io::sidecar::{Kind, Reference, SourceMode};
use model_io::space::{Axis, Pivot, Units};

use super::{CODE, State, edit, files, received, select, state};
use crate::features::editor_bounds;
use crate::features::editor_modes::{self, Mode};
use crate::features::property_limits;
use crate::features::settings_list;
use crate::framework::settings::{Alternative, Choice, Count, Setting};
use crate::game::property_reflection::{Color, List, Number, Row, Unit, Value};
use crate::prelude::*;

/// What the editor's side panel asks the settings list for, with no brick selected, and the
/// section's title: the map's section (`map_in_editor::panel`), which these rows join.
const EDITOR_SETTINGS: &str = "Properties.Editor";
const SECTION: &str = "References";

/// How far from the vehicle's box a new picture goes (placed behind it as seen from the front), in
/// cm.
const VIEW_GAP: f64 = 20.0;

/// The ends of the position sliders when the editor's bounds are unknown, in cm.
const POSITION_RANGE: (f32, f32) = (-10_000.0, 10_000.0);
/// The ends of an image's width, in cm.
const WIDTH_RANGE: (f32, f32) = (1.0, 100_000.0);
/// The ends of a model's scale (1 is its size in the file): down to a millionth, for models made in
/// mm or bigger than real (a 1 km model is then 1 mm).
const SCALE_RANGE: (f32, f32) = (0.000_001, 100.0);
/// The ends of the size sliders, in cm: typed sizes go as far as the scale lets them.
const SIZE_RANGE: (f32, f32) = (1.0, 10_000.0);

/// A row: its key, name, tooltip, value, and when it's listed.
type RowSpec = (
    &'static str,
    &'static str,
    &'static str,
    Value,
    fn() -> bool,
);

/// Whether [`OPACITY_ALL`] is shown and applies. Off for now (2026-12-14): its place and whether
/// to have it at all are to be decided in a later release. While off, a value already saved is
/// kept in `EditorTweaks.ini` but ignored, so no reference is fainter with no row to change it.
pub const OPACITY_ALL_SHOWN: bool = false;

/// How opaque all references are, in percent of their own opacity: a setting, the side panel's
/// "Opacity of all references" row (hidden: [`OPACITY_ALL_SHOWN`]).
pub static OPACITY_ALL: Count = Count::new(
    "ReferencesOpacity",
    "Opacity of all references",
    "Multiplies every reference's own opacity: lower it to see the bricks through all of them at once. 0 makes them all invisible.",
    0,
    100,
    100,
)
.percent();

/// [`OPACITY_ALL`] if it's shown ([`OPACITY_ALL_SHOWN`]), else 100.
pub fn opacity_all() -> u32 {
    if OPACITY_ALL_SHOWN {
        OPACITY_ALL.get()
    } else {
        100
    }
}

/// Whether new references link to their file or copy it, a setting.
pub static ADD_AS: Choice = Choice::new(
    "ReferencesAddAs",
    "New references",
    "Whether an added reference links to its file, or copies it in a safe place so moving the original doesn't lose it (copies stay on this PC). A reference's File row changes it later.",
    &[
        Alternative {
            key: "Link",
            name: "Link to the file",
        },
        Alternative {
            key: "Copy",
            name: "Copy the file",
        },
    ],
    0,
);

/// The rows with nothing selected, after the map's.
const GENERAL: [RowSpec; 4] = [
    (
        "ReferencesAdd",
        "Add reference",
        ADD_DESCRIPTION,
        Value::List(&ADD),
        not_received,
    ),
    (
        "ReferencesReceived",
        "Host's references",
        RECEIVED_DESCRIPTION,
        Value::List(&RECEIVED),
        received_row,
    ),
    (
        "ReferencesVisibility",
        "Show references",
        SHOWN_DESCRIPTION,
        Value::List(&SHOWN),
        always,
    ),
    (
        "ReferencesHidden",
        "Hidden references",
        HIDDEN_DESCRIPTION,
        Value::List(&SHOW_HIDDEN),
        has_hidden,
    ),
];

/// The sections with references selected: their titles and rows.
const SELECTED: [(&str, &[RowSpec]); 2] = [
    (
        "Reference",
        &[
            (
                TINT_KEY,
                "Color",
                TINT_DESCRIPTION,
                Value::Color(&TINT),
                always,
            ),
            (
                "ReferenceFile",
                "File",
                FILE_DESCRIPTION,
                Value::List(&FILE),
                always,
            ),
            (
                "ReferencePosition",
                "Position",
                POSITION_DESCRIPTION,
                Value::Number(&POSITION),
                always,
            ),
            (
                "ReferenceRotation",
                "Rotation",
                ROTATION_DESCRIPTION,
                Value::Number(&ROTATION),
                always,
            ),
            (
                "ReferenceWidth",
                "Width",
                WIDTH_DESCRIPTION,
                Value::Number(&WIDTH),
                has_image,
            ),
            (
                "ReferenceScale",
                "Scale",
                SCALE_DESCRIPTION,
                Value::Number(&SCALE),
                has_model,
            ),
            (
                "ReferenceSize",
                "Size",
                SIZE_DESCRIPTION,
                Value::Number(&SIZE),
                has_model,
            ),
        ],
    ),
    (
        "Model file",
        &[
            (
                "ReferencePivot",
                "Pivot",
                PIVOT_DESCRIPTION,
                Value::List(&PIVOT),
                has_own_model,
            ),
            (
                "ReferenceUp",
                "Up axis",
                UP_DESCRIPTION,
                Value::List(&UP),
                has_axes,
            ),
            (
                "ReferenceForward",
                "Front axis",
                FORWARD_DESCRIPTION,
                Value::List(&FORWARD),
                has_axes,
            ),
            (
                "ReferenceUnits",
                "Units",
                UNITS_DESCRIPTION,
                Value::List(&UNITS),
                has_axes,
            ),
        ],
    ),
];

/// Adds the rows to the editor's side panel. After engine init. A row that can't be made (e.g. no
/// number rows in this game version) is left out, the others stay.
pub(super) fn add() -> Result<(), String> {
    let mut general = Vec::new();
    for spec in &GENERAL {
        push_row(&mut general, spec);
        // Right after the row showing or hiding them all.
        if spec.0 == "ReferencesVisibility" && OPACITY_ALL_SHOWN {
            match settings_list::setting_row(Setting::Count(&OPACITY_ALL)) {
                Ok(row) => general.push(row),
                Err(reason) => log!("no row {}: {reason}", OPACITY_ALL.name),
            }
        }
    }
    settings_list::add(EDITOR_SETTINGS, vec![(SECTION, general)])?;

    let sections = SELECTED
        .iter()
        .map(|&(title, specs)| {
            let mut rows = Vec::new();
            for spec in specs {
                push_row(&mut rows, spec);
            }
            (title, rows)
        })
        .collect();
    settings_list::replace(EDITOR_SETTINGS, sections, is_selected)?;
    // In the mode for references, the panel is about them too with none selected.
    settings_list::only(EDITOR_SETTINGS, &[SECTION], || {
        editor_modes::current() == Mode::References
    })
}

/// The color row's key.
const TINT_KEY: &str = "ReferenceTint";

/// The rows shown instead of the color row if the game's color picker isn't available: opacity,
/// then red, green and blue sliders.
const TINT_FALLBACK: [RowSpec; 2] = [
    (
        "ReferenceOpacity",
        "Opacity",
        OPACITY_DESCRIPTION,
        Value::Number(&OPACITY),
        always,
    ),
    (
        "ReferenceColor",
        "Color",
        COLOR_DESCRIPTION,
        Value::Number(&COLOR),
        always,
    ),
];

/// Makes the row `spec` and adds it to `rows`, or logs why it can't be made (adding the color
/// row's fallback rows instead).
fn push_row(rows: &mut Vec<Row>, spec: &RowSpec) {
    let &(key, name, description, value, when) = spec;
    match settings_list::row(key, name, description, value) {
        Ok(row) => rows.push(row.when(when)),
        Err(reason) => {
            log!("no row {name}: {reason}");
            if key == TINT_KEY {
                for fallback in &TINT_FALLBACK {
                    push_row(rows, fallback);
                }
            }
        }
    }
}

fn always() -> bool {
    true
}

/// Whether the references shown are the player's own, not the coop session's.
fn not_received() -> bool {
    state().is_none_or(|state| state.received.is_none())
}

fn received_row() -> bool {
    !not_received()
}

/// The row saying how far the session's references arrived.
struct Received;

static RECEIVED: Received = Received;

impl List for Received {
    fn items(&self) -> Vec<String> {
        vec![state().map_or_else(String::new, |state| state.received_status.clone())]
    }

    fn chosen(&self) -> usize {
        0
    }

    fn choose(&self, _index: usize) -> bool {
        true
    }
}

const ADD_DESCRIPTION: &str = "Import an image or model as reference. This reference will only be visible in the editor! You cannot spawn it in the world. You can go in settings to set whether the game keeps a link to the file (meaning the imported file must not be moved or destroyed) or keeps a copy safe it in its game file..";
const RECEIVED_DESCRIPTION: &str = "These references are the host's, sent over at the quality set in Editor Tweaks' coop settings. Saving the vehicle keeps a copy of them. Moving, changing or removing one changes it for everyone; hiding one (or setting its opacity to 0) is only for you.";
const HIDDEN_DESCRIPTION: &str = "Some references are invisible (opacity 0), so they can't be clicked. Click to make them visible again.";
const SHOWN_DESCRIPTION: &str = "Hide references with \"Hidden\", make so you can't select them with \"Not selectable\", or use \"Visible\" to see them.";
const OPACITY_DESCRIPTION: &str = "How opaque the reference is. How opacity is handled can be configured in Editor Tweaks' settings. If set to 0, it is invisible and can't be clicked but can be reverted in the side bar.";
const COLOR_DESCRIPTION: &str = "Red, green and blue that multiply the reference's colors (its picture's, or its model's parts'): 100% each leaves them as they are.";
const TINT_DESCRIPTION: &str = "The color multiplies the reference's colors (its picture's, or its model's parts'): white leaves them as they are. Alpha is how opaque the reference is (how see-through references look can be configured in Editor Tweaks' settings); at 0 it is invisible and can't be clicked, but can be reverted in the side bar.";
const POSITION_DESCRIPTION: &str = "Where the reference is. The sliders span the editor, typed values can go further, as for bricks.";
const ROTATION_DESCRIPTION: &str = "Rotate a reference.";
const WIDTH_DESCRIPTION: &str = "How wide the picture is (its height follows).";
const SCALE_DESCRIPTION: &str = "Scale of the reference: 100% is its size in the file.";
const SIZE_DESCRIPTION: &str = "Length, width and height of the model (its box, along its own axes). Setting one scales the model to it, the others follow.";
const FILE_DESCRIPTION: &str = "Link: loads what is found at this file path. The file must not be moved or deleted, else the reference will be lost. Copy: keep a copy of the file save in game files, avoiding accidental edits and deletions.";
const PIVOT_DESCRIPTION: &str = "Which point of the model is at the reference's position.";
const UP_DESCRIPTION: &str =
    "What axis is up for this 3D model (Blender writes +Y in OBJ files, Z-up tools +Z).";
const FORWARD_DESCRIPTION: &str = "What axis is forward for this 3D model";
const UNITS_DESCRIPTION: &str = "What one unit of the model's file is.";

/// An edit's context besides the reference.
pub(super) struct Context<'a> {
    folder: Option<&'a Path>,
}

/// `read` of the first selected reference it gives something for.
fn first_selected<T>(read: impl FnMut(&Reference) -> Option<T>) -> Option<T> {
    let state = state()?;
    state
        .selected
        .iter()
        .filter_map(|id| {
            state
                .sidecar
                .references
                .iter()
                .find(|reference| reference.id == *id)
        })
        .find_map(read)
}

/// Whether some selected reference passes `test`.
fn any_selected(test: fn(&Reference) -> bool) -> bool {
    first_selected(|reference| test(reference).then_some(())).is_some()
}

/// Changes each selected reference with `change`, then saves. Whether it could change them all.
fn edit_selected(mut change: impl FnMut(&mut Reference, &Context) -> Result<(), String>) -> bool {
    let Some(mut state) = state() else {
        return false;
    };
    let state = &mut *state;
    // The session's references are the host's: only their place and look change, here and at the
    // host (see `show_session_references`).
    let received = state.received.is_some();
    let folder = if received { None } else { state.folder.clone() };
    let context = Context {
        folder: folder.as_deref(),
    };
    let mut all = true;
    let mut changed_any = false;
    for reference in state
        .sidecar
        .references
        .iter_mut()
        .filter(|reference| state.selected.contains(&reference.id))
    {
        let mut changed = reference.clone();
        if let Err(reason) = change(&mut changed, &context) {
            log!("{}: {reason}", changed.name);
            all = false;
            continue;
        }
        if received && !received::only_look_changed(reference, &changed) {
            log!(
                "{}: the host's reference: only its place and look change",
                changed.name
            );
            all = false;
            continue;
        }
        if changed != *reference {
            *reference = changed;
            changed_any = true;
        }
    }
    if changed_any {
        state.save();
    }
    all
}

/// Adds a reference of `kind` for the file at `path`, linked or copied as `mode` says, and selects
/// it: an image placed behind the vehicle as seen from the front, as wide as the vehicle.
pub(super) fn add_file(state: &mut State, kind: Kind, path: &Path, mode: SourceMode) {
    let folder = state.folder.clone();
    let id = match edit::add(&mut state.sidecar, folder.as_deref(), kind, path, mode) {
        Ok(id) => id,
        Err(reason) => {
            log!("not added: {reason}");
            return;
        }
    };
    let placed = (kind == Kind::Image).then(|| View::Front.placement(vehicle_box(state), VIEW_GAP));
    if let Some(reference) = state.sidecar.references.last_mut() {
        if let Some(placed) = placed {
            reference.position = placed.position;
            reference.rotation = placed.rotation;
            if let (Some(width), Some(image)) = (placed.width, reference.image.as_mut()) {
                image.width = width;
            }
        }
        log!(
            "added {} ({}, {:?})",
            reference.name,
            path.display(),
            reference.source.mode
        );
    }
    state.select(vec![id]);
    state.save();
}

/// The box around the vehicle's bricks, if there are any.
fn vehicle_box(state: &State) -> Option<[[f64; 3]; 2]> {
    let code = CODE.get()?;
    let editor = state.editor.as_ref()?.get()?;
    // SAFETY: rows run on the game thread; the editor is live (just checked).
    unsafe { code.boxes.of(editor) }
}

/// Whether a reference is hidden: invisible, so it can't be clicked.
fn is_hidden(reference: &Reference) -> bool {
    !reference.visible || reference.opacity <= 0.0
}

fn has_hidden() -> bool {
    state().is_some_and(|state| state.sidecar.references.iter().any(is_hidden))
}

fn is_selected() -> bool {
    any_selected(|_| true)
}

fn is_image(reference: &Reference) -> bool {
    reference.kind == Kind::Image
}

fn is_model(reference: &Reference) -> bool {
    reference.kind == Kind::Model
}

/// A model read from its own file, not one a coop host sent (already in the editor's space, around
/// its pivot).
fn is_own_model(reference: &Reference) -> bool {
    let file = reference
        .source
        .copy
        .as_deref()
        .unwrap_or(&reference.source.path);
    is_model(reference) && Format::of(Path::new(file)) != Some(Format::Shared)
}

/// A model whose format leaves its axes and units to the user.
fn leaves_axes(reference: &Reference) -> bool {
    is_model(reference)
        && Format::of(Path::new(&reference.source.path))
            .is_some_and(|format| !format.has_fixed_space())
}

fn has_image() -> bool {
    any_selected(is_image)
}

fn has_model() -> bool {
    any_selected(is_model)
}

fn has_own_model() -> bool {
    any_selected(is_own_model)
}

fn has_axes() -> bool {
    any_selected(leaves_axes)
}

fn labels(labels: &[&str]) -> Vec<String> {
    labels.iter().map(|&label| label.to_owned()).collect()
}

/// A row of buttons that act when clicked: none of them stays chosen (the list's chosen index is
/// past its items).
struct Buttons {
    labels: &'static [&'static str],
    click: fn(usize),
}

impl List for Buttons {
    fn items(&self) -> Vec<String> {
        labels(self.labels)
    }

    fn chosen(&self) -> usize {
        self.labels.len()
    }

    fn choose(&self, index: usize) -> bool {
        (self.click)(index);
        true
    }
}

/// The kinds the Add row offers, in order.
const ADD_KINDS: [Kind; 2] = [Kind::Image, Kind::Model];

static ADD: Buttons = Buttons {
    labels: &["Image...", "Model..."],
    click: |index| {
        if let Some(&kind) = ADD_KINDS.get(index) {
            browse(kind);
        }
    },
};

/// Opens the file dialog for a reference of `kind`, linked or copied as [`ADD_AS`] says.
fn browse(kind: Kind) {
    let Some(mut state) = state() else {
        return;
    };
    if state.browsing.is_some() || state.received.is_some() {
        return;
    }
    let mode = if ADD_AS.get() == 1 {
        SourceMode::Copy
    } else {
        SourceMode::Link
    };
    match files::browse(kind) {
        Some(dialog) => state.browsing = Some((kind, mode, dialog)),
        None => log!("a file dialog is open already"),
    }
}

static SHOW_HIDDEN: Buttons = Buttons {
    labels: &["Show all"],
    click: |_| {
        let Some(mut state) = state() else {
            return;
        };
        let state = &mut *state;
        for reference in state.sidecar.references.iter_mut().filter(|r| is_hidden(r)) {
            reference.visible = true;
            if reference.opacity <= 0.0 {
                // A host's reference hidden here: back as the host has it (hiding was local).
                reference.opacity = state
                    .received_list
                    .iter()
                    .find(|listed| listed.id == reference.id)
                    .map_or(1.0, |listed| listed.opacity.max(0.01));
            }
        }
        state.refresh_panel = true;
        state.save();
    },
};

/// The "Show references" row: hidden, shown but not selectable, or shown and selectable.
struct Shown;

static SHOWN: Shown = Shown;

const HIDDEN: usize = 0;
const NOT_SELECTABLE: usize = 1;
const VISIBLE: usize = 2;

impl List for Shown {
    fn items(&self) -> Vec<String> {
        labels(&["Hidden", "Not selectable", "Visible"])
    }

    fn chosen(&self) -> usize {
        if !state().is_none_or(|state| state.shown) {
            HIDDEN
        } else if select::SELECTABLE.get() {
            VISIBLE
        } else {
            NOT_SELECTABLE
        }
    }

    fn choose(&self, index: usize) -> bool {
        let selectable = match index {
            HIDDEN => None,
            NOT_SELECTABLE => Some(false),
            VISIBLE => Some(true),
            _ => return false,
        };
        if let Some(selectable) = selectable
            && selectable != select::SELECTABLE.get()
        {
            select::SELECTABLE.set(selectable);
            settings_list::save();
        }
        if let Some(mut state) = state() {
            state.show_all(selectable.is_some());
        }
        true
    }
}

/// How a change of the first selected reference's values goes to the other selected ones.
#[derive(Clone, Copy)]
enum Together {
    /// Each changed value is set on every reference.
    Same,
    /// Every reference's value changes by as much as the first one's: they move together.
    Moved,
}

/// Numbers of the selected references.
struct Numbers {
    /// A reference's values, if the row fits it.
    get: fn(&Reference) -> Option<Vec<f64>>,
    /// Sets value `index` of a reference the row fits.
    set: fn(&mut Reference, usize, f64),
    together: Together,
    /// The sliders' ends.
    range: Ends,
    /// The most any value can be set to, typed ones too.
    limit: (f32, f32),
    unit: Unit,
}

/// The ends of a number row's sliders.
#[derive(Clone, Copy)]
enum Ends {
    Fixed(f32, f32),
    /// The editor's bounds along each axis, like bricks' positions.
    Editor,
}

impl Ends {
    /// The ends of the slider of value `index`.
    fn of(self, index: usize) -> (f32, f32) {
        match self {
            Ends::Fixed(min, max) => (min, max),
            Ends::Editor => match editor_bounds::bounds().and_then(|b| b.get(index).copied()) {
                Some(bound) if bound > 0.0 => (-bound, bound),
                _ => POSITION_RANGE,
            },
        }
    }
}

impl Number for Numbers {
    fn values(&self) -> Vec<f32> {
        first_selected(self.get)
            .unwrap_or_default()
            .into_iter()
            .map(|value| value as f32)
            .collect()
    }

    fn set_values(&self, values: &[f32]) {
        let Some(old) = first_selected(self.get) else {
            return;
        };
        // Only the values the panel changed: the others keep their exact values on every reference.
        let changed: Vec<(usize, f64)> = old
            .iter()
            .zip(values)
            .enumerate()
            .filter(|&(_, (&old, &new))| old as f32 != new)
            .map(|(index, (_, &new))| (index, widen(new)))
            .collect();
        if changed.is_empty() {
            return;
        }
        edit_selected(|reference, _| {
            let Some(mine) = (self.get)(reference) else {
                return Ok(());
            };
            for &(index, new) in &changed {
                let (Some(&value), Some(&first)) = (mine.get(index), old.get(index)) else {
                    continue;
                };
                let value = match self.together {
                    Together::Same => new,
                    Together::Moved => value + (new - first),
                };
                (self.set)(reference, index, value);
            }
            Ok(())
        });
    }

    fn range(&self) -> (f32, f32) {
        self.range.of(0)
    }

    fn component_range(&self, index: usize) -> (f32, f32) {
        self.range.of(index)
    }

    fn limit(&self) -> (f32, f32) {
        self.limit
    }

    fn unit(&self) -> Unit {
        self.unit
    }
}

/// `value` as the decimal number it shows as (12.3, not 12.300000190734863).
fn widen(value: f32) -> f64 {
    value.to_string().parse().unwrap_or(f64::from(value))
}

static OPACITY: Numbers = Numbers {
    get: |reference| Some(vec![f64::from(reference.opacity)]),
    set: |reference, _, opacity| reference.opacity = (opacity as f32).clamp(0.0, 1.0),
    together: Together::Same,
    range: Ends::Fixed(0.0, 1.0),
    limit: (0.0, 1.0),
    unit: Unit::Percent,
};

/// Red, green and blue, each 0 to 100%: they only multiply, so they never go past it.
static COLOR: Numbers = Numbers {
    get: |reference| Some(reference.color.map(f64::from).to_vec()),
    set: |reference, index, value| {
        if let Some(channel) = reference.color.get_mut(index) {
            *channel = (value as f32).clamp(0.0, 1.0);
        }
    },
    together: Together::Same,
    range: Ends::Fixed(0.0, 1.0),
    limit: (0.0, 1.0),
    unit: Unit::Percent,
};

/// The color row: red, green and blue multiplying the reference's colors, and its opacity as alpha.
struct Tint;

static TINT: Tint = Tint;

/// A reference's color and opacity as the color picker shows them (0 to 255).
fn rgba(reference: &Reference) -> [u8; 4] {
    let [r, g, b] = reference.color;
    [r, g, b, reference.opacity].map(|value| {
        // A color edited into the sidecar as NaN shows as white (`scene` reads it so).
        let value = if value.is_nan() { 1.0 } else { value };
        (value.clamp(0.0, 1.0) * 255.0).round() as u8
    })
}

impl Color for Tint {
    fn rgba(&self) -> [u8; 4] {
        first_selected(|reference| Some(rgba(reference))).unwrap_or([u8::MAX; 4])
    }

    /// Only the channels the picker changed: the others keep their exact values on every reference.
    fn set_rgba(&self, picked: [u8; 4]) {
        let Some(old) = first_selected(|reference| Some(rgba(reference))) else {
            return;
        };
        edit_selected(|reference, _| {
            for (channel, (&old, &new)) in old.iter().zip(&picked).enumerate() {
                if old == new {
                    continue;
                }
                let value = f32::from(new) / 255.0;
                match reference.color.get_mut(channel) {
                    Some(color) => *color = value,
                    None => reference.opacity = value,
                }
            }
            Ok(())
        });
    }

    fn has_alpha(&self) -> bool {
        true
    }
}

static POSITION: Numbers = Numbers {
    get: |reference| Some(reference.position.to_vec()),
    set: |reference, index, value| {
        if let Some(axis) = reference.position.get_mut(index) {
            *axis = value;
        }
    },
    together: Together::Moved,
    range: Ends::Editor,
    limit: (-property_limits::UNLIMITED, property_limits::UNLIMITED),
    unit: Unit::Distance,
};

/// Where the rotation row's values (roll, pitch, yaw: about X, Y, Z, as the game shows bricks')
/// are in the sidecar's `FRotator` (pitch, yaw, roll).
const ROTATION_ORDER: [usize; 3] = [2, 0, 1];

static ROTATION: Numbers = Numbers {
    get: |reference| Some(ROTATION_ORDER.map(|at| reference.rotation[at]).to_vec()),
    set: |reference, index, value| {
        if let Some(&at) = ROTATION_ORDER.get(index) {
            reference.rotation[at] = value;
        }
    },
    together: Together::Same,
    range: Ends::Fixed(-180.0, 180.0),
    limit: (-180.0, 180.0),
    unit: Unit::Angle,
};

static WIDTH: Numbers = Numbers {
    get: |reference| reference.image.as_ref().map(|image| vec![image.width]),
    set: |reference, _, width| {
        if let Some(image) = reference.image.as_mut()
            && width > 0.0
        {
            image.width = width;
        }
    },
    together: Together::Same,
    range: Ends::Fixed(WIDTH_RANGE.0, WIDTH_RANGE.1),
    limit: WIDTH_RANGE,
    unit: Unit::Distance,
};

/// Sets a model's scale (the first axis' one, as the Scale row shows it) to `scale`, within
/// [`SCALE_RANGE`]. Scales differing per axis (edited by hand) keep their ratios.
fn set_scale(reference: &mut Reference, scale: f64) {
    if scale.is_nan() || scale <= 0.0 {
        return;
    }
    let scale = scale.clamp(f64::from(SCALE_RANGE.0), f64::from(SCALE_RANGE.1));
    let old = reference.scale[0];
    reference.scale = if old > 0.0 {
        reference.scale.map(|axis| axis * scale / old)
    } else {
        [scale; 3]
    };
}

/// One scale for all three axes.
static SCALE: Numbers = Numbers {
    get: |reference| is_model(reference).then(|| vec![reference.scale[0]]),
    set: |reference, _, scale| set_scale(reference, scale),
    together: Together::Same,
    range: Ends::Fixed(SCALE_RANGE.0, SCALE_RANGE.1),
    limit: SCALE_RANGE,
    unit: Unit::Percent,
};

/// The Size row: a model's length, width and height in cm, shown in the player's units. Another way
/// to set its scale (as a thruster's force is to its input scale), so it's known only once the
/// model is built.
struct Size;

static SIZE: Size = Size;

/// A model's size along its own axes at its scale, in cm, once it's built.
fn size_of(state: &State, reference: &Reference) -> Option<[f64; 3]> {
    if !is_model(reference) {
        return None;
    }
    let unscaled = state.scene.local_size(&reference.id)?;
    Some(core::array::from_fn(|axis| {
        unscaled[axis] * reference.scale[axis].abs()
    }))
}

/// The selected models' sizes ([`size_of`]), by id, the first selected one first.
fn selected_sizes() -> Vec<(String, [f64; 3])> {
    let Some(state) = state() else {
        return Vec::new();
    };
    state
        .selected
        .iter()
        .filter_map(|id| {
            let reference = state
                .sidecar
                .references
                .iter()
                .find(|reference| reference.id == *id)?;
            Some((id.clone(), size_of(&state, reference)?))
        })
        .collect()
}

impl Number for Size {
    fn values(&self) -> Vec<f32> {
        selected_sizes()
            .first()
            .map(|(_, size)| size.map(|value| value as f32).to_vec())
            .unwrap_or_default()
    }

    /// The first value the panel changed sets every selected model's size along that axis (each
    /// keeps its proportions): only one can be set, the others follow.
    fn set_values(&self, values: &[f32]) {
        let sizes = selected_sizes();
        let Some((_, first)) = sizes.first() else {
            return;
        };
        let Some((axis, new)) = first
            .iter()
            .zip(values)
            .enumerate()
            .find(|&(_, (&old, &new))| old as f32 != new)
            .map(|(axis, (_, &new))| (axis, widen(new)))
        else {
            return;
        };
        edit_selected(|reference, _| {
            let Some((_, size)) = sizes.iter().find(|(id, _)| *id == reference.id) else {
                return Ok(());
            };
            // A flat model has no size to scale from along its flat axis.
            if size[axis] > 0.0 {
                set_scale(reference, reference.scale[0] * new / size[axis]);
            }
            Ok(())
        });
    }

    fn range(&self) -> (f32, f32) {
        SIZE_RANGE
    }

    /// Typed sizes go past the sliders: [`set_scale`] keeps the scale within its limits.
    fn limit(&self) -> (f32, f32) {
        (0.0, property_limits::UNLIMITED)
    }

    fn unit(&self) -> Unit {
        Unit::Distance
    }

    /// The values follow each other: neither the game's lock nor the value order button fit.
    fn alike(&self) -> bool {
        false
    }
}

/// A list showing and changing something of the selected references.
struct Options {
    items: fn() -> Vec<String>,
    /// A reference's chosen item, if the row fits it.
    chosen: fn(&Reference) -> Option<usize>,
    choose: fn(&mut Reference, usize, &Context) -> Result<(), String>,
}

impl List for Options {
    fn items(&self) -> Vec<String> {
        (self.items)()
    }

    fn chosen(&self) -> usize {
        first_selected(self.chosen).unwrap_or(0)
    }

    fn choose(&self, index: usize) -> bool {
        edit_selected(|reference, context| {
            if (self.chosen)(reference).is_none() {
                return Ok(());
            }
            (self.choose)(reference, index, context)
        })
    }
}

static FILE: Options = Options {
    items: || labels(&["Link", "Copy"]),
    chosen: |reference| Some(usize::from(reference.source.mode == SourceMode::Copy)),
    choose: |reference, index, context| {
        let mode = if index == 1 {
            SourceMode::Copy
        } else {
            SourceMode::Link
        };
        edit::set_mode(reference, context.folder, mode)
    },
};

/// The pivots offered, in order.
const PIVOTS: [Pivot; 3] = [Pivot::Origin, Pivot::Center, Pivot::Bottom];

static PIVOT: Options = Options {
    items: || labels(&["Origin", "Middle", "Bottom"]),
    chosen: |reference| {
        let pivot = reference.import.unwrap_or_default().pivot;
        is_model(reference).then(|| PIVOTS.iter().position(|&known| known == pivot).unwrap_or(0))
    },
    choose: |reference, index, _| {
        let import = reference.import.get_or_insert_with(Default::default);
        import.pivot = *PIVOTS.get(index).ok_or("no such pivot")?;
        Ok(())
    },
};

fn axis_labels() -> Vec<String> {
    Axis::ALL
        .iter()
        .map(|axis| axis.label().to_owned())
        .collect()
}

fn axis_at(index: usize) -> Result<Axis, String> {
    Axis::ALL.get(index).copied().ok_or("no such axis".into())
}

static UP: Options = Options {
    items: axis_labels,
    chosen: |reference| {
        leaves_axes(reference).then(|| reference.import.unwrap_or_default().up as usize)
    },
    choose: |reference, index, _| {
        let import = reference.import.unwrap_or_default();
        reference.import = Some(import.with_up(axis_at(index)?));
        Ok(())
    },
};

static FORWARD: Options = Options {
    items: axis_labels,
    chosen: |reference| {
        leaves_axes(reference).then(|| reference.import.unwrap_or_default().forward as usize)
    },
    choose: |reference, index, _| {
        let import = reference.import.unwrap_or_default();
        reference.import = Some(import.with_forward(axis_at(index)?));
        Ok(())
    },
};

static UNITS: Options = Options {
    items: || {
        Units::ALL
            .iter()
            .map(|units| units.label().to_owned())
            .collect()
    },
    chosen: |reference| {
        let units = reference.import.unwrap_or_default().units;
        leaves_axes(reference).then(|| {
            Units::ALL
                .iter()
                .position(|&known| known == units)
                .unwrap_or(0)
        })
    },
    choose: |reference, index, _| {
        let import = reference.import.get_or_insert_with(Default::default);
        import.units = *Units::ALL.get(index).ok_or("no such units")?;
        Ok(())
    },
};
