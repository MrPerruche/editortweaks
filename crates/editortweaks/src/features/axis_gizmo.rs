//! The axis gizmo: in the bottom right corner of the editor's view (left of the side panel, above
//! the bottom bar; the top right is where the top bar's dropdowns open), the vehicle's axes as the
//! camera sees them (red X forward, green Y right, blue Z up, labelled; their negative ends smaller and
//! darker), turning with the camera. Clicking an axis end looks at the vehicle from that side, along
//! the axis, and switches to the orthographic view (`ortho_view`): +Z is the top view, +X the front.
//! Setting [`AXIS_GIZMO`] (on by default, also without its box). Player suggestion (2026-12-06), like
//! the view gizmos of 3D programs.
//!
//! - Drawn over the 3D view (`game::view_canvas`) with what the game's own UI is made of
//!   (`game::brick_border`; before 2026-12-16 plain squares and dotted lines, which looked out of
//!   place): a see-through box like its panels, and a button per axis end, in the game's red and
//!   green and its blue UI style's blue, the labels in its font. Lines (a texture of ours, with the
//!   buttons' black edge) join them in the middle. What's nearer the camera is drawn over the rest.
//!   It goes in the corner of the view's canvas: the game lays that out with its own spacing from
//!   the side panel and the bottom bar, so the box lines up with the bars' right end as the game's
//!   "Input help" does. Never over the side panel (`game::editor_panel`), which takes the mouse
//!   (first drawn at the viewport's edge, over the panel, the gizmo never got the clicks).
//! - An axis end under the mouse looks as the game's buttons do there; a left click on the box goes
//!   to the gizmo, not to the editor (`editor_buttons`, ahead of the other features' listeners;
//!   without the box, only one on an axis end does), and one on an axis end turns the camera
//!   around the point it turns around in the orthographic view, or in perspective the point in
//!   front of it as deep as the vehicle's middle (the editor's origin): it stays in the middle. For
//!   the top and bottom views, the camera keeps its heading, rounded to a quarter turn.
//! - The camera is placed as `camera_view` places it: its place through the editor
//!   (`EditorCamera::place_camera`), its angle through the controller and the editor's view target
//!   (`editor_frame`), then `ortho_view` is told (it takes the new place as a new start, still
//!   turning around the same point).
//!
//! Only this player's view changes.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::uclass::UClass;

use super::editor_buttons::{self, Button, Click, Press};
use super::{editor_frame, ortho_view};
use crate::framework::settings::{Alternative, Choice};
use crate::game::after_camera;
use crate::game::brick_border::{self, BrickBorders, Look};
use crate::game::brick_editor::{self, BrickEditor};
use crate::game::editor_camera::{self, EditorCamera};
use crate::game::editor_panel::{self, EditorPanel};
use crate::game::reflection::{self, Getter, SingleCall};
use crate::game::textures::Textures;
use crate::game::view_canvas::{self, Border, ViewCanvas};
use crate::game::viewport::{self, Viewport};
use crate::game::weak_object::WeakObject;
use crate::math::{self, Quat, Vec3};
use crate::prelude::*;

pub struct AxisGizmo;

/// How the gizmo shows, a setting: the options of [`Shows`], in order. It was on or off in 0.2's
/// first builds: those options keep the values `EditorTweaks.ini` had for them.
pub static AXIS_GIZMO: Choice = Choice::new(
    "AxisGizmo",
    "Axis gizmo",
    "The vehicle's axes in the bottom right corner of the editor's view, left of the side panel. Click an axis to look along it, in the orthographic view. No backdrop: without the gray area behind it.",
    &[
        Alternative {
            key: "False",
            name: "Off",
        },
        Alternative {
            key: "NoBackdrop",
            name: "No backdrop",
        },
        Alternative {
            key: "True",
            name: "On",
        },
    ],
    2,
);

/// The options of [`AXIS_GIZMO`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shows {
    Off,
    /// The axes without [`Part::Box`]: what's between them is the editor's, clicks too.
    NoBackdrop,
    On,
}

impl Shows {
    fn chosen() -> Self {
        match AXIS_GIZMO.get() {
            0 => Self::Off,
            1 => Self::NoBackdrop,
            _ => Self::On,
        }
    }
}

/// The gizmo's radius (to the axis ends' middles), in UI units: the game's UI is laid out for a
/// 3840x2160 screen, where its buttons are 64 pixels high.
const RADIUS: f32 = 76.0;
/// From the side panel's content to a box beside the panel: the panel's own padding, and the spacing
/// between the editor's panels (only where the canvas goes under the panel).
const PANEL_MARGIN: f32 = 6.0 + 15.0;
/// The axis ends' buttons (positive, negative), the one in the middle, and the lines' width with
/// their black edges.
const POSITIVE_SIZE: f32 = 48.0;
const NEGATIVE_SIZE: f32 = 34.0;
const HUB_SIZE: f32 = 24.0;
const LINE_WIDTH: f32 = 14.0;
/// The box around it all.
const BOX_SIZE: f32 = 2.0 * (RADIUS + POSITIVE_SIZE / 2.0 + 11.0);
/// How far around an axis end's square a click still takes it (UI units).
const SLACK: f32 = 4.0;
/// The side panel counts only if its left edge is in the view's right half (else it's laid out in
/// a way not expected, and the gizmo stays in the canvas's corner).
const PANEL_MOST_LEFT: f32 = 0.5;
/// The axes' colors (linear): the game's `Negative` red and `Positive` green, and the blue of its
/// blue UI style.
const COLORS: [[f32; 3]; 3] = [
    [0.538, 0.064, 0.041],
    [0.285, 0.5, 0.057],
    [0.091, 0.162, 0.753],
];
/// The negative ends' brightness.
const NEGATIVE_SHADE: f32 = 0.4;
/// The button's in the middle: a light version of the game's dark gray.
const HUB_COLOR: [f32; 4] = [0.13, 0.136, 0.164, 1.0];
/// A line's picture, stretched along it and colored: a white core with black edges, and see-through
/// borders that keep it smooth at any angle.
const LINE_PNG: &[u8] = include_bytes!("../../assets/axis_line.png");
/// The gizmo's draw order among the canvas's children: under our texts, marquee and tooltips.
const FIRST_ORDER: i32 = 900;
/// The labels on the positive ends.
const LABELS: [&str; 3] = ["X", "Y", "Z"];
/// In perspective, the point the camera turns around is at least this deep (cm).
const MIN_DEPTH: f64 = 200.0;
/// Not on the gizmo, or on its box but on no axis end.
const NONE: u8 = u8::MAX;
const BOX: u8 = 6;

/// What the gizmo is made of.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    Box,
    /// An axis end ([`HOVERED`]'s order).
    End(u8),
    /// The line from the middle to the positive end of an axis.
    Line(u8),
    Hub,
}

const PARTS: [Part; 11] = [
    Part::Box,
    Part::End(0),
    Part::End(1),
    Part::End(2),
    Part::End(3),
    Part::End(4),
    Part::End(5),
    Part::Line(0),
    Part::Line(1),
    Part::Line(2),
    Part::Hub,
];

/// The game code this feature uses (after engine init).
struct Game {
    canvas: ViewCanvas,
    borders: BrickBorders,
    /// For the lines' picture; `None` (logged) if not found: they're plain.
    textures: Option<Textures>,
    /// The editor's side panel, to stay left of it; `None` (logged) if not found.
    side_panel: Option<EditorPanel>,
    viewport: Viewport,
    editor: BrickEditor,
    editor_camera: EditorCamera,
    /// `AController::GetControlRotation()` and `SetControlRotation(FRotator)`: the view's angle,
    /// which the editor's camera follows.
    get_control_rotation: Getter<[f32; 3]>,
    set_control_rotation: SingleCall,
}

// SAFETY: reflection records kept for the whole game; only used on the game thread.
unsafe impl Send for Game {}
unsafe impl Sync for Game {}

static GAME: OnceLock<Game> = OnceLock::new();
/// The axis end under the mouse at the last frame: 0 to 5 (+X, -X, +Y, -Y, +Z, -Z), [`BOX`] or
/// [`NONE`].
static HOVERED: AtomicU8 = AtomicU8::new(NONE);
/// An axis end was clicked: the camera turns at the editor's next tick.
static CLICKED: AtomicU8 = AtomicU8::new(NONE);
/// The gizmo took the left button's press, so it takes its release too.
static PRESS_TAKEN: AtomicBool = AtomicBool::new(false);
static DRAWN: Mutex<Drawn> = Mutex::new(Drawn::new());

/// What's on the canvas.
struct Drawn {
    panel: Option<WeakObject>,
    /// The editor's side panel, found with the canvas.
    side_panel: Option<WeakObject>,
    /// [`PARTS`], in their order.
    parts: Vec<Border>,
    /// The draw order each was last given.
    orders: [i32; PARTS.len()],
    /// The axis end shown as under the mouse.
    focused: u8,
    visible: bool,
}

// SAFETY: weak pointers to game objects, only used on the game thread.
unsafe impl Send for Drawn {}

impl Drawn {
    const fn new() -> Self {
        Self {
            panel: None,
            side_panel: None,
            parts: Vec::new(),
            orders: [0; PARTS.len()],
            focused: NONE,
            visible: false,
        }
    }
}

impl Feature for AxisGizmo {
    fn id(&self) -> &'static str {
        "axis_gizmo"
    }

    fn on_load(&self) -> LoadResult {
        brick_editor::after_tick(after_tick)?;
        after_camera::after_camera(show)
    }

    fn on_engine_init(&self) {
        match start() {
            Ok(()) => log!("active: axis gizmo in the editor's view"),
            Err(reason) => log!("inactive: {reason}"),
        }
    }
}

fn start() -> Result<(), String> {
    let class = |name| reflection::find_class(name).ok_or(format!("class {name} not found"));
    let controller: *const UClass = class("Controller")?;
    let game = Game {
        canvas: view_canvas::find()?,
        borders: brick_border::find()?,
        textures: Textures::find()
            .inspect_err(|reason| log!("axis gizmo: plain lines ({reason})"))
            .ok(),
        side_panel: editor_panel::find()
            .inspect_err(|reason| log!("drawn in the view's corner: {reason}"))
            .ok(),
        viewport: viewport::find()?,
        editor: brick_editor::find()?,
        editor_camera: editor_camera::code().and_then(editor_camera::find)?,
        get_control_rotation: Getter::find(controller, "GetControlRotation", "StructProperty")?,
        set_control_rotation: SingleCall::find(
            controller,
            "SetControlRotation",
            "NewRotation",
            "StructProperty",
            12,
        )?,
    };
    let _ = GAME.set(game);
    editor_buttons::listen(on_button)
}

/// The left button over the gizmo: a press on an axis end asks for the turn, and any on its box goes
/// to it with its release, as with the editor's own panels.
fn on_button(press: &Press) -> bool {
    if press.button != Button::Select {
        return false;
    }
    match press.click {
        Click::Pressed => {
            let hovered = HOVERED.load(Ordering::Relaxed);
            if hovered == NONE || Shows::chosen() == Shows::Off {
                return false;
            }
            if hovered != BOX {
                CLICKED.store(hovered, Ordering::Relaxed);
            }
            PRESS_TAKEN.store(true, Ordering::Relaxed);
            true
        }
        Click::Released => PRESS_TAKEN.swap(false, Ordering::Relaxed),
    }
}

fn after_tick(editor: *mut UObjectBase, _delta: f32) {
    let Some(game) = GAME.get() else {
        return;
    };
    let clicked = CLICKED.swap(NONE, Ordering::Relaxed);
    if clicked != NONE {
        // SAFETY: the live editor ticking, on the game thread.
        unsafe { look_along(game, editor, clicked) };
    }
}

/// Shows the gizmo as the frame's camera sees it.
fn show(editor: *mut UObjectBase, _delta: f32) {
    let Some(game) = GAME.get() else {
        return;
    };
    let mut drawn = DRAWN.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: the live editor, on the game thread.
    unsafe {
        let shown = match Shows::chosen() {
            Shows::Off => false,
            shows => draw(game, editor, &mut drawn, shows == Shows::On),
        };
        if !shown {
            HOVERED.store(NONE, Ordering::Relaxed);
            if drawn.visible {
                hide(game, &mut drawn);
            }
        }
    }
}

/// Whether the axis end `index` ([`HOVERED`]'s order) is an axis's positive end.
fn is_positive(index: u8) -> bool {
    index.is_multiple_of(2)
}

/// The axis end `index` ([`HOVERED`]'s order) as a direction in the editor's space.
fn axis_end(index: u8) -> Vec3 {
    let mut direction = [0.0; 3];
    direction[usize::from(index / 2)] = if is_positive(index) { 1.0 } else { -1.0 };
    direction
}

/// The camera's forward, right and up directions in the editor's space, from its `rotation` in the
/// world (pitch, yaw, roll in degrees).
fn camera_axes(rotation: [f32; 3]) -> [Vec3; 3] {
    let turn = Quat::from_rotator(math::widen(rotation));
    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        .map(|axis| editor_frame::to_editor_space(turn.rotate(axis)))
}

/// Where the gizmo is (its middle, in the canvas's units) and how the camera looks at it
/// ([`camera_axes`]).
struct View {
    middle: [f32; 2],
    camera: [Vec3; 3],
}

/// Where a part goes: its middle, its size, and for a line how it's turned (clockwise).
struct Spot {
    middle: [f32; 2],
    size: [f32; 2],
    degrees: Option<f32>,
}

impl View {
    /// Where the axis end `index` is.
    fn end(&self, index: u8) -> [f32; 2] {
        let [_, right, up] = self.camera;
        let direction = axis_end(index);
        [
            self.middle[0] + RADIUS * math::dot(direction, right) as f32,
            self.middle[1] - RADIUS * math::dot(direction, up) as f32,
        ]
    }

    /// How near the camera `part` is, to draw nearer ones over the others: -1 to 1 for the axis
    /// ends, 0 for the middle.
    fn nearness(&self, part: Part) -> f64 {
        let of_end = |index| -math::dot(axis_end(index), self.camera[0]);
        match part {
            Part::Box => f64::NEG_INFINITY,
            Part::End(index) => of_end(index),
            Part::Line(axis) => {
                // Halfway to its end, and always under it: the line runs to the end's middle.
                let end = of_end(axis * 2);
                (end / 2.0).min(end - 0.01)
            }
            // Over the lines that barely come nearer.
            Part::Hub => 0.2,
        }
    }

    fn spot(&self, part: Part) -> Spot {
        let square = |middle, size| Spot {
            middle,
            size: [size; 2],
            degrees: None,
        };
        match part {
            Part::Box => square(self.middle, BOX_SIZE),
            Part::End(index) => square(self.end(index), end_size(index)),
            Part::Line(axis) => {
                let end = self.end(axis * 2);
                let [across, down] = [0, 1].map(|i| end[i] - self.middle[i]);
                Spot {
                    middle: [0, 1].map(|i| (self.middle[i] + end[i]) / 2.0),
                    size: [across.hypot(down), LINE_WIDTH],
                    degrees: Some(down.atan2(across).to_degrees()),
                }
            }
            Part::Hub => square(self.middle, HUB_SIZE),
        }
    }

    /// What `mouse` (the canvas's units) is on: the nearest the camera of the axis ends there, else
    /// [`BOX`] or [`NONE`].
    fn hit(&self, mouse: [f32; 2]) -> u8 {
        let within = |middle: [f32; 2], reach: f32| {
            (mouse[0] - middle[0]).abs() <= reach && (mouse[1] - middle[1]).abs() <= reach
        };
        let nearness = |index| self.nearness(Part::End(index));
        (0..BOX)
            .filter(|&index| within(self.end(index), end_size(index) / 2.0 + SLACK))
            .max_by(|&a, &b| nearness(a).total_cmp(&nearness(b)))
            .unwrap_or(if within(self.middle, BOX_SIZE / 2.0) {
                BOX
            } else {
                NONE
            })
    }
}

/// Draws the gizmo for the camera of `editor`, with its box if it has a `backdrop`, and finds the
/// axis end under the mouse. Whether it shows.
///
/// # Safety
/// `editor` must be the live editor. Game thread only.
unsafe fn draw(game: &Game, editor: *mut UObjectBase, drawn: &mut Drawn, backdrop: bool) -> bool {
    // SAFETY: per the contract; the controller is live if not null, the panel while kept.
    unsafe {
        let controller = game.editor.player_controller(editor);
        if controller.is_null() || !prepare(game, editor, controller, drawn) {
            return false;
        }
        let Some(panel) = drawn.panel.as_ref().and_then(WeakObject::get) else {
            return false;
        };
        let (Some(space), Some([width, height])) = (
            game.canvas.space(panel, controller),
            game.viewport.size(controller),
        ) else {
            return false;
        };
        // The canvas's corner, else the view's: the spacing from the bars is outside the canvas.
        let mut corner = game
            .canvas
            .local_size(panel)
            .unwrap_or_else(|| space.units([width as f32, height as f32]));
        let panel_left = side_panel_left(game, controller, drawn, width as f32)
            .map(|left| space.units([left, 0.0])[0]);
        if let Some(left) = panel_left.filter(|&left| corner[0] > left) {
            corner[0] = left - PANEL_MARGIN;
        }
        if !drawn.visible {
            log!("axis gizmo: corner at {corner:.1?}, side panel's content at {panel_left:.1?}");
        }
        let middle = corner.map(|edge| edge - BOX_SIZE / 2.0);
        let view = View {
            middle,
            camera: camera_axes(game.get_control_rotation.call(controller)),
        };

        let mouse = game
            .viewport
            .mouse(controller)
            .map(|pixel| space.units(pixel));
        let hovered = mouse
            .map(|mouse| view.hit(mouse))
            .filter(|&hit| hit != BOX || backdrop)
            .unwrap_or(NONE);
        HOVERED.store(hovered, Ordering::Relaxed);
        if drawn.focused != hovered {
            for (part, border) in PARTS.iter().zip(&drawn.parts) {
                if let Part::End(index) = *part
                    && (index == hovered || index == drawn.focused)
                {
                    game.borders.set_focused(border, index == hovered);
                }
            }
            drawn.focused = hovered;
        }

        // From the farthest from the camera to the nearest.
        let mut by_depth: [usize; PARTS.len()] = core::array::from_fn(|index| index);
        by_depth.sort_by(|&a, &b| view.nearness(PARTS[a]).total_cmp(&view.nearness(PARTS[b])));
        for (order, index) in (FIRST_ORDER..).zip(by_depth) {
            let border = &drawn.parts[index];
            if PARTS[index] == Part::Box && !backdrop {
                game.canvas.hide(border);
                continue;
            }
            if drawn.orders[index] != order {
                drawn.orders[index] = order;
                game.canvas.set_order(border, order);
            }
            let spot = view.spot(PARTS[index]);
            if let Some(degrees) = spot.degrees {
                game.canvas.set_angle(border, degrees);
            }
            let corner = [0, 1].map(|axis| spot.middle[axis] - spot.size[axis] / 2.0);
            game.canvas.place(border, corner, spot.size);
        }
        drawn.visible = true;
        true
    }
}

/// The left edge of the side panel's content (viewport pixels), as last laid out, if it's at the
/// right of the view (`width` pixels wide).
///
/// # Safety
/// `controller` must be a live player controller. Game thread only.
unsafe fn side_panel_left(
    game: &Game,
    controller: *mut UObjectBase,
    drawn: &Drawn,
    width: f32,
) -> Option<f32> {
    let side_panel = drawn.side_panel.as_ref().and_then(WeakObject::get)?;
    // SAFETY: per the contract; the panel is live (`WeakObject::get`).
    let space = unsafe { game.canvas.space(side_panel, controller) }?;
    let left = space.pixel([0.0; 2])[0];
    (left > width * PANEL_MOST_LEFT && left <= width).then_some(left)
}

/// Finds the editor's canvas (and side panel) again if it changed, and makes the gizmo's parts on
/// it. Whether they can show.
///
/// # Safety
/// `editor` must be the live editor, `controller` its live player controller. Game thread only.
unsafe fn prepare(
    game: &Game,
    editor: *mut UObjectBase,
    controller: *mut UObjectBase,
    drawn: &mut Drawn,
) -> bool {
    // SAFETY: per the contract; the panel is live (`WeakObject::get`).
    unsafe {
        let kept = drawn
            .panel
            .as_ref()
            .and_then(WeakObject::get)
            .filter(|&panel| game.canvas.shows(panel));
        let panel = match kept {
            Some(panel) => panel,
            None => {
                // A new editor widget, or the old one hidden (a menu over the editor).
                remove(game, drawn);
                let Some(panel) = game.canvas.panel(controller) else {
                    return false;
                };
                drawn.panel = Some(WeakObject::new(panel));
                drawn.side_panel = game
                    .side_panel
                    .as_ref()
                    .and_then(|side| side.of(editor))
                    .map(|side| WeakObject::new(side));
                panel
            }
        };
        let alive = drawn.parts.len() == PARTS.len()
            && drawn.parts.iter().all(|part| game.canvas.is_alive(part));
        if alive {
            return true;
        }
        let side_panel = drawn.side_panel.take();
        remove(game, drawn);
        drawn.panel = Some(WeakObject::new(panel));
        drawn.side_panel = side_panel;
        let line = game
            .textures
            .as_ref()
            .map(|textures| textures.import_buffer(editor, LINE_PNG))
            .filter(|texture| !texture.is_null());
        drawn.parts = PARTS
            .iter()
            .map_while(|&part| add(game, panel, part, line))
            .collect();
        drawn.orders = [0; PARTS.len()];
        drawn.focused = NONE;
        drawn.parts.len() == PARTS.len()
    }
}

/// Makes `part` on the canvas `panel`, hidden until placed, a line drawn with the texture `line`.
///
/// # Safety
/// `panel` must be the editor widget's live canvas, `line` a live texture. Game thread only.
unsafe fn add(
    game: &Game,
    panel: *mut UObjectBase,
    part: Part,
    line: Option<*mut UObjectBase>,
) -> Option<Border> {
    let Game {
        canvas, borders, ..
    } = game;
    // SAFETY: per the contract.
    unsafe {
        match part {
            Part::Box => borders.add(canvas, panel, Look::Panel, None),
            Part::End(index) => {
                let label = is_positive(index).then(|| LABELS[usize::from(index / 2)]);
                borders.add(canvas, panel, Look::Button(end_color(index)), label)
            }
            Part::Line(axis) => {
                let border = canvas.add_border(panel, end_color(axis * 2))?;
                if let Some(line) = line {
                    canvas.set_texture(&border, line);
                }
                Some(border)
            }
            Part::Hub => borders.add(canvas, panel, Look::Button(HUB_COLOR), None),
        }
    }
}

fn end_size(index: u8) -> f32 {
    if is_positive(index) {
        POSITIVE_SIZE
    } else {
        NEGATIVE_SIZE
    }
}

/// The color of the axis end `index`.
fn end_color(index: u8) -> [f32; 4] {
    let shade = if is_positive(index) {
        1.0
    } else {
        NEGATIVE_SHADE
    };
    let [red, green, blue] = COLORS[usize::from(index / 2)].map(|channel| channel * shade);
    [red, green, blue, 1.0]
}

/// Hides the gizmo.
///
/// # Safety
/// Game thread only.
unsafe fn hide(game: &Game, drawn: &mut Drawn) {
    // SAFETY: per the contract.
    unsafe {
        for border in &drawn.parts {
            game.canvas.hide(border);
        }
    }
    drawn.visible = false;
}

/// Takes the gizmo's parts off the canvas.
///
/// # Safety
/// Game thread only.
unsafe fn remove(game: &Game, drawn: &mut Drawn) {
    // SAFETY: per the contract.
    unsafe {
        for border in drawn.parts.drain(..) {
            game.canvas.remove(&border);
        }
    }
    drawn.panel = None;
    drawn.side_panel = None;
    drawn.visible = false;
}

/// Turns the camera of `editor` to look at the vehicle from the axis end `index`, along the axis,
/// around the point it turns around, and asks for the orthographic view.
///
/// # Safety
/// `editor` must be the live editor. Game thread only.
unsafe fn look_along(game: &Game, editor: *mut UObjectBase, index: u8) {
    // SAFETY: per the contract; the controller is live if not null; the camera's place is a
    // vector at its offset in the editor (found from the game's own code).
    unsafe {
        let controller = game.editor.player_controller(editor);
        if controller.is_null() {
            return;
        }
        let rotation = game.get_control_rotation.call(controller);
        let [forward, ..] = camera_axes(rotation);
        let location = math::widen(
            editor
                .cast::<u8>()
                .add(game.editor_camera.camera_location())
                .cast::<[f32; 3]>()
                .read_unaligned(),
        );
        // What it turns around: the orthographic view's point, else as deep as the editor's origin.
        let depth = ortho_view::pivot_depth()
            .map(f64::from)
            .unwrap_or_else(|| (-math::dot(location, forward)).max(MIN_DEPTH));
        let middle = math::add(location, math::scale(forward, depth));
        let looking = math::scale(axis_end(index), -1.0);
        let placed = math::sub(middle, math::scale(looking, depth));
        game.editor_camera
            .place_camera(editor, math::narrow(placed));

        let world = editor_frame::to_world_space(looking);
        let pitch = world[2].clamp(-1.0, 1.0).asin().to_degrees();
        let yaw = if world[0].abs() < 1e-6 && world[1].abs() < 1e-6 {
            // Straight up or down: the heading kept, to a quarter turn.
            (f64::from(rotation[1]) / 90.0).round() * 90.0
        } else {
            world[1].atan2(world[0]).to_degrees()
        };
        let turned = [pitch as f32, yaw as f32, 0.0];
        game.set_control_rotation.call(controller, turned);
        let interface = game.editor_camera.view_target_interface(editor);
        if let Some(interface) = interface.filter(|_| editor_frame::is_ready()) {
            editor_frame::set_camera_rotation(interface, turned);
        }
        ortho_view::camera_placed_around(depth as f32);
        ortho_view::request_orthographic();
        log!(
            "axis gizmo: looking along {}{} from {depth:.0} cm",
            if is_positive(index) { "-" } else { "+" },
            LABELS[usize::from(index / 2)]
        );
    }
}
