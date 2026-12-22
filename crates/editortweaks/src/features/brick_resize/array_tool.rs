//! The Copy submode of Fast Edit (`docs/fast-edit-mode.md`, "Copy with handles"): dragging a piece
//! of a brick's box lays copies out from it. Let go, they stay a preview with handles
//! ([`fast_geometry::layout`]) until they're made (one undo step, see [`super::copies`]) by
//! [`keybinds::TYPE_LENGTH`] (Enter) or a click elsewhere, or dropped by Escape or a right click.
//! What's copied: the brick, or the whole selection if it's selected (the selection's box then
//! counts). After, the copies and what was copied are selected, so another drag copies them all (a
//! grid of rows, a 3D grid). A click that doesn't drag ([`DRAG_PIXELS`]) selects the brick.
//!
//! By piece, and its way (Ctrl + the mouse wheel over it, see [`ArrayWays`]):
//!
//! - a face: a **row** along it, the copies touching (one more each time the mouse passes the next
//!   one's middle); or **spread**: as many copies, spread evenly up to the mouse (the last one's end
//!   there);
//! - an edge: a **grid** across it (rows along both faces at the edge); or a **ring**: copies turned
//!   about the edge, the angle dragged rounded to a whole number of steps round;
//! - a corner: a grid in the plane of the two of its sides facing the camera the most.
//!
//! The handles: arrows past the last copies (how many; with the spread way, how far they reach),
//! diamonds at the first copy (the gap, a ring's angle), a ring's middle, and over and beside the
//! last copy how much each rises and twists. Each shows its value; the type key over one types it
//! exactly (`brick_resize::State::type_copies`), and the Fast Edit panel has them all.
//!
//! During a drag, the mouse wheel ([`keybinds::ARRAY_MORE`], [`keybinds::ARRAY_FEWER`]) changes
//! the second value: the gap between copies of rows and grids (by [`GAP_STEP`]), the count of
//! spreads and rings (a ring then leaves part of the way round empty). With
//! [`keybinds::BOTH_WAYS`] (Shift) held at the press, copies go both ways. While snapping, the
//! copies reach up to what the mouse snaps to rather than the mouse: a row as many as fit before
//! it, a spread with its last one's end on it; other handles go onto it.

use core::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use brickrust::ue::coreuobject::UObjectBase;
use fast_geometry::array::{self, MOST_COPIES, Placement, Steps};
use fast_geometry::layout::{
    DragSteps, Handle, HandleDrag, Keep, Layout, Pattern, Ring, Run, Track, Value,
};

use super::copies::{Batch, Source, Target};
use super::draw::{self, Drawing};
use super::geometry::{self, Bounds, Frame, Ray, Vec3};
use super::grid;
use super::parts::Part;
use super::scene::{Placed, Scene, View};
use super::snap::Snapper;
use super::{constraints, key_mode, line_label, snap, ways};
use crate::features::keybinds;
use crate::features::mouse_moves::Pointer;
use crate::game::weak_object::WeakObject;
use crate::math::{self, Quat};

/// How much a wheel step changes the gap between copies (cm): a third of the default connector
/// spacing, the smallest the game has.
pub const GAP_STEP: f64 = 10.0;

/// Up to how many boxes the preview fills their faces (more only shows their edges).
const FILLED_COPIES: usize = 24;

/// Up to how many bricks of the group each copy shows (more shows the group's box).
const SHOWN_BRICKS: usize = 8;

/// Up to how many boxes show over the view (where bricks hide them, worked out every frame); more
/// show as the engine's lines.
const MOST_SHOWN_BOXES: usize = 64;

/// How far the mouse goes (pixels) before a press is a drag: less is a click, which selects.
pub const DRAG_PIXELS: f32 = 4.0;

/// How near the mouse must be to a handle to grab it, how far off the copies the handles beside
/// them are, and how long an end's arrow is, all of which grabs it (pixels).
const HANDLE_REACH_PIXELS: f64 = 14.0;
const HANDLE_MARGIN_PIXELS: f64 = 26.0;
const ARROW_REACH_PIXELS: f64 = 60.0;

/// The smallest cosine between the mouse's ray and a grid's plane taken (rays along the plane give
/// unsteady points).
const MIN_PLANE_COSINE: f64 = 0.05;

/// How a face lays copies out.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum FaceArray {
    #[default]
    Row,
    Spread,
}

/// How an edge lays copies out.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum EdgeArray {
    #[default]
    Grid,
    Ring,
}

/// The ways of the Copy submode, by kind of piece (corners only make grids), kept in
/// [`ways::current`].
#[derive(Clone, Copy, Default)]
pub struct ArrayWays {
    pub face: FaceArray,
    pub edge: EdgeArray,
}

impl FaceArray {
    pub const ALL: [Self; 2] = [Self::Row, Self::Spread];

    pub fn name(self) -> &'static str {
        match self {
            FaceArray::Row => "row",
            FaceArray::Spread => "spread",
        }
    }
}

impl EdgeArray {
    pub const ALL: [Self; 2] = [Self::Grid, Self::Ring];

    pub fn name(self) -> &'static str {
        match self {
            EdgeArray::Grid => "grid",
            EdgeArray::Ring => "ring",
        }
    }
}

/// Whether an array is dragged: then the wheel is the array's (see [`take_wheel_steps`]).
static WHEEL_TAKEN: AtomicBool = AtomicBool::new(false);
static WHEEL_STEPS: AtomicI32 = AtomicI32::new(0);

/// Whether the wheel's keys are the array's now (the game doesn't zoom with them meanwhile).
pub fn takes_wheel() -> bool {
    WHEEL_TAKEN.load(Ordering::Relaxed)
}

/// Counts a step of the wheel's keys (+ more, - fewer) while [`takes_wheel`].
pub fn add_wheel_step(step: i32) {
    WHEEL_STEPS.fetch_add(step, Ordering::Relaxed);
}

fn take_wheel_steps() -> i32 {
    WHEEL_STEPS.swap(0, Ordering::Relaxed)
}

/// What a drag of a brick's piece lays out.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Laying {
    /// Along the group's axis `axis` (0 to 2), on its side `side`.
    Row {
        axis: usize,
        side: i8,
    },
    Spread {
        axis: usize,
        side: i8,
    },
    /// Along two axes, on their sides.
    Grid {
        axes: [usize; 2],
        sides: [i8; 2],
    },
    /// About the group's edge along `axis`, at `sides` of the two others (0 along `axis`); or
    /// `about` a constraint line (a point on it, its direction), if there was one.
    Ring {
        axis: usize,
        sides: [i8; 3],
        about: Option<(Vec3, Vec3)>,
    },
}

/// What a drag does.
// Only one drag goes on at a time, so its size doesn't matter.
#[allow(clippy::large_enum_variant)]
enum Action {
    /// Lays copies out from a brick's piece.
    LayOut {
        laying: Laying,
        both_ways: bool,
        /// Where it was grabbed (in the vehicle).
        grab: Vec3,
        /// Spreads' and rings' count, changed by the wheel from what the drag gives.
        extra: i32,
    },
    /// Drags a handle of those laid out, `off` from where the mouse grabbed it (an arrow is
    /// grabbed anywhere along it).
    Handle { drag: HandleDrag, off: Vec3 },
}

/// A drag of the submode's.
pub struct ArrayDrag {
    pub pointer: Pointer,
    action: Action,
    snapper: Snapper,
    /// Whether the mouse went far enough for a drag (see [`DRAG_PIXELS`]).
    moved: bool,
    /// The brick pressed on, and whether with Shift: what a click selects.
    pressed: Option<(WeakObject, bool)>,
}

impl Action {
    /// Drags `handle` of `layout` from where the mouse is at `view`; `None` if it hasn't it.
    fn handle(layout: &Layout, handle: Handle, view: &View) -> Option<Self> {
        let drag = HandleDrag::new(*layout, handle, margin(layout, view))?;
        let (from, track) = drag.track();
        let off = on_track(from, track, &view.ray)
            .map_or([0.0; 3], |grabbed| geometry::sub(from, grabbed));
        Some(Self::Handle { drag, off })
    }
}

/// What's copied.
struct Group {
    editor: WeakObject,
    sources: Vec<Source>,
    /// The bricks (to skip when snapping, selected after).
    objects: Vec<WeakObject>,
    /// The axes the group is laid out along (the grabbed brick's), and the group's box along them.
    frame: Frame,
    bounds: Bounds,
}

/// What arrays start with, changed by the wheel during drags, the handles and the Fast Edit panel:
/// the gap between copies of rows and grids (cm, negative: overlapping), kept for the next ones,
/// and the steps, back to none once copies are made.
#[derive(Clone, Copy)]
pub struct Options {
    pub gap: f64,
    pub steps: Steps,
}

/// The options, and the copies laid out now, shared with the Fast Edit panel (whose rows run
/// outside of the state's lock).
struct Shared {
    options: Options,
    layout: Option<Layout>,
    /// Whether the copies' gap is kept for the next ones.
    keeps_gap: bool,
    /// Whether they were let go of: they wait to be made.
    placed: bool,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    options: Options {
        gap: 0.0,
        steps: NO_STEPS,
    },
    layout: None,
    keeps_gap: true,
    placed: false,
});

const NO_STEPS: Steps = Steps {
    rise: 0.0,
    twist: 0.0,
    grow: 0.0,
};

fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The arrays' options now.
pub fn options() -> Options {
    shared().options
}

/// Changes the arrays' options, and with them the copies laid out.
pub fn change_options(change: impl FnOnce(&mut Options)) {
    let mut shared = shared();
    change(&mut shared.options);
    let options = shared.options;
    if let Some(layout) = &mut shared.layout {
        layout.steps = options.steps;
        *layout = layout.set(Handle::Gap(0), Value::Length(options.gap));
    }
}

/// The copies laid out now, if any.
pub fn layout() -> Option<Layout> {
    shared().layout
}

/// Gives `handle` of the copies laid out the exact `value`.
pub fn set_value(handle: Handle, value: Value) {
    if let Some(layout) = layout() {
        keep(Some(layout.set(handle, value)));
    }
}

/// The copies laid out and let go of, waiting to be made, if any.
pub fn placed_layout() -> Option<Layout> {
    let shared = shared();
    shared.layout.filter(|_| shared.placed)
}

/// Lays `layout` out (`None`: nothing any more), its gap and steps kept as the options.
fn keep(layout: Option<Layout>) {
    let mut shared = shared();
    shared.layout = layout;
    shared.placed &= layout.is_some();
    if let Some(layout) = layout {
        if shared.keeps_gap
            && let Some(Value::Length(gap)) = layout.value(Handle::Gap(0))
        {
            shared.options.gap = gap;
        }
        shared.options.steps = layout.steps;
    }
}

/// What the panel's buttons asked for (see [`ask`]).
static ASKED: Mutex<Option<Ask>> = Mutex::new(None);

/// What can be done with the copies laid out.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ask {
    Make,
    Drop,
}

/// Has the copies laid out made or dropped at the editor's next tick.
pub fn ask(what: Ask) {
    *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = Some(what);
}

/// The submode's state: what's copied, the drag going on, and the copies to make at the end of the
/// tick.
pub struct ArrayTool {
    /// While copies are laid out, or a press may lay them out.
    group: Option<Group>,
    pub drag: Option<ArrayDrag>,
    /// The handle under the mouse.
    pub hover: Option<Handle>,
    /// The handle whose value is typed.
    pub typing: Option<Handle>,
    /// While the right button is down over copies laid out: how far the mouse went (pixels).
    right_moved: Option<f32>,
    /// Copies to make outside the lock, and what was copied (selected with them after).
    pub order: Option<(Batch, Vec<WeakObject>)>,
}

/// What letting go of the button did.
pub enum Released {
    /// Copies are laid out, or a drag came back to none.
    Dragged,
    /// A click on this brick, with Shift or not.
    Clicked(WeakObject, bool),
}

impl ArrayTool {
    pub const fn new() -> Self {
        Self {
            group: None,
            drag: None,
            hover: None,
            typing: None,
            right_moved: None,
            order: None,
        }
    }

    /// Whether copies are laid out, waiting to be made or changed.
    pub fn is_placed(&self) -> bool {
        self.group.is_some() && self.drag.is_none() && layout().is_some()
    }

    /// Whether what's copied is still there, in the editor `editor`.
    pub fn is_of(&self, editor: *mut UObjectBase) -> bool {
        self.group.as_ref().is_none_or(|group| {
            group.editor.is(editor)
                && group
                    .objects
                    .iter()
                    .all(|object| object.get_live().is_some())
        })
    }

    /// Whether what's copied is in `scene` as it was when it was grabbed.
    pub fn is_as_left(&self, scene: &Scene) -> bool {
        let near = |a: Vec3, b: Vec3| geometry::length(geometry::sub(a, b)) < 0.01;
        self.group.as_ref().is_none_or(|group| {
            group.sources.iter().all(|source| {
                scene.bricks().iter().any(|placed| {
                    let half = core::array::from_fn(|axis| placed.bounds.extent(axis).abs() / 2.0);
                    // Two of its points: where it is and how it's turned.
                    placed.object == source.object
                        && near(source.half, half)
                        && [[0.0; 3], [100.0, 50.0, 0.0]].iter().all(|&point| {
                            near(source.frame.point(point), placed.frame.point(point))
                        })
                })
            })
        })
    }

    /// Whether there's anything to drop.
    pub fn is_idle(&self) -> bool {
        self.group.is_none()
    }

    /// Starts a drag on `part` of `grabbed` (the brick under the mouse, at `point`), copying `group`
    /// (it, or the selection with it), the mouse at `view`; `add`: with Shift. Whether it started.
    #[allow(clippy::too_many_arguments)]
    pub fn press(
        &mut self,
        editor: WeakObject,
        grabbed: &Placed,
        part: Part,
        point: Vec3,
        group: Vec<(Source, Bounds)>,
        view: &View,
        add: bool,
    ) -> bool {
        let frame = grabbed.frame;
        let Some(bounds) = group_box(&frame, &group) else {
            return false;
        };
        let fixed: Vec<usize> = part.axes().collect();
        let ways = ways::current().array;
        let laying = match *fixed.as_slice() {
            [axis] => match ways.face {
                FaceArray::Row => Laying::Row {
                    axis,
                    side: part.sides[axis],
                },
                FaceArray::Spread => Laying::Spread {
                    axis,
                    side: part.sides[axis],
                },
            },
            [first, second] => match ways.edge {
                EdgeArray::Grid => Laying::Grid {
                    axes: [first, second],
                    sides: [part.sides[first], part.sides[second]],
                },
                EdgeArray::Ring => Laying::Ring {
                    axis: 3 - first - second,
                    sides: part.sides,
                    about: constraints::ring_line(),
                },
            },
            _ => {
                // A corner: the two axes most across the view.
                let along_view = (0..3)
                    .max_by(|&a, &b| {
                        let seen =
                            |axis: usize| geometry::dot(view.ray.direction, frame.axes[axis]).abs();
                        seen(a).total_cmp(&seen(b))
                    })
                    .unwrap_or(2);
                let axes = [(along_view + 1) % 3, (along_view + 2) % 3];
                Laying::Grid {
                    axes,
                    sides: axes.map(|axis| part.sides[axis]),
                }
            }
        };
        let objects = group.iter().map(|(source, _)| source.object).collect();
        self.group = Some(Group {
            editor,
            sources: group.into_iter().map(|(source, _)| source).collect(),
            objects,
            frame,
            bounds,
        });
        keep(None);
        let action = Action::LayOut {
            laying,
            both_ways: keybinds::BOTH_WAYS.is_held(),
            grab: point,
            extra: 0,
        };
        self.start(action, view, Some((grabbed.object, add)));
        true
    }

    fn start(&mut self, action: Action, view: &View, pressed: Option<(WeakObject, bool)>) {
        self.typing = None;
        self.drag = Some(ArrayDrag {
            pointer: Pointer::new(view.mouse),
            action,
            snapper: Snapper::default(),
            moved: false,
            pressed,
        });
        take_wheel_steps();
        WHEEL_TAKEN.store(true, Ordering::Relaxed);
    }

    /// Finds the handle under the mouse at `view` (`None`: the mouse points at nothing).
    pub fn point(&mut self, view: Option<&View>) {
        self.hover = match (view, layout()) {
            (Some(view), Some(layout)) if self.is_placed() => handle_under(&layout, view),
            _ => None,
        };
    }

    /// A press with the mouse at `view` while copies are laid out: grabs the handle under it, else
    /// has them made.
    pub fn press_placed(&mut self, view: &View) {
        self.point(Some(view));
        let action = self
            .hover
            .and_then(|handle| Action::handle(&layout()?, handle, view));
        match action {
            Some(action) => self.start(action, view, None),
            None => self.make(),
        }
    }

    /// Follows the mouse at `view` for a frame: lays the copies out again.
    pub fn follow(&mut self, scene: &Scene, view: &View, models: bool) {
        let (Some(group), Some(drag)) = (&self.group, &mut self.drag) else {
            return;
        };
        let wheel = take_wheel_steps();
        if !drag.moved {
            let start = drag.pointer.start();
            let far = (view.mouse[0] - start[0]).hypot(view.mouse[1] - start[1]);
            if far < DRAG_PIXELS && wheel == 0 {
                return;
            }
            drag.moved = true;
        }
        let target = if key_mode::snapping() {
            let skip = |placed: &Placed| group.objects.contains(&placed.object);
            drag.snapper
                .snap(&snap::snapping(), scene, view, models, skip)
                .map(|snapped| snapped.target.point)
        } else {
            drag.snapper.stop();
            None
        };
        match &mut drag.action {
            Action::LayOut {
                laying,
                both_ways,
                grab,
                extra,
            } => {
                match laying {
                    Laying::Row { .. } | Laying::Grid { .. } => {
                        if wheel != 0 {
                            change_options(|options| {
                                options.gap += GAP_STEP * f64::from(wheel);
                            });
                        }
                    }
                    Laying::Spread { .. } | Laying::Ring { .. } => *extra += wheel,
                }
                let grabbed = Grabbed {
                    group,
                    laying: *laying,
                    grab: *grab,
                    extra: *extra,
                };
                let pattern = grabbed.lay_out(&view.ray, target, options().gap);
                // A spread's gap comes from the drag: the one chosen stays for rows.
                shared().keeps_gap = !matches!(laying, Laying::Spread { .. });
                keep(pattern.map(|pattern| group.layout(pattern, *laying, *both_ways)));
            }
            Action::Handle { drag: handle, off } => {
                let mut off = *off;
                if wheel != 0
                    && let Some(layout) = layout()
                {
                    // Goes on from there, where the mouse is now.
                    let layout = stepped(layout, handle.handle, wheel);
                    if let Some(again) = Action::handle(&layout, handle.handle, view) {
                        keep(Some(layout));
                        drag.action = again;
                    }
                    return;
                }
                let (from, track) = handle.track();
                if target.is_some() {
                    off = [0.0; 3];
                }
                let to = target.or_else(|| on_track(from, track, &view.ray));
                if let Some(to) = to {
                    let spread = ways::current().array.face == FaceArray::Spread;
                    let keeps = if spread { Keep::Count } else { Keep::Gap };
                    let steps = grid::steps();
                    let steps = DragSteps {
                        distance: steps.distance,
                        angle: steps.angle,
                    };
                    let to = geometry::add(to, off);
                    let layout = handle.to(to, target.is_some(), steps, keeps);
                    keep(Some(layout));
                }
            }
        }
    }

    /// The button went up: the copies stay laid out, or it was a click. `None` without a drag.
    pub fn release(&mut self) -> Option<Released> {
        WHEEL_TAKEN.store(false, Ordering::Relaxed);
        let drag = self.drag.take()?;
        if !drag.moved
            && let Some((object, add)) = drag.pressed
        {
            self.cancel();
            return Some(Released::Clicked(object, add));
        }
        if layout().is_none() {
            self.cancel();
        } else {
            shared().placed = true;
        }
        Some(Released::Dragged)
    }

    /// Has the copies laid out made at the end of the tick.
    pub fn make(&mut self) {
        let layout = layout();
        let group = self.group.take();
        self.cancel();
        shared().options.steps = NO_STEPS;
        let (Some(group), Some(layout)) = (group, layout) else {
            return;
        };
        let copies = placed_copies(&layout)
            .iter()
            .map(|copy| {
                group
                    .sources
                    .iter()
                    .map(|source| target(source, copy, layout.center))
                    .collect()
            })
            .collect();
        self.order = Some((
            Batch {
                sources: group.sources,
                copies,
                what: "array",
            },
            group.objects,
        ));
    }

    /// Drops the copies laid out, and the drag.
    pub fn cancel(&mut self) {
        WHEEL_TAKEN.store(false, Ordering::Relaxed);
        if layout().is_some() {
            shared().options.steps = NO_STEPS;
        }
        keep(None);
        self.group = None;
        self.drag = None;
        self.hover = None;
        self.typing = None;
        self.right_moved = None;
    }

    /// Does what the panel's buttons asked for.
    pub fn do_asked(&mut self) {
        let asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner).take();
        match asked {
            Some(Ask::Make) if self.is_placed() => self.make(),
            Some(Ask::Drop) => self.cancel(),
            _ => {}
        }
    }

    /// The right button went down over copies laid out: a click of it drops them, a drag turns
    /// the camera.
    pub fn right_pressed(&mut self) {
        self.right_moved = self.is_placed().then_some(0.0);
    }

    /// The mouse moved by `pixels`.
    pub fn mouse_moved(&mut self, [x, y]: [f32; 2]) {
        if let Some(moved) = &mut self.right_moved {
            *moved += x.hypot(y);
        }
    }

    /// The right button went up.
    pub fn right_released(&mut self) {
        if self
            .right_moved
            .take()
            .is_some_and(|moved| moved < DRAG_PIXELS)
        {
            self.cancel();
        }
    }

    /// Draws the copies laid out, the group, and the handles.
    pub fn draw(&self, drawing: &mut Drawing, view: &View) {
        let (Some(group), Some(layout)) = (&self.group, layout()) else {
            return;
        };
        drawing.outline(&group.frame, &group.bounds, draw::GHOST);
        let center = layout.center;
        let copies = placed_copies(&layout);
        let each_brick = group.sources.len() <= SHOWN_BRICKS
            && copies.len() * group.sources.len() <= MOST_SHOWN_BOXES;
        let boxes = if each_brick {
            copies.len() * group.sources.len()
        } else {
            copies.len()
        };
        let pen = match boxes {
            boxes if boxes <= FILLED_COPIES => draw::BRIDGE,
            boxes if boxes <= MOST_SHOWN_BOXES => draw::COPY,
            // Many: the engine's lines, which bricks hide by themselves.
            _ => draw::COPY_FAR,
        };
        for copy in &copies {
            if each_brick {
                for source in &group.sources {
                    let (frame, bounds) = placed_box(source, copy, center);
                    drawing.see_through_box(&frame, &bounds, pen);
                }
            } else {
                let frame = Frame::new(
                    copy.point(group.frame.origin, center),
                    quat(copy.rotation) * group.frame.rotation,
                );
                let bounds = scaled(&group.bounds, copy.scale);
                drawing.see_through_box(&frame, &bounds, pen);
            }
        }
        let dragged = self.dragged_handle();
        // Not while copies are being laid out: they'd jump about.
        if self.is_placed() || dragged.is_some() {
            for (handle, at) in layout.handles(margin(&layout, view)) {
                let lit = dragged.or(self.typing).or(self.hover) == Some(handle);
                draw_handle(drawing, &layout, handle, at, lit);
            }
        }
        if let Some(drag) = &self.drag
            && let Some(snapped) = drag.snapper.snapped()
        {
            drawing.snap_mark(
                snapped.kind.mark(),
                snapped.target.point,
                snapped.target.normal,
                drag.snapper.snapped_for().as_secs_f64(),
                draw::SNAP_POINT,
            );
        }
    }

    fn dragged_handle(&self) -> Option<Handle> {
        match &self.drag.as_ref()?.action {
            Action::Handle { drag, .. } => Some(drag.handle),
            Action::LayOut { .. } => None,
        }
    }

    /// What to write by the handles of the copies laid out, seen from `view`: the values of those
    /// that make the pattern, and of the others where they do something or the mouse is on them.
    pub fn labels(&self, view: &View) -> Vec<Label> {
        let Some(layout) = layout() else {
            return Vec::new();
        };
        if self.drag.as_ref().is_some_and(|drag| !drag.moved) && self.dragged_handle().is_none() {
            return Vec::new();
        }
        let lit = self.dragged_handle().or(self.typing).or(self.hover);
        layout
            .handles(margin(&layout, view))
            .into_iter()
            .filter_map(|(handle, at)| {
                let value = layout.value(handle)?;
                let shows = match (handle, value) {
                    (_, _) if lit == Some(handle) => true,
                    (Handle::End(_) | Handle::Center, _) => true,
                    (_, Value::Length(value) | Value::Angle(value)) => value != 0.0,
                    (_, Value::Count(_)) => true,
                };
                // Past an end's arrow.
                let at = match handle {
                    Handle::End(_) => arrow_end(&layout, handle, at, view),
                    _ => at,
                };
                shows.then(|| Label {
                    handle,
                    at,
                    text: told(&layout, handle, value),
                })
            })
            .collect()
    }
}

/// A handle's value, to write at a point (in the vehicle).
pub struct Label {
    pub handle: Handle,
    pub at: Vec3,
    pub text: String,
}

/// `value` of `handle` of `layout`, in words.
fn told(layout: &Layout, handle: Handle, value: Value) -> String {
    // SAFETY: labels are only written on the game thread, from the editor's tick.
    let length = |value: f64| unsafe { line_label::edit_text(value) };
    match (handle, value, layout.pattern) {
        (Handle::End(_), Value::Count(_), Pattern::Ring(ring)) if ring.is_full() => {
            format!("{} round", ring.count + 1)
        }
        (_, Value::Count(count), _) => {
            let both = if layout.both_ways { "2 × " } else { "" };
            format!("{both}{count} {}", copies_word(count))
        }
        (Handle::Gap(_), Value::Length(gap), _) => format!("Gap {}", length(gap)),
        (Handle::Center, Value::Length(radius), _) => format!("Radius {}", length(radius)),
        (_, Value::Length(rise), _) => format!("Rise {}", length(rise)),
        (Handle::Twist, Value::Angle(twist), _) => {
            format!("Twist {}", typed_formula::angle_text(twist))
        }
        (_, Value::Angle(step), _) => typed_formula::angle_text(step),
    }
}

/// What the text box typing `value` opens with.
///
/// # Safety
/// Game thread only.
pub unsafe fn edit_text(value: Value) -> String {
    match value {
        Value::Count(count) => count.to_string(),
        // SAFETY: per the contract.
        Value::Length(length) => unsafe { line_label::edit_text(length) },
        Value::Angle(angle) => typed_formula::angle_text(angle),
    }
}

/// The value `text` asks for, `now` being the value now; `None` if it isn't one.
///
/// # Safety
/// Game thread only.
pub unsafe fn typed(text: &str, now: Value) -> Option<Value> {
    Some(match now {
        Value::Count(now) => {
            let count = typed_formula::typed_length(text, "", now as f64)?.round();
            Value::Count(count.min(MOST_COPIES as f64) as usize)
        }
        // SAFETY: per the contract.
        Value::Length(now) => Value::Length(unsafe { line_label::typed_offset(text, now) }?),
        Value::Angle(now) => Value::Angle(typed_formula::typed_angle(text, now)?),
    })
}

/// Where `layout`'s copies go: on the constraints' surfaces, turned with them.
fn placed_copies(layout: &Layout) -> Vec<Placement> {
    let mut copies = layout.copies();
    array::onto(&mut copies, &constraints::surfaces(), layout.center);
    copies
}

/// `layout` with the wheel turned `steps` steps while `handle` is dragged: an end's gap, a gap's
/// count.
fn stepped(layout: Layout, handle: Handle, steps: i32) -> Layout {
    match handle {
        Handle::End(index) => match layout.value(Handle::Gap(index)) {
            Some(Value::Length(gap)) => layout.set(
                Handle::Gap(index),
                Value::Length(gap + GAP_STEP * f64::from(steps)),
            ),
            _ => layout,
        },
        Handle::Gap(index) => match layout.value(Handle::End(index)) {
            Some(Value::Count(count)) => layout.set(
                Handle::End(index),
                Value::Count(count.saturating_add_signed(steps as isize)),
            ),
            _ => layout,
        },
        _ => layout,
    }
}

/// How far off the copies the handles beside them are (cm), seen from `view`.
fn margin(layout: &Layout, view: &View) -> f64 {
    HANDLE_MARGIN_PIXELS * view.pixels.at(layout.center)
}

/// The end of the arrow of the end `handle` at `at`; `at` for a ring's (it has no arrow).
fn arrow_end(layout: &Layout, handle: Handle, at: Vec3, view: &View) -> Vec3 {
    match layout.track(handle) {
        Track::Line(direction) => geometry::add(
            at,
            geometry::scale(direction, ARROW_REACH_PIXELS * view.pixels.at(at)),
        ),
        Track::Plane(_) => at,
    }
}

/// The handle of `layout` under the mouse at `view`: the nearest one within reach.
fn handle_under(layout: &Layout, view: &View) -> Option<Handle> {
    layout
        .handles(margin(layout, view))
        .into_iter()
        .filter_map(|(handle, at)| {
            // All of an end's arrow grabs it.
            let point = match handle {
                Handle::End(_) => {
                    let end = arrow_end(layout, handle, at, view);
                    geometry::closest_on_segment(&view.ray, at, end)
                }
                _ => at,
            };
            let ahead = geometry::dot(geometry::sub(point, view.ray.origin), view.ray.direction);
            let pixels = geometry::ray_distance(&view.ray, point) / view.pixels.at(point);
            (ahead > 0.0 && pixels <= HANDLE_REACH_PIXELS).then_some((handle, pixels))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(handle, _)| handle)
}

/// Where the mouse's `ray` puts a handle grabbed at `from`, moving along `track`.
fn on_track(from: Vec3, track: Track, ray: &Ray) -> Option<Vec3> {
    match track {
        Track::Line(direction) => {
            let moved = geometry::closest_on_line(ray, from, direction)?;
            Some(geometry::add(from, geometry::scale(direction, moved)))
        }
        Track::Plane(normal) => {
            let distance = geometry::ray_plane(ray, from, normal, MIN_PLANE_COSINE)?;
            Some(geometry::along(ray, distance))
        }
    }
}

/// Draws `handle` of `layout` at `at`: an arrow for an end, else a chip; `lit`: under the mouse or
/// dragged.
fn draw_handle(drawing: &mut Drawing, layout: &Layout, handle: Handle, at: Vec3, lit: bool) {
    let pen = if lit { draw::PART } else { draw::BOX };
    let mark = match (handle, layout.track(handle)) {
        (Handle::End(_), Track::Line(direction)) => {
            drawing.arrow(at, direction);
            // The arrow has one color: a chip at its foot tells the mouse is on it.
            if !lit {
                return;
            }
            draw::Mark::Square
        }
        (Handle::End(_), Track::Plane(_)) => draw::Mark::Square,
        (Handle::Gap(_), _) => draw::Mark::Diamond,
        (Handle::Center, _) => draw::Mark::Plus,
        (Handle::Rise, _) => draw::Mark::Triangle,
        (Handle::Twist, _) => draw::Mark::Circle,
    };
    // Shown for long: it doesn't pop up.
    drawing.snap_mark(Some(mark), at, None, f64::MAX, pen);
}

impl Group {
    fn extent(&self, axis: usize) -> f64 {
        self.bounds.extent(axis).abs()
    }

    /// The point of the group's box at `sides` (in the vehicle).
    fn box_point(&self, sides: [i8; 3]) -> Vec3 {
        self.frame.point(self.bounds.point(sides))
    }

    /// The group's box's middle (in the vehicle).
    fn center(&self) -> Vec3 {
        self.box_point([0; 3])
    }

    /// `pattern` of the group, laid out by `laying`, with the options' steps.
    fn layout(&self, pattern: Pattern, laying: Laying, both_ways: bool) -> Layout {
        let axes = self.frame.axes;
        // Rows rise the way that's most up of their two other axes, grids out of their plane,
        // rings along their axis.
        let upward = |axis: usize| {
            let up = axes[axis][2];
            geometry::scale(axes[axis], if up < 0.0 { -1.0 } else { 1.0 })
        };
        let (rise, twist) = match (laying, pattern) {
            (Laying::Ring { .. }, Pattern::Ring(ring)) => (ring.axis, ring.axis),
            (Laying::Row { axis, side } | Laying::Spread { axis, side }, _) => {
                let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
                let up = if axes[a][2].abs() > axes[b][2].abs() {
                    a
                } else {
                    b
                };
                (upward(up), geometry::scale(axes[axis], f64::from(side)))
            }
            (Laying::Grid { axes: [a, b], .. }, _) => (upward(3 - a - b), upward(3 - a - b)),
            (Laying::Ring { axis, .. }, _) => (axes[axis], axes[axis]),
        };
        Layout {
            pattern,
            // Rings go round one way: the other way they'd meet.
            both_ways: both_ways && !matches!(pattern, Pattern::Ring(_)),
            center: self.center(),
            halves: core::array::from_fn(|axis| {
                geometry::scale(axes[axis], self.extent(axis) / 2.0)
            }),
            rise,
            twist,
            steps: options().steps,
        }
    }
}

/// A piece of the group dragged to lay copies out (see [`Action::LayOut`]).
struct Grabbed<'a> {
    group: &'a Group,
    laying: Laying,
    grab: Vec3,
    extra: i32,
}

impl Grabbed<'_> {
    /// Copies along the group's `axis`, on its `side`.
    fn run(&self, axis: usize, side: i8, count: usize, gap: f64) -> Run {
        let length = self.group.extent(axis);
        Run {
            direction: geometry::scale(self.group.frame.axes[axis], f64::from(side)),
            length,
            gap: gap.max(fast_geometry::layout::LEAST_PITCH - length),
            count,
        }
    }

    /// How far past the group's end on `side` of `axis` the mouse is along that axis: by the ray
    /// (from the grab), or a snap `target`'s point.
    fn past_end(&self, axis: usize, side: i8, ray: &Ray, target: Option<Vec3>) -> Option<f64> {
        let direction = geometry::scale(self.group.frame.axes[axis], f64::from(side));
        let mut sides = [0; 3];
        sides[axis] = side;
        let end = self.group.box_point(sides);
        let point = match target {
            Some(point) => point,
            None => on_track(self.grab, Track::Line(direction), ray)?,
        };
        Some(geometry::dot(geometry::sub(point, end), direction))
    }

    /// The pattern for the mouse's `ray` (or a snap `target`), with `gap` between copies; `None` if
    /// there are none.
    fn lay_out(&self, ray: &Ray, target: Option<Vec3>, gap: f64) -> Option<Pattern> {
        let snapped = target.is_some();
        // A row stops before a snap target: copies whose end is on it or short of it.
        let count = |past: f64, run: Run| {
            if snapped {
                let fit = ((past + 1e-6) / run.pitch()).floor().max(0.0);
                (fit as usize).min(MOST_COPIES)
            } else {
                array::count_for(past, run.length, run.gap)
            }
        };
        match self.laying {
            Laying::Row { axis, side } => {
                let past = self.past_end(axis, side, ray, target)?;
                let run = self.run(axis, side, 0, gap);
                let count = count(past, run);
                (count > 0).then_some(Pattern::Row(Run { count, ..run }))
            }
            Laying::Spread { axis, side } => {
                let past = self
                    .past_end(axis, side, ray, target)
                    .filter(|&past| past > 0.0)?;
                let length = self.group.extent(axis);
                let fit = array::count_for(past, length, 0.0).max(1) as i32;
                let count = (fit + self.extra).clamp(1, MOST_COPIES as i32) as usize;
                let gap = past / count as f64 - length;
                Some(Pattern::Row(self.run(axis, side, count, gap)))
            }
            Laying::Grid { axes, sides } => {
                let free = 3 - axes[0] - axes[1];
                let normal = self.group.frame.axes[free];
                let point = target.or_else(|| on_track(self.grab, Track::Plane(normal), ray))?;
                let runs = [0, 1].map(|index| {
                    let run = self.run(axes[index], sides[index], 0, gap);
                    let mut corner = [0; 3];
                    corner[axes[index]] = sides[index];
                    let from = self.group.box_point(corner);
                    let past = geometry::dot(geometry::sub(point, from), run.direction);
                    let count = count(past, run);
                    Run { count, ..run }
                });
                (runs[0].count + runs[1].count > 0).then_some(Pattern::Grid(runs))
            }
            Laying::Ring { axis, sides, about } => {
                // About the constraint line if there's one, else the group's edge.
                let (pivot, axis) = about
                    .unwrap_or_else(|| (self.group.box_point(sides), self.group.frame.axes[axis]));
                let point = target.or_else(|| on_track(self.grab, Track::Plane(axis), ray))?;
                let grabbed = geometry::sub(self.grab, pivot);
                let from_middle = geometry::sub(self.group.center(), pivot);
                // Grabbed on the line itself: from the group's middle.
                let degrees = array::angle_about(axis, grabbed, geometry::sub(point, pivot))
                    .or_else(|| {
                        array::angle_about(axis, from_middle, geometry::sub(point, pivot))
                    })?;
                if degrees.abs() < 1.0 {
                    return None;
                }
                let division = array::ring_division(degrees);
                let full = division as i32 - 1;
                Some(Pattern::Ring(Ring {
                    pivot,
                    axis,
                    step: 360.0 / division as f64 * degrees.signum(),
                    count: (full + self.extra).clamp(1, full) as usize,
                }))
            }
        }
    }
}

fn copies_word(count: usize) -> &'static str {
    if count == 1 { "copy" } else { "copies" }
}

fn quat([x, y, z, w]: [f64; 4]) -> Quat {
    Quat { x, y, z, w }
}

/// `bounds` grown by `factor` about its middle.
fn scaled(bounds: &Bounds, factor: f64) -> Bounds {
    if factor == 1.0 {
        return *bounds;
    }
    let middle = bounds.point([0; 3]);
    let grow = |point: Vec3| {
        geometry::add(
            middle,
            geometry::scale(geometry::sub(point, middle), factor),
        )
    };
    Bounds {
        min: grow(bounds.min),
        max: grow(bounds.max),
    }
}

/// The box of the copy `copy` of `source` (the group's middle at `center`): its frame and box.
fn placed_box(source: &Source, copy: &Placement, center: Vec3) -> (Frame, Bounds) {
    let target = target(source, copy, center);
    let size_factor = copy.scale;
    let half = |axis: usize| source.half[axis] * size_factor;
    let frame = Frame::new(target.middle, target.rotation);
    let bounds = Bounds {
        min: core::array::from_fn(|axis| -half(axis)),
        max: core::array::from_fn(half),
    };
    (frame, bounds)
}

/// Where the copy `copy` of `source` goes (the group's middle at `center`).
fn target(source: &Source, copy: &Placement, center: Vec3) -> Target {
    let middle = source.frame.point(source.middle);
    Target {
        middle: copy.point(middle, center),
        rotation: quat(copy.rotation) * source.frame.rotation,
        size: (copy.scale != 1.0)
            .then(|| source.size.map(|size| math::scale(size, copy.scale)))
            .flatten(),
    }
}

/// The box around the boxes of `group` (each in its own frame), along `frame`'s axes.
fn group_box(frame: &Frame, group: &[(Source, Bounds)]) -> Option<Bounds> {
    let mut min = [f64::MAX; 3];
    let mut max = [f64::MIN; 3];
    for (source, bounds) in group {
        for corner in 0..8 {
            let sides = [0, 1, 2].map(|axis| if corner >> axis & 1 == 1 { 1 } else { -1 });
            let local = frame.local(source.frame.point(bounds.point(sides)));
            for axis in 0..3 {
                min[axis] = min[axis].min(local[axis]);
                max[axis] = max[axis].max(local[axis]);
            }
        }
    }
    (min[0] <= max[0]).then_some(Bounds { min, max })
}
