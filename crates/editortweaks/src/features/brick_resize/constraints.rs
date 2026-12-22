//! The Constraints submode (`docs/fast-edit-mode.md`, "Round 4: Constraints"): clicking a piece of
//! a brick makes a shape the other tools keep what they drag on (`fast_geometry::shape`):
//!
//! | Piece | Ways (Ctrl + wheel over one) |
//! |---|---|
//! | face | its plane, or the brick's box (its surface) |
//! | edge | its line, or the cylinder about the brick's middle along it (the round brick in the box) |
//! | corner | the point, or the ball in the brick's box |
//!
//! Clicking the same piece again takes its shape away; the Fast Edit panel lists the shapes, turns
//! them off and clears them. While there are shapes (and they're on):
//!
//! - **Move**: the grabbed point goes where the mouse ray meets them (or the snap point, held on
//!   them);
//! - **Resize**: the dragged piece goes there too;
//! - **Copy/Array**: copies are kept on the surfaces among them (plane, box, cylinder, ball), turned
//!   with them, and a ring goes round the last line instead of the brick's edge.
//!
//! Shapes are in the vehicle, kept while the game runs (another editor clears them).

use core::sync::atomic::{AtomicBool, Ordering};
use std::f64::consts::TAU;
use std::sync::{Mutex, PoisonError};

use fast_geometry::shape::{self, Shape};

use super::draw::{self, Drawing, Mark, Pen};
use super::geometry::{self, Ray, Vec3};
use super::parts::Part;
use super::scene::Placed;
use crate::game::weak_object::WeakObject;

/// The most shapes at once: more would rarely meet anywhere.
pub const MOST_SHAPES: usize = 8;

/// How far a line shows each way from where it was made (cm), and half a plane's square.
const LINE_REACH: f64 = 2000.0;
const PLANE_HALF: f64 = 150.0;
/// How far a cylinder shows each way along its axis from where it was made (cm).
const CYLINDER_REACH: f64 = 100.0;
/// Segments of a drawn circle.
const CIRCLE_SEGMENTS: usize = 32;

/// What a face makes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum FaceShape {
    #[default]
    Plane,
    Box,
}

impl FaceShape {
    pub const ALL: [Self; 2] = [Self::Plane, Self::Box];

    pub fn name(self) -> &'static str {
        match self {
            FaceShape::Plane => "plane",
            FaceShape::Box => "box surface",
        }
    }
}

/// What an edge makes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum EdgeShape {
    #[default]
    Line,
    Cylinder,
}

impl EdgeShape {
    pub const ALL: [Self; 2] = [Self::Line, Self::Cylinder];

    pub fn name(self) -> &'static str {
        match self {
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

/// The shapes made, and the editor they were made in.
struct Kept {
    shapes: Vec<Shape>,
    editor: Option<WeakObject>,
}

// SAFETY: the editor is a weak pointer, only used on the game thread (the mutex just satisfies
// statics).
unsafe impl Send for Kept {}

static KEPT: Mutex<Kept> = Mutex::new(Kept {
    shapes: Vec::new(),
    editor: None,
});

/// Whether the shapes count (the Fast Edit panel's switch).
static USED: AtomicBool = AtomicBool::new(true);

fn kept() -> std::sync::MutexGuard<'static, Kept> {
    KEPT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The shapes the tools keep what they drag on: none while they're turned off.
pub fn active() -> Vec<Shape> {
    if USED.load(Ordering::Relaxed) {
        kept().shapes.clone()
    } else {
        Vec::new()
    }
}

/// The shapes made, on or off.
pub fn made() -> Vec<Shape> {
    kept().shapes.clone()
}

pub fn is_used() -> bool {
    USED.load(Ordering::Relaxed)
}

pub fn set_used(used: bool) {
    USED.store(used, Ordering::Relaxed);
}

/// Takes every shape away.
pub fn clear() {
    kept().shapes.clear();
}

/// Takes the last shape made away.
pub fn remove_last() {
    kept().shapes.pop();
}

/// The shapes are `editor`'s: another one's are dropped.
pub fn belong_to(editor: WeakObject) {
    let mut kept = kept();
    if kept.editor != Some(editor) {
        kept.editor = Some(editor);
        kept.shapes.clear();
    }
}

/// Adds `shape`, or takes it away if it's there already: whether it's there now (and what the
/// notice says).
pub fn toggle(shape: Shape) -> (bool, String) {
    let mut kept = kept();
    if let Some(index) = kept.shapes.iter().position(|kept| same(kept, &shape)) {
        kept.shapes.remove(index);
        return (false, format!("{} taken away", shape.name()));
    }
    if kept.shapes.len() >= MOST_SHAPES {
        return (false, format!("At most {MOST_SHAPES} constraints"));
    }
    let name = shape.name();
    kept.shapes.push(shape);
    let count = kept.shapes.len();
    let text = match count {
        1 => format!("Kept on this {}", name.to_lowercase()),
        _ => format!("Kept on {count} constraints"),
    };
    (true, text)
}

/// Whether two shapes are the same, but for rounding.
fn same(a: &Shape, b: &Shape) -> bool {
    let close = |a: Vec3, b: Vec3| geometry::length(geometry::sub(a, b)) < 0.01;
    let along = |a: Vec3, b: Vec3| geometry::dot(a, b).abs() > 0.9999;
    match (a, b) {
        (&Shape::Point(a), &Shape::Point(b)) => close(a, b),
        (
            &Shape::Line {
                point: p,
                direction: d,
            },
            &Shape::Line {
                point: q,
                direction: e,
            },
        ) => along(d, e) && geometry::length(geometry::cross(geometry::sub(q, p), d)) < 0.01,
        (
            &Shape::Plane {
                point: p,
                normal: n,
            },
            &Shape::Plane {
                point: q,
                normal: m,
            },
        ) => along(n, m) && geometry::dot(geometry::sub(q, p), n).abs() < 0.01,
        (a, b) => a == b,
    }
}

/// The ring a Copy/Array ring goes round instead of the brick's edge: the last line made, as a point
/// on it and its direction.
pub fn ring_line() -> Option<(Vec3, Vec3)> {
    active().iter().rev().find_map(|shape| match *shape {
        Shape::Line { point, direction } => Some((point, direction)),
        _ => None,
    })
}

/// The shapes copies are kept on (see [`Shape::is_surface`]).
pub fn surfaces() -> Vec<Shape> {
    active().into_iter().filter(Shape::is_surface).collect()
}

/// Where the mouse `ray` puts a point kept on `shapes`, the point held so far being `near`.
pub fn under_ray(shapes: &[Shape], ray: &Ray, near: Vec3) -> Vec3 {
    shape::under_ray(shapes, ray.origin, ray.direction, near)
}

/// The shape clicking `part` of `placed` makes, by the submode's `ways`.
pub fn shape_for(placed: &Placed, part: Part, ways: ShapeWays) -> Option<Shape> {
    let frame = &placed.frame;
    let bounds = &placed.bounds;
    let middle = frame.point(bounds.point([0; 3]));
    let at = frame.point(bounds.point(part.sides));
    let extents: [f64; 3] = core::array::from_fn(|axis| bounds.extent(axis).abs());
    let fixed: Vec<usize> = part.axes().collect();
    let shape = match *fixed.as_slice() {
        [_] => match ways.face {
            FaceShape::Plane => Shape::Plane {
                point: at,
                normal: geometry::normalized(geometry::sub(at, middle))?,
            },
            FaceShape::Box => Shape::Box {
                center: middle,
                axes: frame.axes,
                half: extents.map(|extent| extent / 2.0),
            },
        },
        [first, second] => {
            let along = 3 - first - second;
            match ways.edge {
                EdgeShape::Line => Shape::Line {
                    point: at,
                    direction: frame.axes[along],
                },
                EdgeShape::Cylinder => Shape::Cylinder {
                    point: middle,
                    axis: frame.axes[along],
                    radius: extents[first].min(extents[second]) / 2.0,
                },
            }
        }
        _ => match ways.corner {
            CornerShape::Point => Shape::Point(at),
            CornerShape::Sphere => Shape::Sphere {
                center: middle,
                radius: extents.into_iter().fold(f64::MAX, f64::min) / 2.0,
            },
        },
    };
    Some(shape)
}

/// The shapes' pens: made, and a click's preview.
pub const SHAPE: Pen = draw::CONSTRAINT;
pub const PREVIEW: Pen = draw::CONSTRAINT_PREVIEW;

/// Draws `shape` with `pen`.
pub fn draw(drawing: &mut Drawing, shape: &Shape, pen: Pen) {
    match *shape {
        Shape::Point(point) => drawing.mark(Mark::Plus, point, draw::MARK_PIXELS, pen),
        Shape::Line { point, direction } => {
            drawing.segment(
                geometry::add(point, geometry::scale(direction, -LINE_REACH)),
                geometry::add(point, geometry::scale(direction, LINE_REACH)),
                pen,
            );
        }
        Shape::Plane { point, normal } => {
            let Some((first, second)) = across(normal) else {
                return;
            };
            let at = |x: f64, y: f64| {
                geometry::add(
                    point,
                    geometry::add(geometry::scale(first, x), geometry::scale(second, y)),
                )
            };
            // A square with lines across it, a quarter of it apart.
            for step in -2..=2 {
                let offset = PLANE_HALF * f64::from(step) / 2.0;
                drawing.segment(at(-PLANE_HALF, offset), at(PLANE_HALF, offset), pen);
                drawing.segment(at(offset, -PLANE_HALF), at(offset, PLANE_HALF), pen);
            }
        }
        Shape::Sphere { center, radius } => {
            for axis in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
                circle(drawing, center, axis, radius, pen);
            }
        }
        Shape::Cylinder {
            point,
            axis,
            radius,
        } => {
            let ends = [-CYLINDER_REACH, CYLINDER_REACH]
                .map(|reach| geometry::add(point, geometry::scale(axis, reach)));
            for end in ends {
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
                        geometry::add(ends[0], out),
                        geometry::add(ends[1], out),
                        pen,
                    );
                }
            }
        }
        Shape::Box { center, axes, half } => {
            for part in Part::all(2) {
                let corners = part.corners(&super::geometry::Bounds {
                    min: half.map(|half| -half),
                    max: half,
                });
                let place = |local: Vec3| {
                    (0..3).fold(center, |sum, axis| {
                        geometry::add(sum, geometry::scale(axes[axis], local[axis]))
                    })
                };
                if let [start, end] = corners[..] {
                    drawing.segment(place(start), place(end), pen);
                }
            }
        }
        Shape::Path(ref points) => {
            for pair in points.windows(2) {
                drawing.segment(pair[0], pair[1], pen);
            }
        }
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
