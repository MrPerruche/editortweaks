//! The Fast Edit panel (`docs/fast-edit-mode.md`, "The Fast Edit panel"): in the Fast Edit mode the
//! editor's side panel is the mode's own, whatever is selected. Nothing of the editor's settings or
//! the selection's properties shows there; the panel holds the mode's switches (the tool, snapping,
//! models and mirroring are the bottom bar's):
//!
//! - **Ways**: how each kind of piece drags in the tool chosen (as Ctrl + the wheel over it);
//! - **Copies** (Copy): the values of the copies laid out (as their handles), the gap the next ones
//!   start with, how copies change step by step: rising, twisting, growing; making them or not;
//! - **Constraints** (in that tool, or while there are some): whether they count, clearing them; for
//!   those chosen, whether each counts, its points relative or global, deleting them;
//! - **Grid**: the game's grid snapping, whose steps every tool's drags go by ([`super::grid`]);
//! - **Fast editing settings**: what snapping snaps to and the rest of the mode's settings (also in
//!   the game's options).
//!
//! How: the mode says the panel doesn't show the selection (`editor_modes`, the default mode's
//! `ShouldShowSelectionProperties`), so the editor lists its settings there, which these rows
//! replace while in the mode (`settings_list::replace`). When a key changes what a row shows, the
//! panel updates its rows ([`after_tick`]); when the tool changes, it lists them again (each tool has
//! its own ways).

use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use brickrust::ue::coreuobject::UObjectBase;
use fast_geometry::array::{MOST_COPIES, Steps};
use fast_geometry::layout::{Handle, Layout, Pattern, Value as HandleValue};

use super::array_tool::{self, Ask, EdgeArray, FaceArray};
use super::constraint_tool;
use super::constraints::{self, CornerShape, EdgeShape, FaceShape};
use super::grid;
use super::ways::{self, EdgeWay, Ways};
use super::{SETTINGS, is_fast_editing, key_mode};
use crate::features::editor_menu;
use crate::features::editor_modes::{self, Submode};
use crate::features::settings_list;
use crate::framework::settings::Setting;
use crate::game::editor_panel::{self, EditorPanel};
use crate::game::property_reflection::{Check, List, Number, Unit, Value};
use crate::game::weak_object::WeakObject;

/// What the side panel asks the settings list for when it shows the editor's settings.
const EDITOR_SETTINGS: &str = "Properties.Editor";

static PANEL: OnceLock<EditorPanel> = OnceLock::new();

/// Lists the panel's rows in the mode (see the module's doc). After engine init.
pub fn install() -> Result<(), String> {
    let _ = PANEL.set(editor_panel::find()?);
    let row = |key: &str, name: &str, description: &str, value: Value| {
        settings_list::row(&format!("FastEdit{key}"), name, description, value)
    };
    let ways = vec![
        row(
            "EdgeWay",
            "Edges",
            "How dragging a box's edge works (Ctrl + wheel over one): resize the brick, or swing it about the opposite edge.",
            Value::List(&EDGE_WAY),
        )?
        .when(|| editor_modes::submode() == Submode::Resize),
        row(
            "FaceArray",
            "Faces",
            "What dragging a face lays out (Ctrl + wheel over one): a row of copies touching, or copies spread evenly up to the mouse.",
            Value::List(&FACE_ARRAY),
        )?
        .when(|| editor_modes::submode() == Submode::Array),
        row(
            "EdgeArray",
            "Edges",
            "What dragging an edge lays out (Ctrl + wheel over one): a grid, or a ring about the edge.",
            Value::List(&EDGE_ARRAY),
        )?
        .when(|| editor_modes::submode() == Submode::Array),
        row(
            "FaceShape",
            "Faces",
            "What clicking a face makes (Ctrl + wheel over one): a point there, its whole plane, or the brick's box (its surface).",
            Value::List(&FACE_SHAPE),
        )?
        .when(in_constraints),
        row(
            "EdgeShape",
            "Edges",
            "What clicking an edge makes (Ctrl + wheel over one): a point there, its whole line, or the cylinder about the brick's middle along it.",
            Value::List(&EDGE_SHAPE),
        )?
        .when(in_constraints),
        row(
            "CornerShape",
            "Corners",
            "What clicking a corner makes (Ctrl + wheel over one): a point, or the ball in the brick's box.",
            Value::List(&CORNER_SHAPE),
        )?
        .when(in_constraints),
    ];
    let shows_constraints = || in_constraints() || constraints::count() > 0;
    let constraint_rows = vec![
        row(
            "UseConstraints",
            "Use constraints",
            "Moving, resizing and copying go by the constraints (off: they're kept, drawn grey). The bottom bar's button and its key switch it too.",
            Value::Check(&USE_CONSTRAINTS),
        )?
        .when(shows_constraints),
        row(
            "Constraints",
            "Constraints",
            "Delete the chosen points (Delete, which also drops a constraint you're making), or every constraint.",
            Value::List(&CONSTRAINT_BUTTONS),
        )?
        .when(shows_constraints),
        row(
            "ConstraintEnabled",
            "Chosen: enabled",
            "Whether the chosen constraints count (the Hide key switches it too).",
            Value::Check(&CHOSEN_ENABLED),
        )?
        .when(has_chosen),
        row(
            "PointKind",
            "Chosen: points",
            "Relative points (crosses) follow the brick they're on, global ones (circles) stay where they are.",
            Value::List(&POINT_KIND),
        )?
        .when(has_chosen),
    ];
    let in_array = || editor_modes::submode() == Submode::Array;
    let copies = vec![
        row(
            "Copies",
            "Copies",
            "How many copies there are (the arrow past the last one). A grid's: along its first direction.",
            Value::Number(&COUNT),
        )?
        .when(|| has(Handle::End(0))),
        row(
            "CopiesAcross",
            "Copies across",
            "How many copies there are along the grid's second direction.",
            Value::Number(&COUNT_ACROSS),
        )?
        .when(|| has(Handle::End(1))),
        row(
            "Gap",
            "Gap",
            "The gap between copies of rows and grids (the diamond at the first copy, or the wheel during a drag); negative overlaps them.",
            Value::Number(&GAP),
        )?
        .when(|| {
            editor_modes::submode() == Submode::Array && in_array_kind() != Some(Kind::Ring)
        }),
        row(
            "GapAcross",
            "Gap across",
            "The gap between copies along the grid's second direction.",
            Value::Number(&GAP_ACROSS),
        )?
        .when(|| has(Handle::End(1))),
        row(
            "RingAngle",
            "Angle per copy",
            "How far round the ring each copy is from the one before (the diamond at the first copy).",
            Value::Number(&RING_ANGLE),
        )?
        .when(|| in_array_kind() == Some(Kind::Ring)),
        row(
            "RingRadius",
            "Radius",
            "How far the ring's middle is from the middle of what's copied (the plus at its middle).",
            Value::Number(&RING_RADIUS),
        )?
        .when(|| in_array_kind() == Some(Kind::Ring)),
        row(
            "Rise",
            "Rise per copy",
            "How far each copy rises from the one before (the triangle over the last copy): a row makes stairs, a ring a helix.",
            Value::Number(&RISE),
        )?
        .when(in_array),
        row(
            "Twist",
            "Twist per copy",
            "How much each copy turns from the one before (the circle beside the last copy): about the row's direction, out of a grid's plane, or about the ring's axis.",
            Value::Number(&TWIST),
        )?
        .when(in_array),
        row(
            "Grow",
            "Grow per copy",
            "How much bigger each copy is than the one before, as a share of the original's size.",
            Value::Number(&GROW),
        )?
        .when(in_array),
        row(
            "MakeCopies",
            "Finish",
            "Make the copies (Enter, or a click elsewhere in the view), or drop them (Escape, or a right click).",
            Value::List(&COPY_BUTTONS),
        )?
        .when(|| in_array_kind().is_some()),
    ];
    // Named as the game's own settings, which it then saves.
    let grid_rows = vec![
        settings_list::row_named(
            grid::ENABLED,
            "Grid snapping",
            "Dragged sizes, distances and angles go by the steps below, in every tool; off, they take any value. The same switch as the game's when moving bricks (Space there).",
            Value::Check(&GRID_ON),
        )?,
        settings_list::row_named(
            grid::DISTANCE,
            "Grid step",
            "The step dragged sizes and distances go by with grid snapping on.",
            Value::Number(&GRID_DISTANCE),
        )?,
        settings_list::row_named(
            grid::ANGLE,
            "Angle step",
            "The step dragged angles go by with grid snapping on.",
            Value::Number(&GRID_ANGLE),
        )?,
    ];
    let settings = SETTINGS[0]
        .settings
        .iter()
        .map(|&setting: &Setting| settings_list::setting_row(setting))
        .collect::<Result<Vec<_>, _>>()?;
    settings_list::replace(
        EDITOR_SETTINGS,
        vec![
            ("Ways", ways),
            ("Copies", copies),
            ("Grid", grid_rows),
            ("Constraints", constraint_rows),
            ("Fast editing settings", settings),
        ],
        is_fast_editing,
    )
}

/// What the rows show, to tell when it changed otherwise than by the panel.
#[derive(Clone, Copy, PartialEq)]
struct Look {
    submode: Submode,
    snapping: bool,
    models: bool,
    grid: grid::Snapping,
    edge: EdgeWay,
    face_array: FaceArray,
    edge_array: EdgeArray,
    gap: f64,
    steps: Steps,
    copies: Option<Layout>,
    shapes: constraints::ShapeWays,
    constraints: usize,
    constraints_used: bool,
    /// Whether the chosen constraints count, and whether their points are relative.
    chosen: (Option<bool>, Option<bool>),
}

fn look() -> Look {
    let Ways {
        edge,
        array,
        shapes,
    } = ways::current();
    let options = array_tool::options();
    Look {
        submode: editor_modes::submode(),
        snapping: key_mode::snapping(),
        models: key_mode::models(),
        grid: grid::settings(),
        edge,
        face_array: array.face,
        edge_array: array.edge,
        gap: options.gap,
        steps: options.steps,
        copies: array_tool::placed_layout(),
        shapes,
        constraints: constraints::count(),
        constraints_used: key_mode::constraints(),
        chosen: (
            constraints::chosen_enabled(),
            constraints::chosen_relative(),
        ),
    }
}

/// The kinds of patterns, which have different rows.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Row,
    Grid,
    Ring,
}

impl Kind {
    fn of(layout: &Layout) -> Self {
        match layout.pattern {
            Pattern::Row(_) => Self::Row,
            Pattern::Grid(_) => Self::Grid,
            Pattern::Ring(_) => Self::Ring,
        }
    }
}

/// The kind of copies laid out in the Copy submode; `None`: there are none (or not there).
fn in_array_kind() -> Option<Kind> {
    array_tool::placed_layout().map(|layout| Kind::of(&layout))
}

/// Whether the copies laid out have `handle`.
fn has(handle: Handle) -> bool {
    array_tool::placed_layout().is_some_and(|layout| layout.value(handle).is_some())
}

/// Whether points of constraints are chosen.
fn has_chosen() -> bool {
    constraints::chosen_enabled().is_some()
}

fn in_constraints() -> bool {
    editor_modes::submode() == Submode::Constraints
}

/// The panel's state: what its rows showed last, and the panel found (by editor).
struct Shown {
    look: Option<Look>,
    panel: Option<(WeakObject, WeakObject)>,
}

static SHOWN: Mutex<Shown> = Mutex::new(Shown {
    look: None,
    panel: None,
});

// SAFETY: weak pointers, only used on the game thread (the mutex just satisfies statics).
unsafe impl Send for Shown {}

/// A switch changed in the panel: the bottom bar's button of it, if it has one, reads it.
static BAR_CHANGED: AtomicBool = AtomicBool::new(false);

/// A row changed a value: the panel shows it already.
fn changed_by_panel() {
    SHOWN.lock().unwrap_or_else(PoisonError::into_inner).look = Some(look());
}

/// After the editor's tick, in the mode: when what the rows show changed (keys), the panel updates
/// them; when the tool changed, it lists them again.
///
/// # Safety
/// `editor` must be the live editor ticking. Game thread only, holding no lock of fast editing's:
/// the rows' functions run during the update.
pub unsafe fn after_tick(editor: *mut UObjectBase) {
    let Some(game_panel) = PANEL.get() else {
        return;
    };
    let now = look();
    let (before, panel) = {
        let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
        if !is_fast_editing() {
            shown.look = None;
            return;
        }
        let before = shown.look.replace(now);
        let known = shown
            .panel
            .filter(|(of, panel)| of.is(editor) && panel.get_live().is_some())
            .map(|(_, panel)| panel);
        (before, known)
    };
    let Some(before) = before else {
        // Just entered: the mode change lists the rows.
        return;
    };
    if before == now && !BAR_CHANGED.load(Ordering::Relaxed) {
        return;
    }
    // The bottom bar's buttons show them.
    let switches = |look: &Look| {
        (
            look.snapping,
            look.models,
            look.grid.enabled,
            look.constraints_used,
            look.constraints > 0,
        )
    };
    if BAR_CHANGED.swap(false, Ordering::Relaxed) || switches(&before) != switches(&now) {
        editor_menu::refresh_bottom_bar();
    }
    // Rows that show or not: listed again.
    let constraints_shown = |look: &Look| look.constraints > 0;
    let copies = |look: &Look| look.copies.as_ref().map(Kind::of);
    if before.submode != now.submode
        || constraints_shown(&before) != constraints_shown(&now)
        || before.chosen.0.is_some() != now.chosen.0.is_some()
        || copies(&before) != copies(&now)
    {
        editor_modes::refresh_panel();
        return;
    }
    // SAFETY: per the contract.
    let panel = panel.or_else(|| unsafe {
        let found = game_panel.of(editor)?;
        let found = WeakObject::new(found);
        SHOWN.lock().unwrap_or_else(PoisonError::into_inner).panel =
            Some((WeakObject::new(editor), found));
        Some(found)
    });
    if let Some(panel) = panel.and_then(|panel| panel.get_live()) {
        // SAFETY: per the contract; a live panel, no lock held.
        unsafe { game_panel.refresh(panel) };
    }
}

/// A switch of fast editing's, on or off.
struct Switch {
    get: fn() -> bool,
    set: fn(bool),
}

impl Check for Switch {
    fn checked(&self) -> bool {
        (self.get)()
    }

    fn set_checked(&self, checked: bool) {
        (self.set)(checked);
        changed_by_panel();
        BAR_CHANGED.store(true, Ordering::Relaxed);
    }
}

static GRID_ON: Switch = Switch {
    get: grid::is_on,
    set: |on| grid::change(|grid| grid.enabled = on),
};

/// One of the grid's steps.
struct GridStep {
    get: fn(&grid::Snapping) -> f32,
    set: fn(&mut grid::Snapping, f32),
    range: (f32, f32),
    limit: (f32, f32),
    unit: Unit,
}

static GRID_DISTANCE: GridStep = GridStep {
    get: |grid| grid.distance,
    set: |grid, distance| grid.distance = distance,
    range: (0.0, 100.0),
    limit: (0.0, 1000.0),
    unit: Unit::Distance,
};

static GRID_ANGLE: GridStep = GridStep {
    get: |grid| grid.angle,
    set: |grid, angle| grid.angle = angle,
    range: (0.0, 90.0),
    limit: (0.0, 180.0),
    unit: Unit::Angle,
};

impl Number for GridStep {
    fn values(&self) -> Vec<f32> {
        vec![(self.get)(&grid::settings())]
    }

    fn set_values(&self, values: &[f32]) {
        if let Some(&value) = values.first() {
            grid::change(|grid| (self.set)(grid, value.clamp(self.limit.0, self.limit.1)));
            changed_by_panel();
        }
    }

    fn range(&self) -> (f32, f32) {
        self.range
    }

    fn limit(&self) -> (f32, f32) {
        self.limit
    }

    fn unit(&self) -> Unit {
        self.unit
    }
}

/// A way of a kind of piece.
struct WayList<T: 'static> {
    all: &'static [T],
    name: fn(T) -> &'static str,
    get: fn(&Ways) -> T,
    set: fn(&mut Ways, T),
}

static EDGE_WAY: WayList<EdgeWay> = WayList {
    all: &EdgeWay::ALL,
    name: EdgeWay::name,
    get: |ways| ways.edge,
    set: |ways, way| ways.edge = way,
};

static FACE_ARRAY: WayList<FaceArray> = WayList {
    all: &FaceArray::ALL,
    name: FaceArray::name,
    get: |ways| ways.array.face,
    set: |ways, way| ways.array.face = way,
};

static EDGE_ARRAY: WayList<EdgeArray> = WayList {
    all: &EdgeArray::ALL,
    name: EdgeArray::name,
    get: |ways| ways.array.edge,
    set: |ways, way| ways.array.edge = way,
};

static FACE_SHAPE: WayList<FaceShape> = WayList {
    all: &FaceShape::ALL,
    name: FaceShape::name,
    get: |ways| ways.shapes.face,
    set: |ways, way| ways.shapes.face = way,
};

static EDGE_SHAPE: WayList<EdgeShape> = WayList {
    all: &EdgeShape::ALL,
    name: EdgeShape::name,
    get: |ways| ways.shapes.edge,
    set: |ways, way| ways.shapes.edge = way,
};

static CORNER_SHAPE: WayList<CornerShape> = WayList {
    all: &CornerShape::ALL,
    name: CornerShape::name,
    get: |ways| ways.shapes.corner,
    set: |ways, way| ways.shapes.corner = way,
};

static USE_CONSTRAINTS: Switch = Switch {
    get: key_mode::constraints,
    set: key_mode::set_constraints,
};

static CHOSEN_ENABLED: Switch = Switch {
    get: || constraints::chosen_enabled().unwrap_or(false),
    set: |on| {
        constraints::set_chosen_enabled(on);
    },
};

/// Whether the chosen points are relative or global.
struct PointKind;

static POINT_KIND: PointKind = PointKind;

impl List for PointKind {
    fn items(&self) -> Vec<String> {
        vec!["Relative".into(), "Global".into()]
    }

    fn chosen(&self) -> usize {
        usize::from(constraints::chosen_relative() == Some(false))
    }

    fn choose(&self, index: usize) -> bool {
        // Done at the editor's next tick, which knows the bricks.
        constraint_tool::ask(constraint_tool::Ask::Relative(index == 0));
        true
    }
}

/// Buttons making the copies laid out or dropping them: none stays chosen.
struct CopyButtons;

static COPY_BUTTONS: CopyButtons = CopyButtons;

impl List for CopyButtons {
    fn items(&self) -> Vec<String> {
        vec!["Make copies".into(), "Cancel".into()]
    }

    fn chosen(&self) -> usize {
        2
    }

    fn choose(&self, index: usize) -> bool {
        // Done at the editor's next tick.
        array_tool::ask(match index {
            0 => Ask::Make,
            1 => Ask::Drop,
            _ => return false,
        });
        true
    }
}

/// Buttons taking constraints away: none stays chosen (the chosen index is past them).
struct ConstraintButtons;

static CONSTRAINT_BUTTONS: ConstraintButtons = ConstraintButtons;

impl List for ConstraintButtons {
    fn items(&self) -> Vec<String> {
        vec![
            "Delete chosen".into(),
            format!("Clear all ({})", constraints::count()),
        ]
    }

    fn chosen(&self) -> usize {
        2
    }

    fn choose(&self, index: usize) -> bool {
        match index {
            0 => {
                constraints::remove_chosen();
            }
            1 => constraints::clear(),
            _ => return false,
        }
        // The count changed: the next tick updates the rows.
        true
    }
}

impl<T: Copy + PartialEq + Sync> List for WayList<T> {
    fn items(&self) -> Vec<String> {
        self.all
            .iter()
            .map(|&way| capitalized((self.name)(way)))
            .collect()
    }

    fn chosen(&self) -> usize {
        let now = (self.get)(&ways::current());
        self.all.iter().position(|&way| way == now).unwrap_or(0)
    }

    fn choose(&self, index: usize) -> bool {
        let Some(&way) = self.all.get(index) else {
            return false;
        };
        ways::change(|ways| (self.set)(ways, way));
        changed_by_panel();
        true
    }
}

fn capitalized(name: &str) -> String {
    let mut chars = name.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// A value of the copies laid out: a handle's (without any, what the next ones start with).
struct HandleNumber {
    handle: Handle,
    without: fn(&array_tool::Options) -> f64,
    /// Sets what the next ones start with.
    prepare: fn(&mut array_tool::Options, f64),
    range: (f32, f32),
    limit: (f32, f32),
    unit: Unit,
}

const MOST: f32 = MOST_COPIES as f32;

const fn count_of(index: usize) -> HandleNumber {
    HandleNumber {
        handle: Handle::End(index),
        without: |_| 0.0,
        prepare: |_, _| {},
        range: (1.0, 20.0),
        limit: (0.0, MOST),
        unit: Unit::Integer,
    }
}

const fn gap_of(index: usize) -> HandleNumber {
    HandleNumber {
        handle: Handle::Gap(index),
        without: |options| options.gap,
        prepare: |options, gap| options.gap = gap,
        range: (-100.0, 500.0),
        limit: (-10_000.0, 10_000.0),
        unit: Unit::Distance,
    }
}

static COUNT: HandleNumber = count_of(0);
static COUNT_ACROSS: HandleNumber = count_of(1);
static GAP: HandleNumber = gap_of(0);
static GAP_ACROSS: HandleNumber = gap_of(1);

static RING_ANGLE: HandleNumber = HandleNumber {
    handle: Handle::Gap(0),
    without: |_| 0.0,
    prepare: |_, _| {},
    range: (-180.0, 180.0),
    limit: (-180.0, 180.0),
    unit: Unit::Angle,
};

static RING_RADIUS: HandleNumber = HandleNumber {
    handle: Handle::Center,
    without: |_| 0.0,
    prepare: |_, _| {},
    range: (0.0, 1000.0),
    limit: (0.0, 100_000.0),
    unit: Unit::Distance,
};

static RISE: HandleNumber = HandleNumber {
    handle: Handle::Rise,
    without: |options| options.steps.rise,
    prepare: |options, rise| options.steps.rise = rise,
    range: (-200.0, 200.0),
    limit: (-10_000.0, 10_000.0),
    unit: Unit::Distance,
};

static TWIST: HandleNumber = HandleNumber {
    handle: Handle::Twist,
    without: |options| options.steps.twist,
    prepare: |options, twist| options.steps.twist = twist,
    range: (-180.0, 180.0),
    limit: (-360.0, 360.0),
    unit: Unit::Angle,
};

impl Number for HandleNumber {
    fn values(&self) -> Vec<f32> {
        let value = match array_tool::placed_layout().and_then(|layout| layout.value(self.handle)) {
            Some(HandleValue::Count(count)) => count as f64,
            Some(HandleValue::Length(value) | HandleValue::Angle(value)) => value,
            None => (self.without)(&array_tool::options()),
        };
        vec![value as f32]
    }

    fn set_values(&self, values: &[f32]) {
        let Some(&value) = values.first() else {
            return;
        };
        let (low, high) = self.limit;
        let value = f64::from(value.clamp(low, high));
        if array_tool::placed_layout().is_some() {
            array_tool::set_value(
                self.handle,
                match self.unit {
                    Unit::Integer => HandleValue::Count(value.round() as usize),
                    Unit::Angle => HandleValue::Angle(value),
                    _ => HandleValue::Length(value),
                },
            );
        } else {
            array_tool::change_options(|options| (self.prepare)(options, value));
        }
        changed_by_panel();
    }

    fn range(&self) -> (f32, f32) {
        self.range
    }

    fn limit(&self) -> (f32, f32) {
        self.limit
    }

    fn unit(&self) -> Unit {
        self.unit
    }
}

/// One of the arrays' options.
struct ArrayNumber {
    get: fn(&array_tool::Options) -> f64,
    set: fn(&mut array_tool::Options, f64),
    range: (f32, f32),
    limit: (f32, f32),
    unit: Unit,
}

static GROW: ArrayNumber = ArrayNumber {
    get: |options| options.steps.grow,
    set: |options, value| options.steps.grow = value,
    range: (-0.5, 1.0),
    limit: (-0.9, 10.0),
    unit: Unit::Percent,
};

impl Number for ArrayNumber {
    fn values(&self) -> Vec<f32> {
        vec![(self.get)(&array_tool::options()) as f32]
    }

    fn set_values(&self, values: &[f32]) {
        let Some(&value) = values.first() else {
            return;
        };
        let (low, high) = self.limit;
        let value = f64::from(value.clamp(low, high));
        array_tool::change_options(|options| (self.set)(options, value));
        changed_by_panel();
    }

    fn range(&self) -> (f32, f32) {
        self.range
    }

    fn limit(&self) -> (f32, f32) {
        self.limit
    }

    fn unit(&self) -> Unit {
        self.unit
    }
}
