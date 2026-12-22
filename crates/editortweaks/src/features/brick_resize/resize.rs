//! Resizing a brick's box by what's grabbed of it (a part of its box, or of its model): where the
//! box's sides go for the mouse, freely or snapped to another brick, and the size and place giving
//! the brick that box.
//!
//! A brick's box scales with its size along each of its axes, around its origin (its mesh is
//! scaled by its size), so a size gives a box, and the brick then moves for the sides not dragged
//! to stay where they were. Everything of the brick scales the same way: along each dragged axis
//! around the opposite side (the anchor), by a ratio.

use super::geometry::{self, Bounds, Frame, Ray, Vec3};
use super::model::{BrickModel, Element};
use super::parts::Part;
use super::scene::Piece;
use crate::math::Quat;

/// How close a dragged side may come to the opposite one (cm): boxes don't turn inside out. The
/// brick's own minimum size usually stops it earlier.
const MIN_EXTENT: f64 = 0.01;

/// The smallest cosine between the mouse ray and the plane an edge is dragged in: closer to edge-on,
/// the edge stops following (small mouse moves would throw it far).
const MIN_PLANE_COSINE: f64 = 0.08;

/// How far from the box's middle a model's vertex or edge must be along an axis to drag that axis
/// (as a share of the box's size there), and how much of a face's normal must lie along it.
const SIDE_TOLERANCE: f64 = 1e-4;
const NORMAL_TOLERANCE: f64 = 1e-6;

/// What's grabbed of a brick: the sides of its box it drags (per axis, see [`Part`]; the opposite
/// sides stay), and its shape, which follows the mouse and snaps.
#[derive(Clone, Copy, Debug)]
pub struct Grip {
    pub part: Part,
    pub shape: Shape,
}

/// The shape of what's grabbed, in the brick.
#[derive(Clone, Copy, Debug)]
pub enum Shape {
    /// A box's corner or a model's vertex: moves away from the anchor, its sizes in proportion.
    Point(Vec3),
    /// A box's or model's edge: moves across its length (in the plane of the two axes it drags).
    Segment(Vec3, Vec3),
    /// A box's or model's face (a point on it, its outward normal): moves along its normal, keeping
    /// its slope.
    Plane { point: Vec3, normal: Vec3 },
}

impl Grip {
    /// Grabbing a brick (with box `bounds`, model `model`) by `piece`, if that drags any side.
    pub fn of(piece: Piece, bounds: &Bounds, model: Option<&BrickModel>) -> Option<Self> {
        match piece {
            Piece::Box(part) => Some(Self::of_box(part, bounds)),
            Piece::Model(element) => Self::of_model(element, bounds, model?),
            // Spinners have no size: they change by their own values (`super::spinner`).
            Piece::Spinner(_) => None,
        }
    }

    fn of_box(part: Part, bounds: &Bounds) -> Self {
        let corners = part.corners(bounds);
        let shape = match part.dimensions_fixed() {
            1 => {
                let axis = part.axes().next().unwrap_or(0);
                let mut normal = [0.0; 3];
                normal[axis] = f64::from(part.sides[axis]);
                Shape::Plane {
                    point: bounds.point(part.sides),
                    normal,
                }
            }
            2 => Shape::Segment(corners[0], corners[1]),
            _ => Shape::Point(corners[0]),
        };
        Self { part, shape }
    }

    /// A model's vertex or edge drags the sides of the box's halves it's in (along axes where it's
    /// off the middle, its points all on one side); a face, the sides its normal points to.
    fn of_model(element: Element, bounds: &Bounds, model: &BrickModel) -> Option<Self> {
        let side = |axis: usize, value: f64| -> i8 {
            let middle = bounds.side(axis, 0);
            let tolerance = SIDE_TOLERANCE * bounds.extent(axis);
            if value > middle + tolerance {
                1
            } else if value < middle - tolerance {
                -1
            } else {
                0
            }
        };
        let (sides, shape) = match element {
            Element::Vertex(vertex) => {
                let point = model.point(vertex);
                let sides = core::array::from_fn(|axis| side(axis, point[axis]));
                (sides, Shape::Point(point))
            }
            Element::Edge(edge) => {
                let [start, end] = model.edge(edge);
                let sides = core::array::from_fn(|axis| {
                    let first = side(axis, start[axis]);
                    if first == side(axis, end[axis]) {
                        first
                    } else {
                        0
                    }
                });
                (sides, Shape::Segment(start, end))
            }
            Element::Face(face) => {
                let normal = model.normal(face);
                let sides = normal.map(|value| {
                    if value.abs() <= NORMAL_TOLERANCE {
                        0
                    } else {
                        value.signum() as i8
                    }
                });
                let point = model.face_edges(face).next()?[0];
                (sides, Shape::Plane { point, normal })
            }
        };
        let part = Part { sides };
        (part.dimensions_fixed() > 0).then_some(Self { part, shape })
    }
}

/// A brick's box being resized by what's grabbed of it, as it was when grabbed.
pub struct Resize {
    pub grip: Grip,
    /// The brick's own axes in the vehicle.
    pub frame: Frame,
    /// Its box.
    pub bounds: Bounds,
    /// Its size (`BrickSize`).
    pub size: Vec3,
    /// Where it was grabbed, in its frame.
    pub grab: Vec3,
    /// Whether the opposite sides move too, the other way ("both ways", Shift): the box keeps its
    /// middle instead of the opposite sides.
    pub both_ways: bool,
    /// Whether an edge swings instead (a way of edges, see [`Self::swing_target`]).
    pub swing: bool,
}

/// How a swung brick turns (see [`Resize::swing_turn`]): about its own axis `axis` (0 to 2), through
/// the anchored edge, by `degrees`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Turn {
    pub axis: usize,
    pub degrees: f64,
}

/// What the dragged part snaps to: a point of another brick (see `super::snap`), and for a point on
/// a face, the face's normal (in the vehicle).
#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub point: Vec3,
    pub normal: Option<Vec3>,
}

impl Resize {
    /// Where the dragged sides go to follow the mouse `ray`, in the brick's frame (only the
    /// coordinates along the dragged axes count). A face moves along its normal (a box's face along
    /// its axis), keeping its slope; else by how many axes are dragged: along one axis, across an
    /// edge's length in the plane of two, along the line from the anchor through a corner or vertex
    /// (all its sizes in proportion). `None` while the ray gives no steady answer (looking along
    /// the way it moves, or edge-on at the plane).
    pub fn follow(&self, ray: &Ray) -> Option<Vec3> {
        let grab = self.frame.point(self.grab);
        let anchor = self.anchor();
        let axes: Vec<usize> = self.grip.part.axes().collect();
        let handle = self.handle(self.grab);
        let ratios = match (self.grip.shape, axes.as_slice()) {
            (Shape::Plane { point, normal }, _) => {
                let offset = geometry::dot(normal, geometry::sub(point, anchor));
                if offset.abs() < MIN_EXTENT {
                    return None;
                }
                let moved = geometry::closest_on_line(ray, grab, self.frame.direction(normal))?;
                self.uniform((offset + moved) / offset)
            }
            (_, &[axis]) => {
                let moved = geometry::closest_on_line(ray, grab, self.frame.axes[axis])?;
                self.ratios(|axis| handle[axis] + moved, handle)
            }
            (Shape::Segment(..), &[first, second]) => {
                let along = 3 - first - second;
                let distance =
                    geometry::ray_plane(ray, grab, self.frame.axes[along], MIN_PLANE_COSINE)?;
                let point = self.frame.local(geometry::along(ray, distance));
                self.ratios(|axis| handle[axis] + point[axis] - self.grab[axis], handle)
            }
            _ => {
                let diagonal = self.restricted(geometry::sub(handle, anchor));
                let length = geometry::length(diagonal);
                let direction = geometry::normalized(self.frame.direction(diagonal))?;
                let moved = geometry::closest_on_line(ray, grab, direction)?;
                self.uniform((length + moved) / length)
            }
        };
        Some(self.sides(ratios))
    }

    /// `sides` (as [`Self::follow`] gives them) with the dragged sizes at whole `grid` steps (cm; 0:
    /// as they are). Sizes in proportion stay so: the largest goes by steps.
    pub fn stepped(&self, sides: Vec3, grid: f64) -> Vec3 {
        if grid <= 0.0 {
            return sides;
        }
        let anchor = self.anchor();
        // Both ways, the anchor is the middle: the size is twice as long.
        let whole = if self.both_ways { 2.0 } else { 1.0 };
        let factor = |axis: usize| {
            let extent = (sides[axis] - anchor[axis]).abs() * whole;
            if extent < MIN_EXTENT {
                return 1.0;
            }
            (extent / grid).round().max(1.0) * grid / extent
        };
        let axes: Vec<usize> = self.grip.part.axes().collect();
        let each_alone = match (self.grip.shape, axes.len()) {
            (Shape::Plane { .. }, _) => false,
            (_, 1) => true,
            (Shape::Segment(..), 2) => true,
            _ => false,
        };
        let shared = axes
            .iter()
            .copied()
            .max_by(|&a, &b| {
                let extent = |axis: usize| (sides[axis] - anchor[axis]).abs();
                extent(a).total_cmp(&extent(b))
            })
            .map_or(1.0, factor);
        let mut stepped = sides;
        for axis in axes {
            let factor = if each_alone { factor(axis) } else { shared };
            stepped[axis] = anchor[axis] + (sides[axis] - anchor[axis]) * factor;
        }
        stepped
    }

    /// Where the dragged sides go to meet `target` (see [`Self::follow`]). A face goes through the
    /// target's point, keeping its slope: the mouse picks where on the target. A vertex or edge
    /// onto a face keeps its sizes in proportion and stops on the face's plane (if it can reach
    /// it); else each dragged axis goes to the target's point.
    pub fn snap(&self, target: &Target) -> Vec3 {
        let point = self.frame.local(target.point);
        let anchor = self.anchor();
        let handle = self.handle(point);
        if let Shape::Plane { point: on, normal } = self.grip.shape {
            let offset = geometry::dot(normal, geometry::sub(on, anchor));
            if offset.abs() >= MIN_EXTENT {
                let reach = geometry::dot(normal, geometry::sub(point, anchor));
                return self.sides(self.uniform(reach / offset));
            }
        } else if let Some(normal) = target.normal
            && let Some(factor) = self.proportional_to_plane(handle, point, normal)
        {
            return self.sides(self.uniform(factor));
        }
        self.sides(self.ratios(|axis| point[axis], handle))
    }

    /// The point of the grabbed shape that goes to `target` (in the vehicle, see [`Self::snap`]),
    /// once the brick has `size`, in its frame as grabbed: where the grab is on a face (it moves in
    /// the face's plane, through the target), else the shape's point nearest the target. Apart
    /// from the target, the line between them shows what lines up.
    pub fn pulled(&self, size: Vec3, target: Vec3) -> Vec3 {
        let handle = match self.grip.shape {
            Shape::Plane { .. } => self.grab,
            _ => self.handle(self.frame.local(target)),
        };
        self.moved(size, handle)
    }

    /// How much the dragged sides' distance to the anchor grows (as a factor) for `handle` (in the
    /// brick's frame) to reach the plane through `on_plane` (in the brick's frame) across `normal`
    /// (in the vehicle).
    fn proportional_to_plane(&self, handle: Vec3, on_plane: Vec3, normal: Vec3) -> Option<f64> {
        let normal = self.frame.local_direction(normal);
        let anchor = self.anchor();
        let offset = self.restricted(geometry::sub(handle, anchor));
        // The handle's point once scaled to nothing around the anchor.
        let start = geometry::sub(handle, offset);
        let across = geometry::dot(normal, offset);
        if across.abs() < 1e-4 {
            return None;
        }
        let factor = geometry::dot(normal, geometry::sub(on_plane, start)) / across;
        (factor > 0.0).then_some(factor)
    }

    /// The box with the dragged sides at `sides` (see [`Self::follow`]), each kept from crossing
    /// the opposite one.
    pub fn resized(&self, sides: Vec3) -> Bounds {
        let mut bounds = self.bounds;
        for axis in self.grip.part.axes() {
            if self.both_ways {
                let middle = self.bounds.side(axis, 0);
                let half = (sides[axis] - middle).abs().max(MIN_EXTENT / 2.0);
                bounds.min[axis] = middle - half;
                bounds.max[axis] = middle + half;
            } else if self.grip.part.sides[axis] > 0 {
                bounds.max[axis] = sides[axis].max(bounds.min[axis] + MIN_EXTENT);
            } else {
                bounds.min[axis] = sides[axis].min(bounds.max[axis] - MIN_EXTENT);
            }
        }
        bounds
    }

    /// The one axis the grip drags (in the brick's frame), if it drags only one: a face's size can
    /// be typed (see [`Self::size_with_extent`]), not an edge's or a corner's.
    pub fn axis(&self) -> Option<usize> {
        let mut axes = self.grip.part.axes();
        match (axes.next(), axes.next()) {
            (Some(axis), None) => Some(axis),
            _ => None,
        }
    }

    /// The size giving the box `extent` (cm) from the dragged side to the opposite one along the
    /// one axis dragged (see [`Self::axis`]), the opposite side staying (both ways: the middle).
    pub fn size_with_extent(&self, extent: f64) -> Option<Vec3> {
        let axis = self.axis()?;
        let reach = if self.both_ways { extent / 2.0 } else { extent };
        let mut sides = self.bounds.point(self.grip.part.sides);
        sides[axis] = self.anchor()[axis] + f64::from(self.grip.part.sides[axis]) * reach;
        Some(self.size_for(&self.resized(sides)))
    }

    /// The size giving the brick a box as big as `bounds`: along an axis whose extent didn't
    /// change, exactly the size it had (scaling by `extent / extent` could round).
    pub fn size_for(&self, bounds: &Bounds) -> Vec3 {
        core::array::from_fn(|axis| {
            let before = self.bounds.extent(axis);
            if before > 0.0 && bounds.extent(axis) != before {
                self.size[axis] * bounds.extent(axis) / before
            } else {
                self.size[axis]
            }
        })
    }

    /// The box the brick gets with `size`, in its frame as grabbed, and how far its origin moves
    /// (along its axes) to keep the sides not dragged in place: the opposite side along each
    /// dragged axis (both ways: the middle), the middle along the others.
    pub fn placed(&self, size: Vec3) -> (Bounds, Vec3) {
        let shift: Vec3 = core::array::from_fn(|axis| {
            let kept = self.bounds.side(axis, self.anchor_side(axis));
            kept - kept * self.ratio(size, axis)
        });
        let bounds = Bounds {
            min: self.moved_by(size, shift, self.bounds.min),
            max: self.moved_by(size, shift, self.bounds.max),
        };
        (bounds, shift)
    }

    /// Where a point of the brick as grabbed (in its frame) is once it has `size`.
    pub fn moved(&self, size: Vec3, point: Vec3) -> Vec3 {
        let (_, shift) = self.placed(size);
        self.moved_by(size, shift, point)
    }

    /// `point` scaled for `size`, then shifted by `shift` (see [`Self::placed`]).
    fn moved_by(&self, size: Vec3, shift: Vec3, point: Vec3) -> Vec3 {
        core::array::from_fn(|axis| point[axis] * self.ratio(size, axis) + shift[axis])
    }

    fn ratio(&self, size: Vec3, axis: usize) -> f64 {
        if self.size[axis] != 0.0 {
            size[axis] / self.size[axis]
        } else {
            1.0
        }
    }

    /// The grabbed shape's point nearest `point` (in the brick's frame): what follows the mouse or
    /// goes to a target.
    fn handle(&self, point: Vec3) -> Vec3 {
        match self.grip.shape {
            Shape::Point(vertex) => vertex,
            Shape::Segment(start, end) => closest_on_segment(start, end, point),
            Shape::Plane { point: on, normal } => {
                let off = geometry::dot(normal, geometry::sub(point, on));
                geometry::sub(point, geometry::scale(normal, off))
            }
        }
    }

    /// Per dragged axis, the ratio taking `handle` to `wanted(axis)` around the anchor; 1 along
    /// the others, and where `handle` is at the anchor.
    fn ratios(&self, wanted: impl Fn(usize) -> f64, handle: Vec3) -> Vec3 {
        let anchor = self.anchor();
        let mut ratios = [1.0; 3];
        for axis in self.grip.part.axes() {
            let from = handle[axis] - anchor[axis];
            if from.abs() >= MIN_EXTENT {
                ratios[axis] = (wanted(axis) - anchor[axis]) / from;
            }
        }
        ratios
    }

    /// `factor` along every dragged axis, 1 along the others.
    fn uniform(&self, factor: f64) -> Vec3 {
        let mut ratios = [1.0; 3];
        for axis in self.grip.part.axes() {
            ratios[axis] = factor;
        }
        ratios
    }

    /// The dragged sides, scaled around the anchor by `ratios`.
    fn sides(&self, ratios: Vec3) -> Vec3 {
        let anchor = self.anchor();
        let sides = self.bounds.point(self.grip.part.sides);
        core::array::from_fn(|axis| anchor[axis] + (sides[axis] - anchor[axis]) * ratios[axis])
    }

    /// `vector` along the dragged axes only.
    fn restricted(&self, vector: Vec3) -> Vec3 {
        core::array::from_fn(|axis| {
            if self.grip.part.sides[axis] != 0 {
                vector[axis]
            } else {
                0.0
            }
        })
    }

    /// The opposite sides: what stays in place (the middle along axes not dragged, and along all
    /// of them both ways).
    fn anchor(&self) -> Vec3 {
        self.bounds
            .point(core::array::from_fn(|axis| self.anchor_side(axis)))
    }

    /// The anchor's side along `axis` (see [`Bounds::side`]).
    fn anchor_side(&self, axis: usize) -> i8 {
        if self.both_ways {
            0
        } else {
            -self.grip.part.sides[axis]
        }
    }
}

/// Swinging: a dragged edge turns about the opposite edge (the anchor, which stays), and the brick
/// stretches along its longer side across the edge to reach the mouse, its other side kept: a plank
/// lying on the floor, grabbed by its far top edge, becomes a ramp up to where the mouse is.
impl Resize {
    /// The two axes the edge drags, the one it swings across (stretched), then the one kept.
    fn swing_axes(&self) -> Option<(usize, usize)> {
        let mut axes = self.grip.part.axes();
        let (Some(first), Some(second), None) = (axes.next(), axes.next(), axes.next()) else {
            return None;
        };
        Some(if self.bounds.extent(first) >= self.bounds.extent(second) {
            (first, second)
        } else {
            (second, first)
        })
    }

    /// The axis a swing turns about: along the edge.
    fn swing_axis(&self) -> Option<usize> {
        let (stretched, kept) = self.swing_axes()?;
        Some(3 - stretched - kept)
    }

    /// Where the grabbed edge should go for the mouse `ray` (in the brick's frame as grabbed): in
    /// the plane across the edge through the grabbed point. `None` without an edge grabbed, or
    /// looking edge-on at that plane.
    pub fn swing_target(&self, ray: &Ray) -> Option<Vec3> {
        let axis = self.swing_axis()?;
        let grab = self.frame.point(self.grab);
        let distance = geometry::ray_plane(ray, grab, self.frame.axes[axis], MIN_PLANE_COSINE)?;
        Some(self.frame.local(geometry::along(ray, distance)))
    }

    /// `target` (of [`Self::swing_target`]) with the swing by whole `angle` steps (degrees) from how
    /// the brick was, and the stretched size by whole `grid` steps (cm); 0: as they are.
    pub fn swing_stepped(&self, target: Vec3, grid: f64, angle: f64) -> Vec3 {
        let Some((stretched, kept)) = self.swing_axes() else {
            return target;
        };
        let anchor = self.anchor();
        let corner = self.bounds.point(self.grip.part.sides);
        let from_anchor = |point: Vec3| {
            [
                point[stretched] - anchor[stretched],
                point[kept] - anchor[kept],
            ]
        };
        let [x, y] = from_anchor(target);
        let mut reach = x.hypot(y);
        if grid > 0.0 {
            let kept_extent = self.bounds.extent(kept);
            let extent = (reach * reach - kept_extent * kept_extent).max(0.0).sqrt();
            reach = ((extent / grid).round().max(1.0) * grid).hypot(kept_extent);
        }
        let [from_x, from_y] = from_anchor(corner);
        // A brick's edge can be on either side of its anchor: the turn is from where it was.
        let start = from_y.atan2(from_x);
        let turned = (y.atan2(x) - start).to_degrees();
        let turned = super::hinge::stepped(turned, angle).to_radians();
        let mut stepped = target;
        stepped[stretched] = anchor[stretched] + reach * (start + turned).cos();
        stepped[kept] = anchor[kept] + reach * (start + turned).sin();
        stepped
    }

    /// The size a swing to `target` (in the brick's frame as grabbed) asks for: stretched along the
    /// swung axis so that the grabbed edge is as far from the anchor as the target.
    pub fn swing_size(&self, target: Vec3) -> Option<Vec3> {
        let (stretched, kept) = self.swing_axes()?;
        let anchor = self.anchor();
        let reach = (target[stretched] - anchor[stretched]).hypot(target[kept] - anchor[kept]);
        let kept_extent = self.bounds.extent(kept);
        let extent = (reach * reach - kept_extent * kept_extent)
            .max(MIN_EXTENT * MIN_EXTENT)
            .sqrt();
        let before = self.bounds.extent(stretched);
        let mut size = self.size;
        if before > 0.0 {
            size[stretched] = self.size[stretched] * extent / before;
        }
        Some(size)
    }

    /// How the brick turns, with `size` (what it kept), for the grabbed edge to point at `target`
    /// from the anchor (both in its frame as grabbed).
    pub fn swing_turn(&self, size: Vec3, target: Vec3) -> Option<Turn> {
        let (stretched, kept) = self.swing_axes()?;
        let axis = 3 - stretched - kept;
        let anchor = self.anchor();
        let (bounds, _) = self.placed(size);
        let edge = bounds.point(self.grip.part.sides);
        // In the plane across the edge: from the anchor to the edge, and to the target.
        let flat = |point: Vec3| {
            let mut offset = geometry::sub(point, anchor);
            offset[axis] = 0.0;
            offset
        };
        let (from, to) = (flat(edge), flat(target));
        if geometry::length(from) < MIN_EXTENT || geometry::length(to) < MIN_EXTENT {
            return None;
        }
        let mut unit = [0.0; 3];
        unit[axis] = 1.0;
        let sine = geometry::dot(geometry::cross(from, to), unit);
        let degrees = sine.atan2(geometry::dot(from, to)).to_degrees();
        // Whichever way the rotation's sign goes: the one taking `from` towards `to`.
        let turn = |degrees: f64| Quat::from_axis_angle(unit, degrees).rotate(from);
        let closer = |degrees| geometry::length(geometry::sub(turn(degrees), to));
        let degrees = if closer(degrees) <= closer(-degrees) {
            degrees
        } else {
            -degrees
        };
        Some(Turn { axis, degrees })
    }

    /// The brick's place once turned by `turn` with `size` (in the frame `spawn`, where the editor
    /// places it): its origin, and its rotation.
    pub fn swung_place(&self, spawn: &Frame, size: Vec3, turn: Turn) -> (Vec3, Quat) {
        let (_, shift) = self.placed(size);
        let rotation = turn.rotation();
        let anchor = self.anchor();
        let origin = geometry::add(anchor, rotation.rotate(geometry::sub(shift, anchor)));
        (spawn.point(origin), spawn.rotation * rotation)
    }

    /// The frame showing the box as grabbed (see [`Self::placed`]) once turned by `turn`.
    pub fn swung_frame(&self, turn: Turn) -> Frame {
        let rotation = turn.rotation();
        let anchor = self.anchor();
        let origin = geometry::sub(anchor, rotation.rotate(anchor));
        Frame::new(self.frame.point(origin), self.frame.rotation * rotation)
    }
}

impl Turn {
    /// The turn as a rotation in the brick's own axes.
    fn rotation(self) -> Quat {
        let mut unit = [0.0; 3];
        unit[self.axis] = 1.0;
        Quat::from_axis_angle(unit, self.degrees)
    }
}

/// The point of the segment from `start` to `end` closest to `point`.
fn closest_on_segment(start: Vec3, end: Vec3, point: Vec3) -> Vec3 {
    let along = geometry::sub(end, start);
    let squared = geometry::dot(along, along);
    if squared <= 0.0 {
        return start;
    }
    let share = (geometry::dot(geometry::sub(point, start), along) / squared).clamp(0.0, 1.0);
    geometry::add(start, geometry::scale(along, share))
}
