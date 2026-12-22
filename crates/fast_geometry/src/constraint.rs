//! Constraints as things the player makes and edits (`docs/fast-edit-mode.md`, "Constraints as
//! objects"): points, and what they make together ([`Constraint::shape`]): one a pivot, two a line,
//! three or more in a plane that plane.
//!
//! A point is either global (it stays where it is in the vehicle) or relative to a brick
//! ([`On`]): it goes where the brick goes, and keeps its place on the brick's box when that's
//! resized ([`Offset`]). A brick is told by its class and where it is, not only by the game's
//! object `B`: the game's undo makes every brick again as a new object, and a saved vehicle's
//! bricks are found again when it's loaded ([`follow`]). While a point's brick is gone, the point
//! stays where it was, as a global one; it's relative again once the brick is back.
//!
//! [`Timeline`] keeps the constraints as they were at each step of the game's undo history, since
//! the game takes the bricks back without telling where each one went.

use std::collections::BTreeSet;
use std::f64::consts::PI;

use crate::shape::Shape;
use crate::vector::{Vec3, add, cross, dot, length, normalized, scale, sub};

/// Below this (cm), points are at the same place.
const SAME: f64 = 1e-3;
/// How far from a plane or a line (cm) points may be and still make it.
const FLAT: f64 = 0.05;
/// How far a brick (cm) may be from where it was last seen to be the same one: the game keeps
/// places in single precision.
const SAME_BRICK: f64 = 0.02;
/// How far from where it was (cm) a point on such a brick may then be.
const SAME_POINT: f64 = 0.1;

/// Where a brick is: its origin and axes, and its box in its own space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrickPlace {
    pub origin: Vec3,
    pub axes: [Vec3; 3],
    pub min: Vec3,
    pub max: Vec3,
}

impl BrickPlace {
    fn local(&self, at: Vec3) -> Vec3 {
        let from = sub(at, self.origin);
        self.axes.map(|axis| dot(from, axis))
    }

    fn point(&self, local: Vec3) -> Vec3 {
        (0..3).fold(self.origin, |sum, axis| {
            add(sum, scale(self.axes[axis], local[axis]))
        })
    }
}

/// Where a point is on a brick, along each of its axes: `share` of the way from its box's middle to
/// its side (-1 to 1), then `extra` cm past the side. So a point on a corner stays on it when the
/// brick is resized.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Offset {
    pub share: Vec3,
    pub extra: Vec3,
}

impl Offset {
    /// Where `at` is on the brick at `place`.
    pub fn of(place: &BrickPlace, at: Vec3) -> Self {
        let mut offset = Self::default();
        for (axis, local) in place.local(at).into_iter().enumerate() {
            let half = (place.max[axis] - place.min[axis]) / 2.0;
            let from = local - (place.max[axis] + place.min[axis]) / 2.0;
            let inside = from.clamp(-half.max(0.0), half.max(0.0));
            offset.share[axis] = if half > SAME { inside / half } else { 0.0 };
            offset.extra[axis] = if half > SAME { from - inside } else { from };
        }
        offset
    }

    /// The point there on the brick at `place`.
    pub fn at(&self, place: &BrickPlace) -> Vec3 {
        place.point(core::array::from_fn(|axis| {
            let half = (place.max[axis] - place.min[axis]) / 2.0;
            let middle = (place.max[axis] + place.min[axis]) / 2.0;
            middle + half * self.share[axis] + self.extra[axis]
        }))
    }
}

/// The brick a relative point is on: what tells it (its class and where it was last), where on it,
/// and the game's object, once found.
#[derive(Clone, Debug, PartialEq)]
pub struct On<B> {
    pub class: String,
    pub origin: Vec3,
    pub offset: Offset,
    pub brick: Option<B>,
}

/// A point of a constraint, in the vehicle.
#[derive(Clone, Debug, PartialEq)]
pub struct Point<B> {
    pub at: Vec3,
    /// The brick it's relative to; `None` for a global one.
    pub on: Option<On<B>>,
}

impl<B> Point<B> {
    pub fn global(at: Vec3) -> Self {
        Self { at, on: None }
    }

    /// The point `at` relative to `brick` of `class` at `place`.
    pub fn relative(at: Vec3, class: String, brick: B, place: &BrickPlace) -> Self {
        Self {
            at,
            on: Some(On {
                class,
                origin: place.origin,
                offset: Offset::of(place, at),
                brick: Some(brick),
            }),
        }
    }

    /// Whether it follows a brick that's there.
    pub fn is_relative(&self) -> bool {
        self.on.as_ref().is_some_and(|on| on.brick.is_some())
    }

    /// Moves it `to`, keeping it relative to its brick if that's there (at the place `place_of`
    /// tells); a point whose brick is gone becomes global for good.
    pub fn move_to(&mut self, to: Vec3, place_of: impl FnOnce(&B) -> Option<BrickPlace>) {
        self.at = to;
        let place = (self.on.as_ref())
            .and_then(|on| on.brick.as_ref())
            .and_then(place_of);
        match (&mut self.on, place) {
            (Some(on), Some(place)) => {
                on.origin = place.origin;
                on.offset = Offset::of(&place, to);
            }
            (on, _) => *on = None,
        }
    }
}

/// How a constraint's points make its shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Form {
    /// By how they lie: a point, a line or a plane.
    #[default]
    Points,
    /// A box's surface: its middle, then the middles of three of its faces.
    Box,
    /// A cylinder: the ends of its axis, then a point on it.
    Cylinder,
    /// A ball: its middle, then a point on it.
    Ball,
}

/// How much there is of a constraint, in cm, cm² or cm³.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Measure {
    Length(f64),
    Area(f64),
    Volume(f64),
}

/// What tools keep bricks on or turn them about.
#[derive(Clone, Debug, PartialEq)]
pub struct Constraint<B> {
    /// Tells it from the others while the game runs, for whoever keeps something about it.
    pub id: u32,
    pub form: Form,
    /// Whether it counts.
    pub enabled: bool,
    pub points: Vec<Point<B>>,
}

impl<B> Constraint<B> {
    pub fn new(form: Form, points: Vec<Point<B>>) -> Self {
        Self {
            id: 0,
            form,
            enabled: true,
            points,
        }
    }

    fn places(&self) -> Vec<Vec3> {
        self.points.iter().map(|point| point.at).collect()
    }

    /// The shape it makes; `None` if its points make none (not all in one plane).
    pub fn shape(&self) -> Option<Shape> {
        let places = self.places();
        match (self.form, places.as_slice()) {
            (Form::Points, places) => shape_of(places),
            (Form::Box, &[center, first, second, third]) => {
                let x = normalized(sub(first, center))?;
                let across = sub(second, center);
                let across = sub(across, scale(x, dot(across, x)));
                let y = normalized(across)?;
                let z = cross(x, y);
                let half = [
                    length(sub(first, center)),
                    length(across),
                    dot(sub(third, center), z).abs(),
                ];
                Some(Shape::Box {
                    center,
                    axes: [x, y, z],
                    half,
                })
            }
            (Form::Cylinder, &[start, end, on]) => {
                let axis = normalized(sub(end, start))?;
                let out = sub(on, start);
                Some(Shape::Cylinder {
                    point: start,
                    axis,
                    radius: length(sub(out, scale(axis, dot(out, axis)))),
                })
            }
            (Form::Ball, &[center, on]) => Some(Shape::Sphere {
                center,
                radius: length(sub(on, center)),
            }),
            _ => None,
        }
    }

    /// What it is, in a word.
    pub fn name(&self) -> &'static str {
        self.shape().map_or("Points", |shape| shape.name())
    }

    /// The stretches between its points, as they're drawn: round for three or more, from the middle
    /// for the other forms.
    pub fn stretches(&self) -> Vec<[Vec3; 2]> {
        let places = self.places();
        match (self.form, places.as_slice()) {
            (Form::Points, [_, _, _, ..]) => (0..places.len())
                .map(|index| [places[index], places[(index + 1) % places.len()]])
                .collect(),
            (Form::Points, _) => places.windows(2).map(|pair| [pair[0], pair[1]]).collect(),
            (Form::Cylinder, &[start, end, _]) => vec![[start, end]],
            (_, [center, rest @ ..]) => rest.iter().map(|&point| [*center, point]).collect(),
            _ => Vec::new(),
        }
    }

    /// Its length, area or volume; `None` for a point, or without a shape.
    pub fn measure(&self) -> Option<Measure> {
        let places = self.places();
        Some(match self.shape()? {
            Shape::Line { direction, .. } => {
                let along = places.iter().map(|&place| dot(place, direction));
                let (low, high) = along.fold((f64::MAX, f64::MIN), |(low, high), at| {
                    (low.min(at), high.max(at))
                });
                Measure::Length(high - low)
            }
            Shape::Plane { .. } => Measure::Area(length(turning(&places)) / 2.0),
            Shape::Box { half, .. } => Measure::Volume(8.0 * half[0] * half[1] * half[2]),
            Shape::Cylinder { radius, .. } => {
                let long = length(sub(places[1], places[0]));
                Measure::Volume(PI * radius * radius * long)
            }
            Shape::Sphere { radius, .. } => Measure::Volume(4.0 / 3.0 * PI * radius.powi(3)),
            Shape::Point(_) | Shape::Path(_) => return None,
        })
    }

    /// Its middle, where its [`Measure`] shows.
    pub fn middle(&self) -> Vec3 {
        let places = self.places();
        match self.form {
            Form::Points => middle_of(&places),
            Form::Cylinder => middle_of(&places[..places.len().min(2)]),
            Form::Box | Form::Ball => places.first().copied().unwrap_or_default(),
        }
    }
}

fn middle_of(places: &[Vec3]) -> Vec3 {
    let sum = places.iter().fold([0.0; 3], |sum, &place| add(sum, place));
    scale(sum, 1.0 / places.len().max(1) as f64)
}

/// The normal of the polygon through `places`, as long as twice its area (Newell's method).
fn turning(places: &[Vec3]) -> Vec3 {
    let Some(&first) = places.first() else {
        return [0.0; 3];
    };
    places.windows(2).fold([0.0; 3], |sum, pair| {
        add(sum, cross(sub(pair[0], first), sub(pair[1], first)))
    })
}

/// The shape `places` make by how they lie.
fn shape_of(places: &[Vec3]) -> Option<Shape> {
    let &first = places.first()?;
    let farthest = |from: &dyn Fn(Vec3) -> f64| {
        places
            .iter()
            .map(|&place| (from(place), place))
            .max_by(|a, b| a.0.total_cmp(&b.0))
    };
    let (apart, second) = farthest(&|place| length(sub(place, first)))?;
    if apart < SAME {
        return Some(Shape::Point(first));
    }
    let direction = normalized(sub(second, first))?;
    let off_line = |place: Vec3| {
        let from = sub(place, first);
        sub(from, scale(direction, dot(from, direction)))
    };
    let (beside, third) = farthest(&|place| length(off_line(place)))?;
    if beside < FLAT {
        return Some(Shape::Line {
            point: first,
            direction,
        });
    }
    let across = normalized(cross(direction, off_line(third)))?;
    if (places.iter()).any(|&place| dot(sub(place, first), across).abs() > FLAT) {
        return None;
    }
    // Facing the way the points go round.
    let facing = dot(turning(places), across);
    Some(Shape::Plane {
        point: middle_of(places),
        normal: if facing < 0.0 {
            scale(across, -1.0)
        } else {
            across
        },
    })
}

/// What a move goes about.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Guide {
    /// Turned about the line through `point` along the unit `direction`, or slid along it.
    Line { point: Vec3, direction: Vec3 },
    /// Turned about the point.
    Pivot(Vec3),
}

/// The line or point among `shapes` that a move grabbed at `at` goes about: the nearest.
pub fn guide(shapes: &[Shape], at: Vec3) -> Option<Guide> {
    shapes
        .iter()
        .filter_map(|shape| {
            let guide = match *shape {
                Shape::Point(point) => Guide::Pivot(point),
                Shape::Line { point, direction } => Guide::Line { point, direction },
                _ => return None,
            };
            Some((length(sub(shape.nearest(at), at)), guide))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, guide)| guide)
}

/// The bricks of the vehicle, for points to follow.
pub trait Bricks<B> {
    /// Where `brick` is; `None` if it's gone.
    fn place(&self, brick: &B) -> Option<BrickPlace>;

    /// A brick of `class` at a place that `fits`.
    fn find(&self, class: &str, fits: &dyn Fn(&BrickPlace) -> bool) -> Option<(B, BrickPlace)>;
}

/// Takes every relative point where its brick is now; with `search`, looking for the bricks whose
/// object is gone (or not known yet) where they were. Whether a point or its brick moved.
pub fn follow<B>(constraints: &mut [Constraint<B>], bricks: &impl Bricks<B>, search: bool) -> bool {
    let mut moved = false;
    let points = constraints
        .iter_mut()
        .flat_map(|constraint| &mut constraint.points);
    for point in points {
        let Some(on) = &mut point.on else {
            continue;
        };
        let place = match on.brick.as_ref().and_then(|brick| bricks.place(brick)) {
            Some(place) => place,
            None => {
                let (origin, offset, at) = (on.origin, on.offset, point.at);
                let fits = |place: &BrickPlace| {
                    length(sub(place.origin, origin)) < SAME_BRICK
                        && length(sub(offset.at(place), at)) < SAME_POINT
                };
                let found = search.then(|| bricks.find(&on.class, &fits)).flatten();
                match found {
                    Some((brick, place)) => {
                        on.brick = Some(brick);
                        place
                    }
                    None => {
                        on.brick = None;
                        continue;
                    }
                }
            }
        };
        let at = on.offset.at(&place);
        if at != point.at || place.origin != on.origin {
            // Rounding of what was read from a file isn't a move.
            moved |=
                length(sub(at, point.at)) > SAME || length(sub(place.origin, on.origin)) > SAME;
            point.at = at;
            on.origin = place.origin;
        }
    }
    moved
}

/// Takes the points `chosen` (by constraint, then point) away, with the constraints left without
/// points, or without one their form needs.
pub fn remove<B>(constraints: &mut Vec<Constraint<B>>, chosen: &BTreeSet<(usize, usize)>) {
    let mut index = 0;
    constraints.retain_mut(|constraint| {
        let of = index;
        index += 1;
        let before = constraint.points.len();
        let mut point = 0;
        constraint.points.retain(|_| {
            point += 1;
            !chosen.contains(&(of, point - 1))
        });
        let whole = constraint.points.len() == before;
        whole || (constraint.form == Form::Points && !constraint.points.is_empty())
    });
}

/// How many steps of the game's history a [`Timeline`] remembers.
const MOST_KEPT: usize = 200;

/// What was at each step of the game's undo history, to go back to when the game does.
#[derive(Debug)]
pub struct Timeline<T> {
    /// Where the game's history was last, and how many steps it had taken.
    seen: Option<(i64, u64)>,
    kept: Vec<(i64, T)>,
}

/// What the game's history did since it was last looked at.
#[derive(Clone, Debug, PartialEq)]
pub enum Went<T> {
    Nowhere,
    /// It took new steps.
    On,
    /// It undid or redid steps: what was there then, if it's known.
    To(Option<T>),
}

impl<T: Clone> Timeline<T> {
    pub const fn new() -> Self {
        Self {
            seen: None,
            kept: Vec::new(),
        }
    }

    /// Forgets everything (another vehicle).
    pub fn clear(&mut self) {
        self.seen = None;
        self.kept.clear();
    }

    /// Looks at the game's history: at `position`, having taken `steps` new steps in all.
    pub fn look(&mut self, position: i64, steps: u64) -> Went<T> {
        let Some((from, taken)) = self.seen.replace((position, steps)) else {
            return Went::Nowhere;
        };
        if steps != taken {
            // What was undone before the new steps can't be redone.
            let new = i64::try_from(steps.wrapping_sub(taken)).unwrap_or(i64::MAX);
            let branched = position.saturating_sub(new);
            self.kept.retain(|&(at, _)| at <= branched);
            return Went::On;
        }
        if position == from {
            return Went::Nowhere;
        }
        let there = self.kept.iter().find(|&&(at, _)| at == position);
        Went::To(there.map(|(_, state)| state.clone()))
    }

    /// Keeps `state` as what's there now (where the history was last looked at).
    pub fn keep(&mut self, state: T) {
        let Some((position, _)) = self.seen else {
            return;
        };
        self.kept.retain(|&(at, _)| at != position);
        self.kept.push((position, state));
        if self.kept.len() > MOST_KEPT {
            self.kept.remove(0);
        }
    }
}

impl<T: Clone> Default for Timeline<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const X: Vec3 = [1.0, 0.0, 0.0];
    const Y: Vec3 = [0.0, 1.0, 0.0];
    const Z: Vec3 = [0.0, 0.0, 1.0];

    fn close(a: Vec3, b: Vec3) -> bool {
        length(sub(a, b)) < 1e-6
    }

    fn at(origin: Vec3) -> BrickPlace {
        BrickPlace {
            origin,
            axes: [X, Y, Z],
            min: [-10.0, -20.0, 0.0],
            max: [10.0, 20.0, 30.0],
        }
    }

    /// Bricks as the game has them: objects (numbers) that change with every undo.
    struct Vehicle(Vec<(u32, &'static str, BrickPlace)>);

    impl Bricks<u32> for Vehicle {
        fn place(&self, brick: &u32) -> Option<BrickPlace> {
            let found = self.0.iter().find(|(object, ..)| object == brick)?;
            Some(found.2)
        }

        fn find(
            &self,
            class: &str,
            fits: &dyn Fn(&BrickPlace) -> bool,
        ) -> Option<(u32, BrickPlace)> {
            (self.0.iter())
                .find(|(_, of, place)| *of == class && fits(place))
                .map(|&(object, _, place)| (object, place))
        }
    }

    fn points(places: &[Vec3]) -> Constraint<u32> {
        let points = places.iter().map(|&place| Point::global(place)).collect();
        Constraint::new(Form::Points, points)
    }

    fn on(vehicle: &Vehicle, index: usize, place: Vec3) -> Point<u32> {
        let (object, class, at) = vehicle.0[index];
        Point::relative(place, class.into(), object, &at)
    }

    #[test]
    fn points_make_a_point_a_line_or_a_plane_by_how_they_lie() {
        assert_eq!(points(&[]).shape(), None);
        assert_eq!(points(&[Y]).shape(), Some(Shape::Point(Y)));
        assert_eq!(points(&[Y, Y]).shape(), Some(Shape::Point(Y)));
        let line = points(&[[0.0; 3], [5.0, 0.0, 0.0], [9.0, 0.0, 0.0]]);
        let Some(Shape::Line { direction, .. }) = line.shape() else {
            panic!("{:?}", line.shape());
        };
        assert!(close(direction, X));
        assert_eq!(line.measure(), Some(Measure::Length(9.0)));
        let square = points(&[
            [0.0; 3],
            [10.0, 0.0, 0.0],
            [10.0, 10.0, 0.0],
            [0.0, 10.0, 0.0],
        ]);
        let Some(Shape::Plane { point, normal }) = square.shape() else {
            panic!("{:?}", square.shape());
        };
        assert!(close(normal, Z) && close(point, [5.0, 5.0, 0.0]));
        assert_eq!(square.measure(), Some(Measure::Area(100.0)));
        assert_eq!(square.stretches().len(), 4);
        let mut turned = square.clone();
        turned.points.reverse();
        assert!(matches!(turned.shape(), Some(Shape::Plane { normal, .. })
            if close(normal, scale(Z, -1.0))));
        // Not in one plane: no shape (yet).
        let volume = points(&[[0.0; 3], X, Y, scale(Z, 10.0)]);
        assert_eq!((volume.shape(), volume.measure()), (None, None));
        assert_eq!(volume.name(), "Points");
    }

    #[test]
    fn a_far_away_plane_is_still_flat() {
        let far = [12_345.678, -9_876.5, 4_321.25];
        let tilt = normalized([1.0, 2.0, 3.0]).unwrap();
        let side = normalized(cross(tilt, X)).unwrap();
        let other = cross(tilt, side);
        // Rounded as the game's single precision does.
        let round = |place: Vec3| place.map(|value| f64::from(value as f32));
        let corners = [(0.0, 0.0), (300.0, 0.0), (300.0, 200.0), (0.0, 200.0)]
            .map(|(x, y)| round(add(far, add(scale(side, x), scale(other, y)))));
        assert!(matches!(
            points(&corners).shape(),
            Some(Shape::Plane { .. })
        ));
    }

    #[test]
    fn the_other_forms_are_made_by_their_points() {
        let form = |form, places: &[Vec3]| Constraint {
            form,
            ..points(places)
        };
        let ball = form(Form::Ball, &[[0.0; 3], [0.0, 3.0, 4.0]]);
        assert_eq!(
            ball.shape(),
            Some(Shape::Sphere {
                center: [0.0; 3],
                radius: 5.0
            })
        );
        let cylinder = form(
            Form::Cylinder,
            &[[0.0; 3], [0.0, 0.0, 10.0], [2.0, 0.0, 3.0]],
        );
        assert!(matches!(cylinder.shape(),
            Some(Shape::Cylinder { axis, radius, .. }) if close(axis, Z) && radius == 2.0));
        let Some(Measure::Volume(volume)) = cylinder.measure() else {
            panic!();
        };
        assert!((volume - 40.0 * PI).abs() < 1e-9);
        // A face's middle dragged off keeps the box square.
        let cube = form(
            Form::Box,
            &[[0.0; 3], [5.0, 0.0, 0.0], [1.0, 6.0, 0.0], [0.0, 0.0, 7.0]],
        );
        let Some(Shape::Box { axes, half, .. }) = cube.shape() else {
            panic!();
        };
        assert!(close(axes[1], Y) && half == [5.0, 6.0, 7.0]);
        assert_eq!(cube.measure(), Some(Measure::Volume(8.0 * 210.0)));
        // One of its points missing: nothing.
        assert_eq!(form(Form::Box, &[X, Y]).shape(), None);
    }

    #[test]
    fn a_point_keeps_its_place_on_a_resized_brick() {
        let corner = [10.0, 20.0, 30.0];
        let offset = Offset::of(&at([0.0; 3]), corner);
        assert!(close(offset.at(&at([0.0; 3])), corner));
        let mut bigger = at([100.0, 0.0, 0.0]);
        bigger.max = [50.0, 20.0, 30.0];
        assert!(close(offset.at(&bigger), [150.0, 20.0, 30.0]));
        // Beside the brick: as far from its side as before.
        let beside = Offset::of(&at([0.0; 3]), [25.0, 0.0, 0.0]);
        assert!(close(beside.at(&bigger), [165.0, 0.0, 0.0]));
        // A box without a size still has places.
        let mut flat = at([0.0; 3]);
        (flat.min, flat.max) = ([0.0; 3], [0.0; 3]);
        assert!(close(Offset::of(&flat, corner).at(&flat), corner));
    }

    #[test]
    fn relative_points_follow_their_brick_and_global_ones_stay() {
        let mut vehicle = Vehicle(vec![(1, "Brick", at([0.0; 3]))]);
        let mut constraints = vec![Constraint::new(
            Form::Points,
            vec![on(&vehicle, 0, [10.0, 0.0, 0.0]), Point::global([0.0; 3])],
        )];
        assert!(!follow(&mut constraints, &vehicle, true));
        // Moved, and turned a quarter about Z.
        vehicle.0[0].2 = BrickPlace {
            axes: [Y, scale(X, -1.0), Z],
            ..at([100.0, 0.0, 0.0])
        };
        assert!(follow(&mut constraints, &vehicle, true));
        let [relative, global] = &constraints[0].points[..] else {
            panic!();
        };
        assert!(close(relative.at, [100.0, 10.0, 0.0]));
        assert!(relative.is_relative() && !global.is_relative());
        assert!(close(global.at, [0.0; 3]));
    }

    #[test]
    fn a_point_whose_brick_is_deleted_is_global_until_it_is_back() {
        let mut vehicle = Vehicle(vec![(1, "Brick", at([0.0; 3])), (2, "Other", at([0.0; 3]))]);
        let mut constraints = vec![Constraint::new(
            Form::Points,
            vec![on(&vehicle, 0, [10.0, 0.0, 0.0])],
        )];
        let deleted = vehicle.0.remove(0);
        // The other brick at the same place is of another class.
        assert!(!follow(&mut constraints, &vehicle, true));
        let point = &constraints[0].points[0];
        assert!(!point.is_relative() && close(point.at, [10.0, 0.0, 0.0]));
        // Undone: the brick is back, as a new object.
        vehicle.0.push((9, deleted.1, deleted.2));
        follow(&mut constraints, &vehicle, false);
        assert!(!constraints[0].points[0].is_relative());
        assert!(!follow(&mut constraints, &vehicle, true));
        let point = &constraints[0].points[0];
        assert_eq!(point.on.as_ref().unwrap().brick, Some(9));
    }

    #[test]
    fn a_point_moved_while_its_brick_is_gone_stays_global() {
        let mut point = on(&Vehicle(vec![(1, "Brick", at([0.0; 3]))]), 0, X);
        point.move_to(Y, |_| Some(at([0.0; 3])));
        assert!(point.is_relative());
        point.move_to(Z, |_| None);
        assert_eq!(point, Point::global(Z));
    }

    #[test]
    fn undone_moves_take_their_points_back() {
        let mut vehicle = Vehicle(vec![(1, "Brick", at([0.0; 3]))]);
        let mut now = vec![Constraint::new(
            Form::Points,
            vec![on(&vehicle, 0, [10.0, 0.0, 0.0])],
        )];
        let mut timeline = Timeline::new();
        assert_eq!(timeline.look(5, 5), Went::Nowhere);
        timeline.keep(now.clone());
        // The brick is moved: a step.
        vehicle.0[0].2.origin = [50.0, 0.0, 0.0];
        assert_eq!(timeline.look(6, 6), Went::On);
        assert!(follow(&mut now, &vehicle, true));
        timeline.keep(now.clone());
        // Undone: every brick is a new object, back where it was.
        vehicle.0[0] = (7, "Brick", at([0.0; 3]));
        let Went::To(Some(there)) = timeline.look(5, 6) else {
            panic!();
        };
        now = there;
        follow(&mut now, &vehicle, true);
        assert!(now[0].points[0].is_relative());
        assert!(close(now[0].points[0].at, [10.0, 0.0, 0.0]));
        // Redone.
        vehicle.0[0] = (8, "Brick", at([50.0, 0.0, 0.0]));
        let Went::To(Some(there)) = timeline.look(6, 6) else {
            panic!();
        };
        now = there;
        follow(&mut now, &vehicle, true);
        assert!(now[0].points[0].is_relative());
        assert!(close(now[0].points[0].at, [60.0, 0.0, 0.0]));
    }

    #[test]
    fn a_new_step_after_an_undo_forgets_what_was_undone() {
        let mut timeline = Timeline::new();
        for position in 1..=3 {
            timeline.look(position, position as u64);
            timeline.keep(position);
        }
        assert_eq!(timeline.look(1, 3), Went::To(Some(1)));
        assert_eq!(timeline.look(2, 4), Went::On);
        // Not kept yet: the old 2 is gone.
        assert_eq!(timeline.look(1, 4), Went::To(Some(1)));
        assert_eq!(timeline.look(2, 4), Went::To(None));
        assert_eq!(timeline.look(3, 4), Went::To(None));
        // An undo and a new step between two looks.
        timeline.keep(30);
        assert_eq!(timeline.look(3, 5), Went::On);
        assert_eq!(timeline.look(4, 5), Went::To(None));
        assert_eq!(timeline.look(3, 5), Went::To(None));
    }

    #[test]
    fn the_nearest_line_or_point_guides_a_move() {
        let shapes = [
            Shape::Plane {
                point: [0.0; 3],
                normal: Z,
            },
            Shape::Point([100.0, 0.0, 0.0]),
            Shape::Line {
                point: [0.0; 3],
                direction: Y,
            },
        ];
        assert_eq!(
            guide(&shapes, [90.0, 0.0, 0.0]),
            Some(Guide::Pivot([100.0, 0.0, 0.0]))
        );
        assert!(matches!(
            guide(&shapes, [10.0, 500.0, 0.0]),
            Some(Guide::Line { .. })
        ));
        // Planes don't: they hold what's dragged.
        assert_eq!(guide(&shapes[..1], [0.0; 3]), None);
    }

    #[test]
    fn deleting_points_takes_what_needs_them_along() {
        let chosen = |points: &[(usize, usize)]| points.iter().copied().collect();
        let ball = Constraint {
            form: Form::Ball,
            ..points(&[X, Y])
        };
        let mut constraints = vec![points(&[X, Y, Z]), points(&[X]), ball, points(&[Y])];
        remove(&mut constraints, &chosen(&[(0, 1), (1, 0), (2, 1)]));
        assert_eq!(constraints, vec![points(&[X, Z]), points(&[Y])]);
        remove(&mut constraints, &chosen(&[]));
        assert_eq!(constraints.len(), 2);
    }
}
