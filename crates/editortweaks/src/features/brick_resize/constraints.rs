//! Fast Edit's constraints (`docs/fast-edit-mode.md`, "Constraints as objects"): points, and the
//! line, plane, box, cylinder or ball they make (`fast_geometry::constraint`), which the tools keep
//! what they drag on or turn it about. The Constraints submode makes and edits them
//! ([`super::constraint_tool`]); this keeps them, for every tool. While they count (the switch
//! [`super::key_mode::constraints`], and each one's own):
//!
//! - **Move**: the bricks turn about the line or point nearest the grabbed point, or slide along the
//!   line ([`guide_at`]); without any, the grabbed point stays on the surfaces ([`surfaces`]);
//! - **Resize**: the dragged piece stays on the surfaces, and snaps to lines and points
//!   ([`snap_under`]);
//! - **Copy**: copies are kept on the surfaces, turned with them, and a ring goes round the last
//!   line instead of the brick's edge ([`ring_line`]).
//!
//! They're saved with the vehicle's references (`references::constraints`), which also undoes their
//! changes. Relative points follow their bricks here ([`update`]), also when the game undoes the
//! bricks' moves.

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::TAU;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use fast_geometry::constraint::{
    self, BrickPlace, Bricks, Form, Guide, Offset, On, Point, Timeline, Went,
};
use fast_geometry::shape::{self, Shape};
use file_compat::Unknown;
use model_io::sidecar::{self, ConstraintForm, ConstraintPoint, PointBrick};

use super::chip_image::Icon;
use super::draw::{self, Drawing, IconLook, Pen};
use super::geometry::{self, Bounds, Ray, Vec3};
use super::key_mode;
use super::parts::Part;
use super::scene::{Placed, View};
use super::snap;
use crate::features::references::constraints::{self as saved, Change};
use crate::game::undo_redo;
use crate::game::weak_object::WeakObject;

/// A constraint in the vehicle open, its relative points on the game's bricks.
pub type Made = constraint::Constraint<WeakObject>;
/// One of its points.
pub type MadePoint = Point<WeakObject>;
/// Points chosen: by constraint, then point (see [`made`]).
pub type Chosen = BTreeSet<(usize, usize)>;

/// How far a line shows past its points (cm).
const LINE_REACH: f64 = 5000.0;
/// Segments of a drawn circle.
const CIRCLE_SEGMENTS: usize = 32;
/// How near the mouse must be to a line or point for a drag to snap to it (pixels).
pub const SNAP_PIXELS: f64 = 12.0;
/// How often bricks not found are looked for again.
const RETRY: Duration = Duration::from_secs(1);

/// What a face makes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum FaceShape {
    /// A point where the mouse is, as anywhere else.
    #[default]
    Point,
    Plane,
    Box,
}

impl FaceShape {
    pub const ALL: [Self; 3] = [Self::Point, Self::Plane, Self::Box];

    pub fn name(self) -> &'static str {
        match self {
            FaceShape::Point => "point",
            FaceShape::Plane => "plane",
            FaceShape::Box => "box surface",
        }
    }
}

/// What an edge makes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum EdgeShape {
    /// A point where the mouse is, as anywhere else.
    #[default]
    Point,
    Line,
    Cylinder,
}

impl EdgeShape {
    pub const ALL: [Self; 3] = [Self::Point, Self::Line, Self::Cylinder];

    pub fn name(self) -> &'static str {
        match self {
            EdgeShape::Point => "point",
            EdgeShape::Line => "line",
            EdgeShape::Cylinder => "cylinder",
        }
    }
}

/// What a corner makes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CornerShape {
    #[default]
    Point,
    Sphere,
}

impl CornerShape {
    pub const ALL: [Self; 2] = [Self::Point, Self::Sphere];

    pub fn name(self) -> &'static str {
        match self {
            CornerShape::Point => "point",
            CornerShape::Sphere => "sphere",
        }
    }
}

/// The Constraints submode's ways, by kind of piece (kept in `ways::current`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct ShapeWays {
    pub face: FaceShape,
    pub edge: EdgeShape,
    pub corner: CornerShape,
}

impl ShapeWays {
    /// Whether clicking a piece fixing `fixed` axes (1: a face, 2: an edge, 3: a corner) places a
    /// point, rather than making a constraint of the piece.
    pub fn places_point(&self, fixed: usize) -> bool {
        match fixed {
            1 => self.face == FaceShape::Point,
            2 => self.edge == EdgeShape::Point,
            _ => self.corner == CornerShape::Point,
        }
    }
}

/// The constraints, and what's kept about them.
struct Kept {
    /// Whose they are.
    editor: Option<WeakObject>,
    list: Vec<Made>,
    /// The version of the saved ones they are (see `references::constraints`).
    version: Option<u64>,
    /// Which vehicle's they are, as counted there.
    vehicle: u64,
    /// What the file holds about each (by id) that this version of the mod doesn't know.
    unknown: BTreeMap<u32, Unknown>,
    last_id: u32,
    /// How they were at the steps of the game's undo history.
    timeline: Timeline<Vec<Made>>,
    /// When bricks that aren't there were last looked for.
    looked: Option<Instant>,
    /// The points chosen in the Constraints submode.
    chosen: Chosen,
}

// SAFETY: weak pointers, only used on the game thread (the mutex just satisfies statics).
unsafe impl Send for Kept {}

static KEPT: Mutex<Kept> = Mutex::new(Kept {
    editor: None,
    list: Vec::new(),
    version: None,
    vehicle: 0,
    unknown: BTreeMap::new(),
    last_id: 0,
    timeline: Timeline::new(),
    looked: None,
    chosen: BTreeSet::new(),
});

fn kept() -> MutexGuard<'static, Kept> {
    KEPT.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Kept {
    fn new_id(&mut self) -> u32 {
        self.last_id += 1;
        self.last_id
    }

    /// Takes the saved constraints in place of those here.
    fn take(&mut self, saved: Vec<sidecar::Constraint>) {
        self.unknown.clear();
        self.list = saved
            .into_iter()
            .map(|constraint| {
                let id = self.new_id();
                self.unknown.insert(id, constraint.unknown.clone());
                from_saved(id, constraint)
            })
            .collect();
        self.forget_missing_chosen();
    }

    fn forget_missing_chosen(&mut self) {
        let list = &self.list;
        self.chosen
            .retain(|&(of, point)| list.get(of).is_some_and(|made| point < made.points.len()));
    }

    /// Saves them, as the player's `change` or as they followed their bricks.
    fn save(&mut self, change: Change) {
        let list = self
            .list
            .iter()
            .map(|made| to_saved(made, self.unknown.get(&made.id)))
            .collect();
        saved::set(list, change);
        if change == Change::Edited {
            self.timeline.keep(self.list.clone());
        }
    }
}

fn from_saved(id: u32, saved: sidecar::Constraint) -> Made {
    let point = |saved: ConstraintPoint| Point {
        at: saved.at,
        on: saved.brick.map(|brick| On {
            class: brick.class,
            origin: brick.at,
            offset: Offset {
                share: brick.share,
                extra: brick.extra,
            },
            // Found by the next `update`.
            brick: None,
        }),
    };
    Made {
        id,
        form: match saved.form {
            ConstraintForm::Points => Form::Points,
            ConstraintForm::Box => Form::Box,
            ConstraintForm::Cylinder => Form::Cylinder,
            ConstraintForm::Ball => Form::Ball,
        },
        enabled: saved.enabled,
        points: saved.points.into_iter().map(point).collect(),
    }
}

fn to_saved(made: &Made, unknown: Option<&Unknown>) -> sidecar::Constraint {
    let point = |point: &MadePoint| ConstraintPoint {
        at: point.at,
        brick: point.on.as_ref().map(|on| PointBrick {
            class: on.class.clone(),
            at: on.origin,
            share: on.offset.share,
            extra: on.offset.extra,
        }),
    };
    sidecar::Constraint {
        form: match made.form {
            Form::Points => ConstraintForm::Points,
            Form::Box => ConstraintForm::Box,
            Form::Cylinder => ConstraintForm::Cylinder,
            Form::Ball => ConstraintForm::Ball,
        },
        enabled: made.enabled,
        points: made.points.iter().map(point).collect(),
        unknown: unknown.cloned().unwrap_or_default(),
    }
}

/// The constraints are `editor`'s: another one's are dropped (its vehicle's saved ones come with
/// the next [`update`]).
pub fn belong_to(editor: WeakObject) {
    let mut kept = kept();
    if kept.editor != Some(editor) {
        kept.editor = Some(editor);
        kept.list.clear();
        kept.chosen.clear();
        kept.version = None;
        kept.timeline.clear();
    }
}

/// Follows the saved constraints, the game's undo history and the bricks for a frame, while no
/// move or drag shows bricks elsewhere than they are. `often`: also bricks changed otherwise than
/// by a step of the history (a slider dragged).
pub fn update(bricks: &impl Bricks<WeakObject>, often: bool) {
    let mut guard = kept();
    let kept = &mut *guard;
    let changed = saved::changed_since(kept.version);
    let taken = changed.is_some();
    if let Some(changed) = changed {
        if kept.vehicle != changed.vehicle {
            kept.vehicle = changed.vehicle;
            kept.timeline.clear();
        }
        kept.take(changed.constraints);
        kept.version = Some(changed.version);
    }
    let went = kept
        .timeline
        .look(undo_redo::position(), undo_redo::steps_taken());
    let stepped = went != Went::Nowhere;
    let mut moved = false;
    if let Went::To(Some(there)) = went
        && !taken
    {
        // The bricks are as they were then: so are the points on them.
        moved = kept.list != there;
        kept.list = there;
        kept.forget_missing_chosen();
    }
    let missing = kept
        .list
        .iter()
        .flat_map(|made| &made.points)
        .any(|point| point.on.is_some() && !point.is_relative());
    let retries = missing && kept.looked.is_none_or(|last| last.elapsed() >= RETRY);
    let search = taken || stepped || retries;
    if search || often {
        moved |= constraint::follow(&mut kept.list, bricks, search);
    }
    if search {
        kept.looked = Some(Instant::now());
    }
    if moved {
        kept.save(Change::Followed);
    }
    if taken || stepped {
        let list = kept.list.clone();
        kept.timeline.keep(list);
    }
}

/// The constraints made.
pub fn made() -> Vec<Made> {
    kept().list.clone()
}

pub fn count() -> usize {
    kept().list.len()
}

/// The points chosen in the Constraints submode.
pub fn chosen() -> Chosen {
    kept().chosen.clone()
}

pub fn choose(chosen: Chosen) {
    kept().chosen = chosen;
}

/// Shows the constraints as they are while a drag changes them, without saving them.
pub fn preview(list: Vec<Made>) {
    kept().list = list;
}

/// Changes the constraints, as one step to undo.
pub fn edit<T>(change: impl FnOnce(&mut Vec<Made>, &mut Chosen) -> T) -> T {
    let mut guard = kept();
    let kept = &mut *guard;
    let result = change(&mut kept.list, &mut kept.chosen);
    kept.forget_missing_chosen();
    kept.save(Change::Edited);
    result
}

/// Adds a constraint, its points chosen.
pub fn add(mut constraint: Made) {
    let id = kept().new_id();
    constraint.id = id;
    edit(|list, chosen| {
        *chosen = whole(list.len(), &constraint).collect();
        list.push(constraint);
    });
}

/// Every point of the constraint `made`, the `of`th.
pub fn whole(of: usize, made: &Made) -> impl Iterator<Item = (usize, usize)> + use<> {
    (0..made.points.len()).map(move |point| (of, point))
}

/// Takes the chosen points away (see [`constraint::remove`]). Whether any was chosen.
pub fn remove_chosen() -> bool {
    if kept().chosen.is_empty() {
        return false;
    }
    edit(|list, chosen| constraint::remove(list, &core::mem::take(chosen)));
    true
}

/// Takes every constraint away.
pub fn clear() {
    if count() > 0 {
        edit(|list, _| list.clear());
    }
}

/// Whether the constraints with chosen points are switched on (all of them); `None` without any.
pub fn chosen_enabled() -> Option<bool> {
    let kept = kept();
    let mut of = kept.chosen.iter().map(|&(of, _)| of).peekable();
    of.peek()?;
    Some(of.all(|of| kept.list[of].enabled))
}

/// Switches the constraints with chosen points on or off. Whether there's any.
pub fn set_chosen_enabled(enabled: bool) -> bool {
    if kept().chosen.is_empty() {
        return false;
    }
    edit(|list, chosen| {
        for &(of, _) in chosen.iter() {
            list[of].enabled = enabled;
        }
    });
    true
}

/// Whether the chosen points are relative to bricks (all of them); `None` without any.
pub fn chosen_relative() -> Option<bool> {
    let kept = kept();
    let mut points = kept
        .chosen
        .iter()
        .map(|&(of, point)| &kept.list[of].points[point])
        .peekable();
    points.peek()?;
    Some(points.all(|point| point.is_relative()))
}

/// The shapes that count now, but those wholly on the brick `but` (they go with it).
fn shapes_but(but: Option<&WeakObject>) -> Vec<Shape> {
    if !key_mode::constraints() {
        return Vec::new();
    }
    let on_it = |made: &Made| {
        but.is_some()
            && (made.points.iter())
                .all(|point| point.on.as_ref().and_then(|on| on.brick.as_ref()) == but)
    };
    kept()
        .list
        .iter()
        .filter(|made| made.enabled && !on_it(made))
        .filter_map(Made::shape)
        .collect()
}

fn shapes() -> Vec<Shape> {
    shapes_but(None)
}

/// The shapes that hold what's dragged on them and copies (see [`Shape::is_surface`]).
pub fn surfaces() -> Vec<Shape> {
    shapes().into_iter().filter(Shape::is_surface).collect()
}

/// The [`surfaces`] that hold the resized brick `resized`: not its own.
pub fn surfaces_for(resized: &WeakObject) -> Vec<Shape> {
    shapes_but(Some(resized))
        .into_iter()
        .filter(Shape::is_surface)
        .collect()
}

/// The line or point a move grabbed at `at` goes about (see [`constraint::guide`]).
pub fn guide_at(at: Vec3) -> Option<Guide> {
    constraint::guide(&shapes(), at)
}

/// The line a Copy ring goes round instead of the brick's edge: the last one made, as a point on it
/// and its direction.
pub fn ring_line() -> Option<(Vec3, Vec3)> {
    shapes().iter().rev().find_map(|shape| match *shape {
        Shape::Line { point, direction } => Some((point, direction)),
        _ => None,
    })
}

/// The point of a guide nearest the mouse of `view`, and how far from the mouse it shows (pixels).
pub fn from_mouse(guide: &Guide, view: &View) -> Option<(Vec3, f64)> {
    let point = match *guide {
        Guide::Pivot(point) => point,
        Guide::Line { point, direction } => {
            let along = geometry::closest_on_line(&view.ray, point, direction)?;
            geometry::add(point, geometry::scale(direction, along))
        }
    };
    Some((point, f64::from(snap::from_mouse(view, point)?)))
}

/// The point of a guide nearest the mouse of `view`, if the mouse is on it.
pub fn on_guide(guide: &Guide, view: &View) -> Option<Vec3> {
    let (point, pixels) = from_mouse(guide, view)?;
    (pixels <= SNAP_PIXELS).then_some(point)
}

/// The point a drag of the brick `resized` snaps to on a line or point that counts, with the mouse
/// on it: points first.
pub fn snap_under(view: &View, resized: &WeakObject) -> Option<Vec3> {
    let shapes = shapes_but(Some(resized));
    let points = shapes.iter().filter_map(|shape| match *shape {
        Shape::Point(point) => Some(Guide::Pivot(point)),
        _ => None,
    });
    let lines = shapes.iter().filter_map(|shape| match *shape {
        Shape::Line { point, direction } => Some(Guide::Line { point, direction }),
        _ => None,
    });
    points.chain(lines).find_map(|guide| on_guide(&guide, view))
}

/// Where the mouse `ray` puts a point kept on `shapes`, the point held so far being `near`.
pub fn under_ray(shapes: &[Shape], ray: &Ray, near: Vec3) -> Vec3 {
    shape::under_ray(shapes, ray.origin, ray.direction, near)
}

/// Where a brick is, from its `frame` and `bounds`.
pub fn brick_place(frame: &geometry::Frame, bounds: &Bounds) -> BrickPlace {
    BrickPlace {
        origin: frame.origin,
        axes: frame.axes,
        min: bounds.min,
        max: bounds.max,
    }
}

/// The constraint clicking `part` of `placed` (a brick of `class`) makes, by the submode's `ways`,
/// its points relative to the brick; `None` where it only places a point (see
/// [`ShapeWays::places_point`]).
pub fn of_part(placed: &Placed, class: &str, part: Part, ways: ShapeWays) -> Option<Made> {
    let bounds = &placed.bounds;
    let middle = bounds.point([0; 3]);
    let half: Vec3 = core::array::from_fn(|axis| bounds.extent(axis).abs() / 2.0);
    if half.iter().any(|&half| half <= 0.0) {
        return None;
    }
    let out = |axis: usize, reach: f64| {
        let mut point = middle;
        point[axis] += reach;
        point
    };
    let fixed: Vec<usize> = part.axes().collect();
    let (form, places) = match *fixed.as_slice() {
        [axis] => match ways.face {
            FaceShape::Point => return None,
            FaceShape::Plane => {
                let mut corners = part.corners(bounds);
                // Round so that the plane faces out of the brick.
                let around = geometry::cross(
                    geometry::sub(corners[1], corners[0]),
                    geometry::sub(corners[2], corners[1]),
                );
                if around[axis] * f64::from(part.sides[axis]) < 0.0 {
                    corners.reverse();
                }
                (Form::Points, corners)
            }
            FaceShape::Box => {
                let faces = (0..3).map(|axis| out(axis, half[axis]));
                (Form::Box, [middle].into_iter().chain(faces).collect())
            }
        },
        [first, second] => {
            let along = 3 - first - second;
            match ways.edge {
                EdgeShape::Point => return None,
                EdgeShape::Line => (Form::Points, part.corners(bounds)),
                EdgeShape::Cylinder => {
                    let thin = if half[first] <= half[second] {
                        first
                    } else {
                        second
                    };
                    let ends = [-half[along], half[along]].map(|reach| out(along, reach));
                    (
                        Form::Cylinder,
                        vec![ends[0], ends[1], out(thin, half[thin])],
                    )
                }
            }
        }
        _ => match ways.corner {
            CornerShape::Point => return None,
            CornerShape::Sphere => {
                let thin = (0..3).min_by(|&a, &b| half[a].total_cmp(&half[b]))?;
                (Form::Ball, vec![middle, out(thin, half[thin])])
            }
        },
    };
    let place = brick_place(&placed.frame, bounds);
    let points = places
        .into_iter()
        .map(|local| {
            let at = placed.frame.point(local);
            Point::relative(at, class.to_owned(), placed.object, &place)
        })
        .collect();
    Some(Made::new(form, points))
}

/// Draws the constraint `made` with `pen`: its shape, and what's between its points.
pub fn draw_shape(drawing: &mut Drawing, made: &Made, pen: Pen) {
    let faint = pen.faded(0.5);
    for [start, end] in made.stretches() {
        let pen = if made.form == Form::Points {
            pen
        } else {
            faint
        };
        drawing.segment(start, end, pen);
    }
    match made.shape() {
        Some(Shape::Line { point, direction }) => {
            let along = made
                .points
                .iter()
                .map(|made| geometry::dot(geometry::sub(made.at, point), direction));
            let (low, high) = along.fold((f64::MAX, f64::MIN), |(low, high), at| {
                (low.min(at), high.max(at))
            });
            let at = |along: f64| geometry::add(point, geometry::scale(direction, along));
            let past = Pen {
                color: pen.color,
                ..draw::LINE_PAST
            };
            drawing.segment(at(low - LINE_REACH), at(low), past);
            drawing.segment(at(high), at(high + LINE_REACH), past);
        }
        Some(Shape::Plane { point, normal }) => {
            // Filled, from the side it's seen from.
            if pen.fills {
                let corners: Vec<Vec3> = made.points.iter().map(|point| point.at).collect();
                let away = geometry::dot(normal, geometry::sub(drawing.camera(), point));
                let toward = geometry::scale(normal, away.signum());
                drawing.fill(&corners, toward, pen);
            }
        }
        Some(Shape::Sphere { center, radius }) => {
            for axis in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
                circle(drawing, center, axis, radius, pen);
            }
        }
        Some(Shape::Cylinder { axis, radius, .. }) => {
            let [start, end, ..] = &made.points[..] else {
                return;
            };
            for end in [start.at, end.at] {
                circle(drawing, end, axis, radius, pen);
            }
            if let Some((first, second)) = across(axis) {
                for side in [
                    first,
                    second,
                    geometry::scale(first, -1.0),
                    geometry::scale(second, -1.0),
                ] {
                    let out = geometry::scale(side, radius);
                    drawing.segment(
                        geometry::add(start.at, out),
                        geometry::add(end.at, out),
                        pen,
                    );
                }
            }
        }
        Some(Shape::Box { center, axes, half }) => {
            let bounds = Bounds {
                min: half.map(|half| -half),
                max: half,
            };
            let place = |local: Vec3| {
                (0..3).fold(center, |sum, axis| {
                    geometry::add(sum, geometry::scale(axes[axis], local[axis]))
                })
            };
            for part in Part::all(2) {
                if let [start, end] = part.corners(&bounds)[..] {
                    drawing.segment(place(start), place(end), pen);
                }
            }
        }
        Some(Shape::Point(_) | Shape::Path(_)) | None => {}
    }
}

/// The icon of a point: a cross for a relative one, a circle for a global one.
pub fn point_icon(point: &MadePoint) -> Icon {
    if point.is_relative() {
        Icon::Relative
    } else {
        Icon::Global
    }
}

/// The icon saying what `made` is, beside its points'; `None` for a point.
pub fn icon(made: &Made) -> Option<Icon> {
    Some(match made.shape() {
        Some(Shape::Point(_)) => return None,
        Some(Shape::Line { .. } | Shape::Path(_)) => Icon::Line,
        Some(Shape::Plane { .. }) => Icon::Plane,
        Some(Shape::Box { .. }) => Icon::Box,
        Some(Shape::Cylinder { .. }) => Icon::Cylinder,
        Some(Shape::Sphere { .. }) => Icon::Ball,
        None => Icon::Nothing,
    })
}

/// How chips of `made` look, `chosen` or not.
pub fn look(made: &Made, chosen: bool) -> IconLook {
    if chosen {
        IconLook::Chosen
    } else if counts(made) {
        IconLook::Normal
    } else {
        IconLook::Off
    }
}

/// Whether `made` counts now.
fn counts(made: &Made) -> bool {
    made.enabled && key_mode::constraints()
}

/// The pen of the constraint `made`: grey while it doesn't count.
pub fn pen(made: &Made) -> Pen {
    if counts(made) {
        draw::CONSTRAINT
    } else {
        draw::CONSTRAINT_OFF
    }
}

/// Two unit directions across the unit `normal`, square to each other.
fn across(normal: Vec3) -> Option<(Vec3, Vec3)> {
    let other = if normal[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let first = geometry::normalized(geometry::cross(normal, other))?;
    Some((first, geometry::cross(normal, first)))
}

/// A circle about `center` across the unit `axis`.
fn circle(drawing: &mut Drawing, center: Vec3, axis: Vec3, radius: f64, pen: Pen) {
    let Some((first, second)) = across(axis) else {
        return;
    };
    let point = |step: usize| {
        let angle = TAU * step as f64 / CIRCLE_SEGMENTS as f64;
        geometry::add(
            center,
            geometry::add(
                geometry::scale(first, radius * angle.cos()),
                geometry::scale(second, radius * angle.sin()),
            ),
        )
    };
    for step in 0..CIRCLE_SEGMENTS {
        drawing.segment(point(step), point(step + 1), pen);
    }
}
