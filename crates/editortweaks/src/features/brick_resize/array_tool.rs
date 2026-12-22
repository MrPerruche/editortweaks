//! The Copy/Array submode of Fast Edit (`docs/fast-edit-mode.md`, "Round 3: Copy/Array"): dragging a
//! piece of a brick's box lays copies out from it, made on release (one undo step, see
//! [`super::copies`]). What's copied: the brick, or the whole selection if it's selected (the
//! selection's box then counts). After, the copies and what was copied are selected, so another
//! drag copies them all (a grid of rows, a 3D grid).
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
//! During the drag, the mouse wheel ([`keybinds::ARRAY_MORE`], [`keybinds::ARRAY_FEWER`]) changes
//! the second value: the gap between copies of rows and grids (by [`GAP_STEP`]), the count of
//! spreads and rings (a ring then leaves part of the way round empty). With
//! [`keybinds::BOTH_WAYS`] (Shift) held at the press, copies go both ways. While snapping, the
//! copies reach up to what the mouse snaps to rather than the mouse: a row as many as fit before
//! it, a spread with its last one's end on it. Copies can change step by step ([`Options::steps`],
//! the Fast Edit panel): rising, twisting, growing.

use core::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Mutex, PoisonError};

use fast_geometry::array::{self, MOST_COPIES, Placement, Steps};

use super::copies::{Batch, Source, Target};
use super::draw::{self, Drawing};
use super::geometry::{self, Bounds, Frame, Ray, Vec3};
use super::parts::Part;
use super::scene::{Placed, Scene, View};
use super::snap::Snapper;
use super::{constraints, key_mode, snap, ways};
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

/// The ways of the Copy/Array submode, by kind of piece (corners only make grids), kept in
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

/// Whether an array drag goes on: then the wheel is the array's (see [`take_wheel_steps`]).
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

/// What a drag lays out.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Pattern {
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

/// A drag laying out copies.
pub struct ArrayDrag {
    pub editor: WeakObject,
    pub pointer: Pointer,
    group: Vec<Source>,
    /// The bricks of the group (to skip when snapping).
    objects: Vec<WeakObject>,
    /// The axes the group is laid out along (the grabbed brick's), and the group's box along them.
    frame: Frame,
    bounds: Bounds,
    pattern: Pattern,
    both_ways: bool,
    /// Where it was grabbed (in the vehicle).
    grab: Vec3,
    /// Spreads' and rings' count, changed by the wheel from what the drag gives.
    extra: i32,
    snapper: Snapper,
    /// The copies laid out now, and what they are, in words.
    pub copies: Vec<Placement>,
    pub told: String,
}

/// What arrays keep between drags, changed by the wheel during drags and the Fast Edit panel: the
/// gap between copies of rows and grids (cm, negative: overlapping), and the steps.
#[derive(Clone, Copy)]
pub struct Options {
    pub gap: f64,
    pub steps: Steps,
}

static OPTIONS: Mutex<Options> = Mutex::new(Options {
    gap: 0.0,
    steps: Steps {
        rise: 0.0,
        twist: 0.0,
        grow: 0.0,
    },
});

/// The arrays' options now.
pub fn options() -> Options {
    *OPTIONS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Changes the arrays' options.
pub fn change_options(change: impl FnOnce(&mut Options)) {
    change(&mut OPTIONS.lock().unwrap_or_else(PoisonError::into_inner));
}

/// The submode's state: the drag going on, and the copies to make at the end of the tick.
pub struct ArrayTool {
    pub drag: Option<ArrayDrag>,
    /// Copies to make outside the lock, and what was copied (selected with them after).
    pub order: Option<(Batch, Vec<WeakObject>)>,
}

impl ArrayTool {
    pub const fn new() -> Self {
        Self {
            drag: None,
            order: None,
        }
    }

    /// Starts a drag on `part` of `grabbed` (the brick under the mouse, at `point`), copying `group`
    /// (it, or the selection with it), the mouse at `view`. Whether it started.
    pub fn press(
        &mut self,
        editor: WeakObject,
        grabbed: &Placed,
        part: Part,
        point: Vec3,
        group: Vec<(Source, Bounds)>,
        view: &View,
    ) -> bool {
        let frame = grabbed.frame;
        let Some(bounds) = group_box(&frame, &group) else {
            return false;
        };
        let fixed: Vec<usize> = part.axes().collect();
        let ways = ways::current().array;
        let pattern = match *fixed.as_slice() {
            [axis] => match ways.face {
                FaceArray::Row => Pattern::Row {
                    axis,
                    side: part.sides[axis],
                },
                FaceArray::Spread => Pattern::Spread {
                    axis,
                    side: part.sides[axis],
                },
            },
            [first, second] => match ways.edge {
                EdgeArray::Grid => Pattern::Grid {
                    axes: [first, second],
                    sides: [part.sides[first], part.sides[second]],
                },
                EdgeArray::Ring => Pattern::Ring {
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
                Pattern::Grid {
                    axes,
                    sides: axes.map(|axis| part.sides[axis]),
                }
            }
        };
        let objects = group.iter().map(|(source, _)| source.object).collect();
        self.drag = Some(ArrayDrag {
            editor,
            pointer: Pointer::new(view.mouse),
            group: group.into_iter().map(|(source, _)| source).collect(),
            objects,
            frame,
            bounds,
            pattern,
            both_ways: keybinds::BOTH_WAYS.is_held(),
            grab: point,
            extra: 0,
            snapper: Snapper::default(),
            copies: Vec::new(),
            told: String::new(),
        });
        take_wheel_steps();
        WHEEL_TAKEN.store(true, Ordering::Relaxed);
        true
    }

    /// Follows the mouse at `view` for a frame: lays the copies out again.
    pub fn follow(&mut self, scene: &Scene, view: &View, models: bool) {
        let Some(drag) = &mut self.drag else {
            return;
        };
        let wheel = take_wheel_steps();
        match drag.pattern {
            Pattern::Row { .. } | Pattern::Grid { .. } if wheel != 0 => {
                let smallest = drag.smallest_extent();
                change_options(|options| {
                    options.gap = (options.gap + GAP_STEP * f64::from(wheel)).max(-smallest);
                });
            }
            Pattern::Spread { .. } | Pattern::Ring { .. } => drag.extra += wheel,
            _ => {}
        }
        let Options { gap, steps } = options();
        let target = if key_mode::snapping() {
            let objects = &drag.objects;
            let skip = |placed: &Placed| objects.contains(&placed.object);
            drag.snapper
                .snap(&snap::snapping(), scene, view, models, skip)
                .map(|snapped| snapped.target.point)
        } else {
            drag.snapper.stop();
            None
        };
        let (mut copies, told) = drag.lay_out(&view.ray, target, gap);
        let axis = drag.main_axis();
        steps.apply(&mut copies, axis, drag.center());
        // Kept on the constraints' surfaces, turned with them.
        array::onto(&mut copies, &constraints::surfaces(), drag.center());
        drag.copies = copies;
        drag.told = told;
    }

    /// The drag ends: its copies are ordered (made at the end of the tick).
    pub fn release(&mut self) {
        WHEEL_TAKEN.store(false, Ordering::Relaxed);
        let Some(drag) = self.drag.take() else {
            return;
        };
        if drag.copies.is_empty() {
            return;
        }
        let center = drag.center();
        let copies = drag
            .copies
            .iter()
            .map(|copy| {
                drag.group
                    .iter()
                    .map(|source| target(source, copy, center))
                    .collect()
            })
            .collect();
        self.order = Some((
            Batch {
                sources: drag.group,
                copies,
                what: "array",
            },
            drag.objects,
        ));
    }

    /// Drops the drag (out of the submode, or another editor).
    pub fn cancel(&mut self) {
        WHEEL_TAKEN.store(false, Ordering::Relaxed);
        self.drag = None;
    }

    /// Draws the copies laid out, and the group.
    pub fn draw(&self, drawing: &mut Drawing) {
        let Some(drag) = &self.drag else {
            return;
        };
        drawing.outline(&drag.frame, &drag.bounds, draw::GHOST);
        let center = drag.center();
        let each_brick = drag.group.len() <= SHOWN_BRICKS
            && drag.copies.len() * drag.group.len() <= MOST_SHOWN_BOXES;
        let boxes = if each_brick {
            drag.copies.len() * drag.group.len()
        } else {
            drag.copies.len()
        };
        let pen = match boxes {
            boxes if boxes <= FILLED_COPIES => draw::BRIDGE,
            boxes if boxes <= MOST_SHOWN_BOXES => draw::COPY,
            // Many: the engine's lines, which bricks hide by themselves.
            _ => draw::COPY_FAR,
        };
        for copy in &drag.copies {
            if each_brick {
                for source in &drag.group {
                    let (frame, bounds) = placed_box(source, copy, center);
                    drawing.see_through_box(&frame, &bounds, pen);
                }
            } else {
                let frame = Frame::new(
                    copy.point(drag.frame.origin, center),
                    quat(copy.rotation) * drag.frame.rotation,
                );
                let bounds = scaled(&drag.bounds, copy.scale);
                drawing.see_through_box(&frame, &bounds, pen);
            }
        }
        if let Some(snapped) = drag.snapper.snapped() {
            drawing.mark(
                draw::Mark::Circle,
                snapped.target.point,
                draw::MARK_PIXELS,
                draw::SNAP_POINT,
            );
        }
    }

    /// Where the words telling the copies go (in the vehicle): the last copy's middle, or the grab.
    pub fn told_at(&self) -> Option<(Vec3, &str)> {
        let drag = self.drag.as_ref()?;
        let center = drag.center();
        let at = drag
            .copies
            .iter()
            .max_by_key(|copy| copy.step)
            .map_or(drag.grab, |copy| copy.point(center, center));
        Some((at, &drag.told))
    }
}

impl ArrayDrag {
    /// The group's box's middle (in the vehicle).
    fn center(&self) -> Vec3 {
        self.frame.point(self.bounds.point([0; 3]))
    }

    fn extent(&self, axis: usize) -> f64 {
        self.bounds.extent(axis).abs()
    }

    /// The smallest extent along the axes laid out along (gaps can't overlap past it).
    fn smallest_extent(&self) -> f64 {
        match self.pattern {
            Pattern::Row { axis, .. } | Pattern::Spread { axis, .. } => self.extent(axis),
            Pattern::Grid { axes, .. } => self.extent(axes[0]).min(self.extent(axes[1])),
            Pattern::Ring { .. } => 0.0,
        }
    }

    /// The direction steps rise and twist along: the row's, the ring's axis, a grid's first.
    fn main_axis(&self) -> Vec3 {
        match self.pattern {
            Pattern::Row { axis, side } | Pattern::Spread { axis, side } => {
                geometry::scale(self.frame.axes[axis], f64::from(side))
            }
            Pattern::Grid { axes, sides } => {
                geometry::scale(self.frame.axes[axes[0]], f64::from(sides[0]))
            }
            Pattern::Ring { axis, about, .. } => {
                about.map_or(self.frame.axes[axis], |(_, direction)| direction)
            }
        }
    }

    /// The point of the group's box at `sides` (in the vehicle).
    fn box_point(&self, sides: [i8; 3]) -> Vec3 {
        self.frame.point(self.bounds.point(sides))
    }

    /// How far past the group's end on `side` of `axis` the mouse is along that axis: by the ray
    /// (from the grab), or a snap `target`'s point.
    fn past_end(&self, axis: usize, side: i8, ray: &Ray, target: Option<Vec3>) -> Option<f64> {
        let direction = geometry::scale(self.frame.axes[axis], f64::from(side));
        let mut sides = [0; 3];
        sides[axis] = side;
        let end = self.box_point(sides);
        let point = match target {
            Some(point) => point,
            None => {
                let moved = geometry::closest_on_line(ray, self.grab, direction)?;
                geometry::add(self.grab, geometry::scale(direction, moved))
            }
        };
        Some(geometry::dot(geometry::sub(point, end), direction))
    }

    /// The point of the plane through the grab across `normal` the mouse (or a snap `target`) is at.
    fn on_plane(&self, normal: Vec3, ray: &Ray, target: Option<Vec3>) -> Option<Vec3> {
        if let Some(point) = target {
            return Some(point);
        }
        let distance = geometry::ray_plane(ray, self.grab, normal, MIN_PLANE_COSINE)?;
        Some(geometry::along(ray, distance))
    }

    /// The copies for the mouse's `ray` (or a snap `target`), with `gap` between them, and what
    /// they are in words.
    fn lay_out(&self, ray: &Ray, target: Option<Vec3>, gap: f64) -> (Vec<Placement>, String) {
        let both = self.both_ways;
        let snapped = target.is_some();
        // A row stops before a snap target: copies whose end is on it or short of it.
        let count = |past: f64, length: f64| {
            if snapped {
                let pitch = length + gap;
                if pitch <= 0.0 || past < 0.0 {
                    0
                } else {
                    (((past + 1e-6) / pitch).floor() as usize).min(MOST_COPIES)
                }
            } else {
                array::count_for(past, length, gap)
            }
        };
        match self.pattern {
            Pattern::Row { axis, side } => {
                let Some(past) = self.past_end(axis, side, ray, target) else {
                    return (Vec::new(), String::new());
                };
                let length = self.extent(axis);
                let count = count(past, length);
                let direction = geometry::scale(self.frame.axes[axis], f64::from(side));
                let copies = array::row(direction, length + gap, count, both);
                let told = format!("Row: {} {}", copies.len(), copies_word(copies.len()));
                (copies, with_gap(told, gap))
            }
            Pattern::Spread { axis, side } => {
                let Some(past) = self.past_end(axis, side, ray, target) else {
                    return (Vec::new(), String::new());
                };
                let length = self.extent(axis);
                if past <= 0.0 {
                    return (Vec::new(), "Spread: drag further".into());
                }
                let fit = array::count_for(past, length, 0.0).max(1) as i32;
                let count = (fit + self.extra).clamp(1, MOST_COPIES as i32) as usize;
                let direction = geometry::scale(self.frame.axes[axis], f64::from(side));
                let copies = array::spread(direction, past, count, both);
                let told = format!(
                    "Spread: {} {} over {:.0} cm",
                    copies.len(),
                    copies_word(copies.len()),
                    past
                );
                (copies, told)
            }
            Pattern::Grid { axes, sides } => {
                let free = 3 - axes[0] - axes[1];
                let Some(point) = self.on_plane(self.frame.axes[free], ray, target) else {
                    return (Vec::new(), String::new());
                };
                let past = |index: usize| {
                    let mut corner = [0; 3];
                    corner[axes[index]] = sides[index];
                    let direction =
                        geometry::scale(self.frame.axes[axes[index]], f64::from(sides[index]));
                    geometry::dot(geometry::sub(point, self.box_point(corner)), direction)
                };
                let counts = [0, 1].map(|index| count(past(index), self.extent(axes[index])));
                let directions = [0, 1].map(|index| {
                    geometry::scale(self.frame.axes[axes[index]], f64::from(sides[index]))
                });
                let pitches = [0, 1].map(|index| self.extent(axes[index]) + gap);
                let copies = array::grid(directions, pitches, counts, both);
                let across = |count: usize| if both { 2 * count + 1 } else { count + 1 };
                let told = format!(
                    "Grid: {} × {} ({} {})",
                    across(counts[0]),
                    across(counts[1]),
                    copies.len(),
                    copies_word(copies.len())
                );
                (copies, with_gap(told, gap))
            }
            Pattern::Ring { axis, sides, about } => {
                // About the constraint line if there's one, else the group's edge.
                let (pivot, direction) =
                    about.unwrap_or_else(|| (self.box_point(sides), self.frame.axes[axis]));
                let Some(point) = self.on_plane(direction, ray, target) else {
                    return (Vec::new(), String::new());
                };
                let from = geometry::sub(self.center(), pivot);
                let grabbed = geometry::sub(self.grab, pivot);
                let to = geometry::sub(point, pivot);
                let (Some(turned), Some(grab_angle)) = (
                    array::angle_about(direction, from, to),
                    array::angle_about(direction, from, grabbed),
                ) else {
                    return (Vec::new(), String::new());
                };
                // From where it was grabbed.
                let mut degrees = turned - grab_angle;
                if degrees > 180.0 {
                    degrees -= 360.0;
                } else if degrees < -180.0 {
                    degrees += 360.0;
                }
                if degrees.abs() < 1.0 {
                    return (Vec::new(), "Ring: drag round the edge".into());
                }
                let division = array::ring_division(degrees);
                let full = division as i32 - 1;
                let count = (full + self.extra).clamp(1, full) as usize;
                let step = 360.0 / division as f64 * degrees.signum();
                let copies = array::ring(pivot, direction, step, count, false);
                let told = if count as i32 == full {
                    format!("Ring: {division} round ({step:.1}°)")
                } else {
                    format!("Ring: {} of {division} ({step:.1}°)", count + 1)
                };
                (copies, told)
            }
        }
    }
}

fn copies_word(count: usize) -> &'static str {
    if count == 1 { "copy" } else { "copies" }
}

fn with_gap(told: String, gap: f64) -> String {
    if gap == 0.0 {
        told
    } else {
        format!("{told}, gap {gap:.0} cm")
    }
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
