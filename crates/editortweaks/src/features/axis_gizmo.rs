//! The axis gizmo: in the bottom right corner of the editor's view (left of the side panel, above
//! the bottom bar; the top right is where the top bar's dropdowns open), the vehicle's axes as the
//! camera sees them (red X forward, green Y right, blue Z up, labelled; their negative ends smaller and
//! faded), turning with the camera. Clicking an axis end looks at the vehicle from that side, along
//! the axis, and switches to the orthographic view (`ortho_view`): +Z is the top view, +X the front.
//! Setting [`AXIS_GIZMO`] (on by default). Player suggestion (2026-12-06), like the view gizmos of
//! 3D programs.
//!
//! - Drawn with the game's UI over the 3D view (`game::view_canvas` borders and `game::view_text`
//!   letters): a square per axis end and dotted lines from the middle to the positive ends. The
//!   view's canvas lies under the side panel (`game::editor_panel`), which takes the mouse: the
//!   gizmo goes left of the panel as last laid out, where clicks reach the editor (first drawn at
//!   the canvas's corner, over the panel, it never got them).
//! - The mouse over an axis end lightens it; a left click there goes to the gizmo, not to the
//!   editor (`editor_buttons`, ahead of the other features' listeners), and turns the camera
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
use crate::framework::settings::Toggle;
use crate::game::brick_editor::{self, BrickEditor};
use crate::game::editor_camera::{self, EditorCamera};
use crate::game::editor_panel::{self, EditorPanel};
use crate::game::reflection::{self, Getter, SingleCall};
use crate::game::view_canvas::{self, Border, ViewCanvas};
use crate::game::view_text::{self, Style, ViewText, ViewTexts};
use crate::game::viewport::{self, Viewport};
use crate::game::weak_object::WeakObject;
use crate::math::{self, Quat, Vec3};
use crate::prelude::*;

pub struct AxisGizmo;

pub static AXIS_GIZMO: Toggle = Toggle::new(
    "AxisGizmo",
    "Axis gizmo",
    "The vehicle's axes in the bottom right corner of the editor's view, left of the side panel. Click an axis to look along it, in the orthographic view.",
    true,
);

/// The gizmo's radius (to the axis ends' middles) and its distance from the view's edges, in UI
/// units (pixels at 100% UI scale).
const RADIUS: f32 = 70.0;
const MARGIN: f32 = 24.0;
/// The axis ends' squares (positive, negative) and the dots of the lines.
const POSITIVE_SIZE: f32 = 30.0;
const NEGATIVE_SIZE: f32 = 18.0;
const DOT_SIZE: f32 = 5.0;
const DOTS_PER_LINE: usize = 5;
/// The labels' font size.
const LABEL_SIZE: i32 = 13;
/// How far around an axis end's square a click still takes it (UI units).
const SLACK: f32 = 4.0;
/// The side panel counts only if its left edge is in the view's right half (else it's laid out in
/// a way not expected, and the gizmo goes in the view's corner).
const PANEL_MOST_LEFT: f32 = 0.5;
/// The axes' colors (linear), and how much a hovered end lightens toward white.
const COLORS: [[f32; 3]; 3] = [[0.85, 0.08, 0.08], [0.15, 0.65, 0.1], [0.12, 0.3, 1.0]];
const NEGATIVE_ALPHA: f32 = 0.55;
const HOVER_LIGHTEN: f32 = 0.5;
/// The labels on the positive ends.
const LABELS: [&str; 3] = ["X", "Y", "Z"];
/// In perspective, the point the camera turns around is at least this deep (cm).
const MIN_DEPTH: f64 = 200.0;
/// No axis end hovered.
const NONE: u8 = u8::MAX;

/// The game code this feature uses (after engine init).
struct Game {
    canvas: ViewCanvas,
    texts: ViewTexts,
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
/// The axis end under the mouse at the last frame: 0 to 5 (+X, -X, +Y, -Y, +Z, -Z), or [`NONE`].
static HOVERED: AtomicU8 = AtomicU8::new(NONE);
/// An axis end was clicked: the camera turns at the editor's next tick.
static CLICKED: AtomicU8 = AtomicU8::new(NONE);
/// The gizmo took the left button's press, so it takes its release too.
static PRESS_TAKEN: AtomicBool = AtomicBool::new(false);
static DRAWN: Mutex<Drawn> = Mutex::new(Drawn::new());

/// What's on the canvas: the axis ends' squares (in [`HOVERED`]'s order), the lines' dots and the
/// labels.
struct Drawn {
    panel: Option<WeakObject>,
    /// The editor's side panel, found with the canvas.
    side_panel: Option<WeakObject>,
    ends: Vec<Border>,
    dots: Vec<Border>,
    labels: Vec<ViewText>,
    /// The axis end hovered as the colors were last set (to set them again only on a change).
    colored_for: Option<u8>,
    visible: bool,
}

// SAFETY: weak pointers to game objects, only used on the game thread.
unsafe impl Send for Drawn {}

impl Drawn {
    const fn new() -> Self {
        Self {
            panel: None,
            side_panel: None,
            ends: Vec::new(),
            dots: Vec::new(),
            labels: Vec::new(),
            colored_for: None,
            visible: false,
        }
    }
}

impl Feature for AxisGizmo {
    fn id(&self) -> &'static str {
        "axis_gizmo"
    }

    fn on_load(&self) -> LoadResult {
        brick_editor::after_tick(after_tick)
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
        texts: view_text::find()?,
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

/// The left button over an axis end: the press asks for the turn, and both go to the gizmo.
fn on_button(press: &Press) -> bool {
    if press.button != Button::Select {
        return false;
    }
    match press.click {
        Click::Pressed => {
            let hovered = HOVERED.load(Ordering::Relaxed);
            if hovered == NONE || !AXIS_GIZMO.get() {
                return false;
            }
            CLICKED.store(hovered, Ordering::Relaxed);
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
    let mut drawn = DRAWN.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: the live editor ticking, on the game thread.
    unsafe {
        let clicked = CLICKED.swap(NONE, Ordering::Relaxed);
        if clicked != NONE {
            look_along(game, editor, clicked);
        }
        let shown = AXIS_GIZMO.get() && draw(game, editor, &mut drawn);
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

/// Draws the gizmo for the camera of `editor` and finds the axis end under the mouse. Whether it
/// shows.
///
/// # Safety
/// `editor` must be the live editor. Game thread only.
unsafe fn draw(game: &Game, editor: *mut UObjectBase, drawn: &mut Drawn) -> bool {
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
        let right_edge = space.units([right_edge(game, controller, drawn, width as f32), 0.0])[0];
        // The canvas's bottom (above the bottom bar), else the view's.
        let bottom_edge = game.canvas.local_size(panel).map_or_else(
            || space.units([0.0, height as f32])[1],
            |[_, height]| height,
        );
        let middle = [right_edge - MARGIN - RADIUS, bottom_edge - MARGIN - RADIUS];
        let [forward, right, up] = camera_axes(game.get_control_rotation.call(controller));
        let on_screen = |direction: Vec3| -> [f32; 2] {
            [
                middle[0] + RADIUS * math::dot(direction, right) as f32,
                middle[1] - RADIUS * math::dot(direction, up) as f32,
            ]
        };

        // The axis end under the mouse: the nearest the camera of those it's on.
        let mouse = game
            .viewport
            .mouse(controller)
            .map(|pixel| space.units(pixel));
        let hovered = mouse
            .and_then(|mouse| {
                (0..6u8)
                    .filter(|&index| {
                        let at = on_screen(axis_end(index));
                        let reach = end_size(index) / 2.0 + SLACK;
                        (mouse[0] - at[0]).abs() <= reach && (mouse[1] - at[1]).abs() <= reach
                    })
                    .min_by(|&a, &b| {
                        let depth = |index| math::dot(axis_end(index), forward);
                        depth(a).total_cmp(&depth(b))
                    })
            })
            .unwrap_or(NONE);
        HOVERED.store(hovered, Ordering::Relaxed);
        if drawn.colored_for != Some(hovered) {
            drawn.colored_for = Some(hovered);
            for (index, border) in drawn.ends.iter().enumerate() {
                game.canvas
                    .set_color(border, end_color(index as u8, hovered));
            }
        }

        for (index, border) in drawn.ends.iter().enumerate() {
            let size = end_size(index as u8);
            let at = on_screen(axis_end(index as u8));
            game.canvas
                .place(border, [at[0] - size / 2.0, at[1] - size / 2.0], [size; 2]);
        }
        for (axis, dots) in drawn.dots.chunks(DOTS_PER_LINE).enumerate() {
            let end = on_screen(axis_end(axis as u8 * 2));
            for (step, dot) in dots.iter().enumerate() {
                // Evenly between the middle and the end's square.
                let along = (step + 1) as f32 / (DOTS_PER_LINE + 1) as f32 * 0.8;
                let at = [0, 1].map(|i| middle[i] + (end[i] - middle[i]) * along);
                game.canvas.place(
                    dot,
                    [at[0] - DOT_SIZE / 2.0, at[1] - DOT_SIZE / 2.0],
                    [DOT_SIZE; 2],
                );
            }
        }
        for (axis, label) in drawn.labels.iter_mut().enumerate() {
            let at = on_screen(axis_end(axis as u8 * 2));
            game.texts.show(&game.canvas, label, at, [0.5, 0.5]);
        }
        drawn.visible = true;
        true
    }
}

/// Where the gizmo's right edge goes (viewport pixels): at the side panel's left edge, as last laid
/// out, else at the view's (`width` pixels wide).
///
/// # Safety
/// `controller` must be a live player controller. Game thread only.
unsafe fn right_edge(game: &Game, controller: *mut UObjectBase, drawn: &Drawn, width: f32) -> f32 {
    let Some(side_panel) = drawn.side_panel.as_ref().and_then(WeakObject::get) else {
        return width;
    };
    // SAFETY: per the contract; the panel is live (`WeakObject::get`).
    let left =
        unsafe { game.canvas.space(side_panel, controller) }.map(|space| space.pixel([0.0; 2])[0]);
    match left {
        Some(left) if left > width * PANEL_MOST_LEFT && left <= width => left,
        _ => width,
    }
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
        let alive = drawn.ends.len() == 6
            && drawn.dots.len() == 3 * DOTS_PER_LINE
            && drawn.labels.len() == 3
            && drawn
                .ends
                .iter()
                .chain(&drawn.dots)
                .all(|b| game.canvas.is_alive(b))
            && drawn.labels.iter().all(|l| game.texts.is_alive(l));
        if alive {
            return true;
        }
        let side_panel = drawn.side_panel.take();
        remove(game, drawn);
        drawn.panel = Some(WeakObject::new(panel));
        drawn.side_panel = side_panel;
        drawn.ends = (0..6u8)
            .map_while(|index| game.canvas.add_border(panel, end_color(index, NONE)))
            .collect();
        drawn.dots = (0..3 * DOTS_PER_LINE)
            .map_while(|index| {
                let [red, green, blue] = COLORS[index / DOTS_PER_LINE];
                game.canvas.add_border(panel, [red, green, blue, 1.0])
            })
            .collect();
        let style = Style {
            color: [1.0; 4],
            outline_color: [0.0, 0.0, 0.0, 1.0],
            size: LABEL_SIZE,
            outline: 1,
        };
        drawn.labels = LABELS
            .iter()
            .map_while(|label| {
                let mut text = game.texts.add(&game.canvas, panel, &style)?;
                game.texts.write(&mut text, label);
                Some(text)
            })
            .collect();
        drawn.colored_for = Some(NONE);
        drawn.ends.len() == 6 && drawn.dots.len() == 3 * DOTS_PER_LINE && drawn.labels.len() == 3
    }
}

fn end_size(index: u8) -> f32 {
    if is_positive(index) {
        POSITIVE_SIZE
    } else {
        NEGATIVE_SIZE
    }
}

/// The color of the axis end `index`, lightened if it's `hovered`.
fn end_color(index: u8, hovered: u8) -> [f32; 4] {
    let mut color = COLORS[usize::from(index / 2)];
    if index == hovered {
        color = color.map(|channel| channel + (1.0 - channel) * HOVER_LIGHTEN);
    }
    let alpha = if is_positive(index) {
        1.0
    } else {
        NEGATIVE_ALPHA
    };
    [color[0], color[1], color[2], alpha]
}

/// Hides the gizmo.
///
/// # Safety
/// Game thread only.
unsafe fn hide(game: &Game, drawn: &mut Drawn) {
    // SAFETY: per the contract.
    unsafe {
        for border in drawn.ends.iter().chain(&drawn.dots) {
            game.canvas.hide(border);
        }
        for label in &mut drawn.labels {
            game.texts.hide(&game.canvas, label);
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
        for border in drawn.ends.drain(..).chain(drawn.dots.drain(..)) {
            game.canvas.remove(&border);
        }
        for mut label in drawn.labels.drain(..) {
            game.texts.hide(&game.canvas, &mut label);
            if let Some(widget) = label.widget() {
                game.canvas.remove_widget(widget);
            }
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
