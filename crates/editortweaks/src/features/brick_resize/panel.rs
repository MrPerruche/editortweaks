//! The Fast Edit panel (`docs/fast-edit-mode.md`, "The Fast Edit panel"): in the Fast Edit mode the
//! editor's side panel is the mode's own, whatever is selected. Nothing of the editor's settings or
//! the selection's properties shows there; the panel holds the mode's switches:
//!
//! - **Fast Edit**: the tool (the submode, as the bar's right side), snapping and models (as Space
//!   and Tab switch them), and mirroring (the editor's, which fast editing follows);
//! - **Ways**: how each kind of piece drags in the tool chosen (as Ctrl + the wheel over it);
//! - **Copies** (Copy/Array): the gap between copies (as the wheel during a drag), and how copies
//!   change step by step: rising, twisting, growing;
//! - **Constraints** (in that tool, or while there are some): whether they count, how many, taking
//!   the last one or all away;
//! - **Fast editing settings**: what snapping snaps to and the rest of the mode's settings (also in
//!   the game's options).
//!
//! How: the mode says the panel doesn't show the selection (`editor_modes`, the default mode's
//! `ShouldShowSelectionProperties`), so the editor lists its settings there, which these rows
//! replace while in the mode (`settings_list::replace`). When a key changes what a row shows, the
//! panel updates its rows ([`after_tick`]); when the tool changes, it lists them again (each tool has
//! its own ways).

use std::sync::{Mutex, OnceLock, PoisonError};

use brickrust::ue::coreuobject::UObjectBase;
use fast_geometry::array::Steps;

use super::array_tool::{self, EdgeArray, FaceArray};
use super::constraints::{self, CornerShape, EdgeShape, FaceShape};
use super::ways::{self, EdgeWay, Ways};
use super::{SETTINGS, is_fast_editing, key_mode};
use crate::features::editor_modes::{self, Submode};
use crate::features::settings_list;
use crate::framework::settings::Setting;
use crate::game::editor_panel::{self, EditorPanel};
use crate::game::editor_settings::{self, EditorSettings};
use crate::game::property_reflection::{Check, List, Number, Unit, Value};
use crate::game::weak_object::WeakObject;
use crate::prelude::*;

/// What the side panel asks the settings list for when it shows the editor's settings.
const EDITOR_SETTINGS: &str = "Properties.Editor";

/// The tools of the panel's list, in the bar's order.
const TOOLS: [(Submode, &str); 5] = [
    (Submode::Resize, "Resize"),
    (Submode::Move, "Move"),
    (Submode::Bridge, "Bridge"),
    (Submode::Array, "Copy/Array"),
    (Submode::Constraints, "Constraints"),
];

struct Kit {
    panel: EditorPanel,
    settings: Option<EditorSettings>,
}

static KIT: OnceLock<Kit> = OnceLock::new();

/// Lists the panel's rows in the mode (see the module's doc). After engine init.
pub fn install() -> Result<(), String> {
    let kit = Kit {
        panel: editor_panel::find()?,
        settings: editor_settings::find()
            .inspect_err(|reason| log!("the Fast Edit panel has no mirroring row: {reason}"))
            .ok(),
    };
    let mirroring = kit.settings.is_some();
    let _ = KIT.set(kit);
    let row = |key: &str, name: &str, description: &str, value: Value| {
        settings_list::row(&format!("FastEdit{key}"), name, description, value)
    };
    let mut fast_edit = vec![
        row(
            "Tool",
            "Tool",
            "What dragging a brick does in Fast Edit (also the bar's right side).",
            Value::List(&TOOL),
        )?,
        row(
            "Snapping",
            "Snapping",
            "Snap to other bricks' corners, edges and faces (Space).",
            Value::Check(&SNAPPING),
        )?,
        row(
            "Models",
            "Use models",
            "Point at and snap to bricks' models instead of their boxes (Tab).",
            Value::Check(&MODELS),
        )?,
    ];
    if mirroring {
        fast_edit.push(settings_list::row_named(
            "EditorMirrorAxis",
            "Mirroring",
            "The editor's automatic mirroring: off, or across the X, Y or Z axis. Fast Edit's changes reach the mirrored bricks.",
            Value::List(&MIRRORING),
        )?);
    }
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
            "What clicking a face makes (Ctrl + wheel over one): its plane, or the brick's box (its surface).",
            Value::List(&FACE_SHAPE),
        )?
        .when(in_constraints),
        row(
            "EdgeShape",
            "Edges",
            "What clicking an edge makes (Ctrl + wheel over one): its line, or the cylinder about the brick's middle along it.",
            Value::List(&EDGE_SHAPE),
        )?
        .when(in_constraints),
        row(
            "CornerShape",
            "Corners",
            "What clicking a corner makes (Ctrl + wheel over one): the point, or the ball in the brick's box.",
            Value::List(&CORNER_SHAPE),
        )?
        .when(in_constraints),
    ];
    let shows_constraints = || in_constraints() || !constraints::made().is_empty();
    let constraint_rows = vec![
        row(
            "UseConstraints",
            "Use constraints",
            "Keep what moving, resizing and copying drag on the constraints made (off: they're kept, drawn faint).",
            Value::Check(&USE_CONSTRAINTS),
        )?
        .when(shows_constraints),
        row(
            "Constraints",
            "Constraints",
            "Take the last constraint made away, or all of them.",
            Value::List(&CONSTRAINT_BUTTONS),
        )?
        .when(shows_constraints),
    ];
    let in_array = || editor_modes::submode() == Submode::Array;
    let copies = vec![
        row(
            "Gap",
            "Gap",
            "The gap between copies of rows and grids (the wheel during a drag); negative overlaps them.",
            Value::Number(&GAP),
        )?
        .when(in_array),
        row(
            "Rise",
            "Rise per copy",
            "How far each copy rises from the one before, along the row (or the ring's axis: a helix).",
            Value::Number(&RISE),
        )?
        .when(in_array),
        row(
            "Twist",
            "Twist per copy",
            "How much each copy turns from the one before, about the row's direction (or the ring's axis).",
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
    ];
    let settings = SETTINGS[0]
        .settings
        .iter()
        .map(|&setting: &Setting| settings_list::setting_row(setting))
        .collect::<Result<Vec<_>, _>>()?;
    settings_list::replace(
        EDITOR_SETTINGS,
        vec![
            ("Fast Edit", fast_edit),
            ("Ways", ways),
            ("Copies", copies),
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
    edge: EdgeWay,
    face_array: FaceArray,
    edge_array: EdgeArray,
    gap: f64,
    steps: Steps,
    shapes: constraints::ShapeWays,
    constraints: usize,
    constraints_used: bool,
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
        edge,
        face_array: array.face,
        edge_array: array.edge,
        gap: options.gap,
        steps: options.steps,
        shapes,
        constraints: constraints::made().len(),
        constraints_used: constraints::is_used(),
    }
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
    let Some(kit) = KIT.get() else {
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
    if before == now {
        return;
    }
    // Rows that show or not: listed again.
    let constraints_shown = |look: &Look| look.constraints > 0;
    if before.submode != now.submode || constraints_shown(&before) != constraints_shown(&now) {
        editor_modes::refresh_panel();
        return;
    }
    // SAFETY: per the contract.
    let panel = panel.or_else(|| unsafe {
        let found = kit.panel.of(editor)?;
        let found = WeakObject::new(found);
        SHOWN.lock().unwrap_or_else(PoisonError::into_inner).panel =
            Some((WeakObject::new(editor), found));
        Some(found)
    });
    if let Some(panel) = panel.and_then(|panel| panel.get_live()) {
        // SAFETY: per the contract; a live panel, no lock held.
        unsafe { kit.panel.refresh(panel) };
    }
}

/// The Fast Edit tool.
struct Tool;

static TOOL: Tool = Tool;

impl List for Tool {
    fn items(&self) -> Vec<String> {
        TOOLS.map(|(_, name)| name.to_owned()).to_vec()
    }

    fn chosen(&self) -> usize {
        let now = editor_modes::submode();
        TOOLS.iter().position(|&(tool, _)| tool == now).unwrap_or(0)
    }

    fn choose(&self, index: usize) -> bool {
        let Some(&(tool, _)) = TOOLS.get(index) else {
            return false;
        };
        editor_modes::set_submode(tool);
        // Its own rows: listed again at the next tick, as for a change by the bar.
        true
    }

    fn dropdown(&self) -> bool {
        true
    }
}

/// Snapping or models: Fast Edit's switches on keys.
struct Switch {
    get: fn() -> bool,
    set: fn(bool),
}

static SNAPPING: Switch = Switch {
    get: key_mode::snapping,
    set: key_mode::set_snapping,
};

static MODELS: Switch = Switch {
    get: key_mode::models,
    set: key_mode::set_models,
};

impl Check for Switch {
    fn checked(&self) -> bool {
        (self.get)()
    }

    fn set_checked(&self, checked: bool) {
        (self.set)(checked);
        changed_by_panel();
    }
}

/// The editor's automatic mirroring, as the game's row (and `compact_panel`'s) shows it.
struct Mirroring;

static MIRRORING: Mirroring = Mirroring;

impl List for Mirroring {
    fn items(&self) -> Vec<String> {
        ["Off", "X", "Y", "Z"].map(str::to_owned).to_vec()
    }

    fn chosen(&self) -> usize {
        // SAFETY: the panel lists rows on the game thread.
        KIT.get()
            .and_then(|kit| kit.settings.as_ref())
            .and_then(|settings| unsafe { settings.mirror() })
            .map_or(0, usize::from)
    }

    fn choose(&self, index: usize) -> bool {
        let Some(settings) = KIT.get().and_then(|kit| kit.settings.as_ref()) else {
            return false;
        };
        let axis = match index {
            0 => None,
            1..=3 => Some(index as u8),
            _ => return false,
        };
        // SAFETY: the panel changes rows on the game thread.
        unsafe { settings.set_mirror(axis) };
        true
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
    get: constraints::is_used,
    set: constraints::set_used,
};

/// Buttons taking constraints away: none stays chosen (the chosen index is past them).
struct ConstraintButtons;

static CONSTRAINT_BUTTONS: ConstraintButtons = ConstraintButtons;

impl List for ConstraintButtons {
    fn items(&self) -> Vec<String> {
        let made = constraints::made();
        let last = made.last().map_or_else(
            || "Remove last".to_owned(),
            |shape| format!("Remove {}", shape.name().to_lowercase()),
        );
        vec![last, format!("Clear all ({})", made.len())]
    }

    fn chosen(&self) -> usize {
        2
    }

    fn choose(&self, index: usize) -> bool {
        match index {
            0 => constraints::remove_last(),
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

/// One of the arrays' options.
struct ArrayNumber {
    get: fn(&array_tool::Options) -> f64,
    set: fn(&mut array_tool::Options, f64),
    range: (f32, f32),
    limit: (f32, f32),
    unit: Unit,
}

static GAP: ArrayNumber = ArrayNumber {
    get: |options| options.gap,
    set: |options, value| options.gap = value,
    range: (-100.0, 500.0),
    limit: (-10_000.0, 10_000.0),
    unit: Unit::Distance,
};

static RISE: ArrayNumber = ArrayNumber {
    get: |options| options.steps.rise,
    set: |options, value| options.steps.rise = value,
    range: (-200.0, 200.0),
    limit: (-10_000.0, 10_000.0),
    unit: Unit::Distance,
};

static TWIST: ArrayNumber = ArrayNumber {
    get: |options| options.steps.twist,
    set: |options, value| options.steps.twist = value,
    range: (-180.0, 180.0),
    limit: (-360.0, 360.0),
    unit: Unit::Angle,
};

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
