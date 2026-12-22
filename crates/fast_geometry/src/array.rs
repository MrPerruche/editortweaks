//! Arrays: copies of a group of bricks laid out in a pattern (`docs/fast-edit-mode.md`, "Round 3:
//! Copy/Array"). A pattern is a list of [`Placement`]s, one per copy: where the group goes, as a turn
//! about a pivot and a shift. The original isn't in the list.
//!
//! | Pattern | Copies |
//! |---|---|
//! | [`row`] | along a direction, each one pitch (the group's length + the gap) further |
//! | [`grid`] | rows of rows along two directions |
//! | [`spread`] | along a direction, spread evenly up to a distance (the last one there) |
//! | [`ring`] | turned about an axis, each one a step further round |
//! | [`along`] | along a path (a polyline), each one a pitch further along it, turned as it turns |
//!
//! How many copies a drag makes: [`count_for`] (how many fit up to the mouse, a copy counting once
//! the mouse is past its middle) and [`ring_division`] (how many fit round for an angle dragged).
//! Copies can change step by step ([`Steps`]): rising along an axis (a helix out of a ring),
//! twisting about it, growing.

use crate::vector::{Vec3, add, cross, dot, length, normalized, scale, sub};

/// Below this (cm), a length is nothing.
const NOTHING: f64 = 1e-6;

/// The most copies a pattern makes: more would freeze the game while it makes them.
pub const MOST_COPIES: usize = 256;

/// Where one copy of the group goes: its points `p` go to `rotate(rotation, p - pivot) + pivot +
/// offset`. `step` is how many steps from the original it is (for [`Steps`]): its place in a row,
/// the sum of both in a grid, negative on the other side (both ways).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub rotation: [f64; 4],
    pub pivot: Vec3,
    pub offset: Vec3,
    pub step: i32,
    /// How much bigger the copy is than the original (1: the same), about its own pivot (see
    /// [`Steps::grow`]).
    pub scale: f64,
}

impl Placement {
    /// A copy shifted by `offset`, `step` steps away.
    pub fn shifted(offset: Vec3, step: i32) -> Self {
        Self {
            rotation: IDENTITY,
            pivot: [0.0; 3],
            offset,
            step,
            scale: 1.0,
        }
    }

    /// Where the point `point` of the original goes. A grown copy (see [`Self::scale`]) grows about
    /// `center` (the group's middle), before being placed.
    pub fn point(&self, point: Vec3, center: Vec3) -> Vec3 {
        let grown = add(center, scale(sub(point, center), self.scale));
        add(
            add(rotate(self.rotation, sub(grown, self.pivot)), self.pivot),
            self.offset,
        )
    }

    /// Where the direction `direction` of the original turns.
    pub fn direction(&self, direction: Vec3) -> Vec3 {
        rotate(self.rotation, direction)
    }

    /// The copy, then turned by `turn` about `point` (where it is).
    pub fn turned_about(&self, turn: [f64; 4], point: Vec3) -> Self {
        // p -> turn(R(p - pivot) + pivot + offset - point) + point: same pivot, the rest in the
        // offset.
        let moved = sub(add(self.pivot, self.offset), point);
        Self {
            rotation: then(self.rotation, turn),
            offset: sub(add(rotate(turn, moved), point), self.pivot),
            ..*self
        }
    }
}

/// The rotation that turns the unit `from` onto the unit `to` the shortest way (about an axis
/// square to both; half a turn about any such axis if they're opposite).
pub fn turn_between(from: Vec3, to: Vec3) -> [f64; 4] {
    let cosine = dot(from, to).clamp(-1.0, 1.0);
    match normalized(cross(from, to)) {
        Some(axis) => about(axis, cosine.acos().to_degrees()),
        None if cosine > 0.0 => IDENTITY,
        None => {
            let other = if from[0].abs() < 0.9 {
                [1.0, 0.0, 0.0]
            } else {
                [0.0, 1.0, 0.0]
            };
            about(
                normalized(cross(from, other)).unwrap_or([0.0, 0.0, 1.0]),
                180.0,
            )
        }
    }
}

/// `copies` of a group whose middle is `center` kept on the `surfaces` (`docs/fast-edit-mode.md`,
/// "Round 4: Constraints"): each copy's middle moves to the surfaces' point nearest it, and turns as
/// the surface turns from where the original's middle meets it (a row over a sphere stands on it).
pub fn onto(copies: &mut [Placement], surfaces: &[crate::shape::Shape], center: Vec3) {
    if surfaces.is_empty() {
        return;
    }
    let normal_at = |point: Vec3| surfaces.last().and_then(|shape| shape.normal_at(point));
    let start = normal_at(crate::shape::hold(surfaces, center));
    for copy in copies {
        let middle = copy.point(center, center);
        let held = crate::shape::hold(surfaces, middle);
        let mut placed = *copy;
        placed.offset = add(placed.offset, sub(held, middle));
        if let (Some(from), Some(to)) = (start, normal_at(held)) {
            // The surface's turn, applied on top of the copy's own.
            let from = copy.direction(from);
            placed = placed.turned_about(turn_between(from, to), held);
        }
        *copy = placed;
    }
}

/// The rotation that turns nothing.
pub const IDENTITY: [f64; 4] = [0.0, 0.0, 0.0, 1.0];

/// The rotation by `degrees` about the unit `axis` (right-handed).
pub fn about(axis: Vec3, degrees: f64) -> [f64; 4] {
    let half = degrees.to_radians() / 2.0;
    let sine = half.sin();
    [axis[0] * sine, axis[1] * sine, axis[2] * sine, half.cos()]
}

/// `vector` turned by the rotation `q` (length 1).
pub fn rotate(q: [f64; 4], vector: Vec3) -> Vec3 {
    crate::rotation::rotate(q, vector)
}

/// The rotation `first`, then `second`.
pub fn then(first: [f64; 4], second: [f64; 4]) -> [f64; 4] {
    let [ax, ay, az, aw] = second;
    let [bx, by, bz, bw] = first;
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

/// How many copies a drag `distance` past the group's end makes, for copies `length` long with
/// `gap` between them: a copy counts once the mouse is past its middle. None for a drag back.
pub fn count_for(distance: f64, length: f64, gap: f64) -> usize {
    let pitch = length + gap;
    if pitch <= NOTHING || distance <= 0.0 {
        return 0;
    }
    // Copy k (from 1) ends k pitches past the original's end, its middle half a length before.
    let count = ((distance + length / 2.0) / pitch).floor();
    (count.max(0.0) as usize).min(MOST_COPIES)
}

/// A row: `count` copies along the unit `direction`, each `pitch` further; with `both_ways`, as
/// many the other way too.
pub fn row(direction: Vec3, pitch: f64, count: usize, both_ways: bool) -> Vec<Placement> {
    let count = count.min(MOST_COPIES);
    let mut copies = Vec::with_capacity(if both_ways { 2 * count } else { count });
    for step in 1..=count as i32 {
        copies.push(Placement::shifted(
            scale(direction, pitch * f64::from(step)),
            step,
        ));
        if both_ways {
            copies.push(Placement::shifted(
                scale(direction, -pitch * f64::from(step)),
                -step,
            ));
        }
    }
    copies
}

/// A grid: `counts[0]` copies along `directions[0]` (unit) by `pitches[0]`, and rows of them along
/// `directions[1]`; with `both_ways`, on both sides of the original along each. At most
/// [`MOST_COPIES`]: the rows past that are left out.
pub fn grid(
    directions: [Vec3; 2],
    pitches: [f64; 2],
    counts: [usize; 2],
    both_ways: bool,
) -> Vec<Placement> {
    let range = |count: usize| {
        let count = count.min(MOST_COPIES) as i32;
        if both_ways { -count..=count } else { 0..=count }
    };
    let mut copies = Vec::new();
    'rows: for second in range(counts[1]) {
        for first in range(counts[0]) {
            if first == 0 && second == 0 {
                continue;
            }
            if copies.len() >= MOST_COPIES {
                break 'rows;
            }
            let offset = add(
                scale(directions[0], pitches[0] * f64::from(first)),
                scale(directions[1], pitches[1] * f64::from(second)),
            );
            copies.push(Placement::shifted(offset, first.abs() + second.abs()));
        }
    }
    copies
}

/// `count` copies along the unit `direction`, spread evenly up to `distance` (the last one shifted
/// that far); with `both_ways`, as many the other way too.
pub fn spread(direction: Vec3, distance: f64, count: usize, both_ways: bool) -> Vec<Placement> {
    if count == 0 {
        return Vec::new();
    }
    row(direction, distance / count as f64, count, both_ways)
}

/// A ring: `count` copies turned about the line through `pivot` along the unit `axis`, each `step`
/// degrees further round; with `both_ways`, as many the other way too.
pub fn ring(pivot: Vec3, axis: Vec3, step: f64, count: usize, both_ways: bool) -> Vec<Placement> {
    let count = count.min(MOST_COPIES);
    let mut copies = Vec::new();
    for index in 1..=count as i32 {
        for sign in if both_ways {
            [1, -1].as_slice()
        } else {
            [1].as_slice()
        } {
            copies.push(Placement {
                rotation: about(axis, step * f64::from(index * sign)),
                pivot,
                offset: [0.0; 3],
                step: index * sign,
                scale: 1.0,
            });
        }
    }
    copies
}

/// How many equal steps a full turn takes for `degrees` dragged round: the nearest whole number of
/// them (at least 2, at most [`MOST_COPIES`] + 1). A ring of that many has one fewer copies.
pub fn ring_division(degrees: f64) -> usize {
    let degrees = degrees.abs();
    if degrees <= NOTHING {
        return MOST_COPIES + 1;
    }
    ((360.0 / degrees).round() as usize).clamp(2, MOST_COPIES + 1)
}

/// The angle (degrees) from `from` to `to` about the unit `axis`, both seen across it: -180 to 180.
/// `None` if either is along the axis.
pub fn angle_about(axis: Vec3, from: Vec3, to: Vec3) -> Option<f64> {
    let from = normalized(sub(from, scale(axis, dot(from, axis))))?;
    let to = normalized(sub(to, scale(axis, dot(to, axis))))?;
    let sine = dot(cross(from, to), axis);
    Some(sine.atan2(dot(from, to)).to_degrees())
}

/// Copies along a path (`points`, a polyline from the group's place): `count` copies, each `pitch`
/// further along it, turned as the path turns from its start (the group lies along its first
/// stretch). Fewer if the path ends first.
pub fn along(points: &[Vec3], pitch: f64, count: usize) -> Vec<Placement> {
    let count = count.min(MOST_COPIES);
    let Some(&start) = points.first() else {
        return Vec::new();
    };
    let Some(first_tangent) = tangent_at(points, 0) else {
        return Vec::new();
    };
    let total = path_length(points);
    let mut copies = Vec::new();
    for step in 1..=count {
        let distance = pitch * step as f64;
        if distance > total + NOTHING {
            break;
        }
        let Some((point, stretch)) = point_along(points, distance) else {
            break;
        };
        let tangent = tangent_at(points, stretch).unwrap_or(first_tangent);
        let rotation = between(first_tangent, tangent);
        copies.push(Placement {
            rotation,
            pivot: start,
            offset: sub(point, start),
            step: step as i32,
            scale: 1.0,
        });
    }
    copies
}

/// A polyline's length.
pub fn path_length(points: &[Vec3]) -> f64 {
    points
        .windows(2)
        .map(|pair| length(sub(pair[1], pair[0])))
        .sum()
}

/// The point `distance` along the polyline, and the stretch it's on (the index of its first point).
pub fn point_along(points: &[Vec3], distance: f64) -> Option<(Vec3, usize)> {
    let mut left = distance.max(0.0);
    for (index, pair) in points.windows(2).enumerate() {
        let stretch = length(sub(pair[1], pair[0]));
        if left <= stretch || index + 2 == points.len() {
            let share = if stretch > NOTHING {
                (left / stretch).min(1.0)
            } else {
                0.0
            };
            return Some((add(pair[0], scale(sub(pair[1], pair[0]), share)), index));
        }
        left -= stretch;
    }
    points.first().map(|&point| (point, 0))
}

/// The direction of the polyline's stretch `index` (the first one with a length from there).
fn tangent_at(points: &[Vec3], index: usize) -> Option<Vec3> {
    points
        .windows(2)
        .skip(index)
        .find_map(|pair| normalized(sub(pair[1], pair[0])))
}

/// The smallest rotation turning the unit `from` into the unit `to`.
pub fn between(from: Vec3, to: Vec3) -> [f64; 4] {
    let cosine = dot(from, to).clamp(-1.0, 1.0);
    let axis = cross(from, to);
    match normalized(axis) {
        Some(axis) => about(axis, cosine.acos().to_degrees()),
        None if cosine > 0.0 => IDENTITY,
        // Opposite: half a turn about any direction across.
        None => {
            let other = if from[0].abs() < 0.9 {
                [1.0, 0.0, 0.0]
            } else {
                [0.0, 1.0, 0.0]
            };
            let across = normalized(cross(from, other)).unwrap_or([0.0, 0.0, 1.0]);
            about(across, 180.0)
        }
    }
}

/// How copies change step by step, by their [`Placement::step`]: each step rises `rise` cm along
/// one direction and twists `twist` degrees about another (through the copy's own middle), and grows
/// by `grow` of the original's size (0.1: 10 % bigger each step; never below a tenth of it).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Steps {
    pub rise: f64,
    pub twist: f64,
    pub grow: f64,
}

impl Steps {
    pub fn is_none(&self) -> bool {
        self.rise == 0.0 && self.twist == 0.0 && self.grow == 0.0
    }

    /// `copies` changed step by step: the twist turns each copy about the line along `twist` through
    /// its own middle (`center`, the original's middle, where it goes), the rise shifts it along
    /// `rise` (both of length 1).
    pub fn apply(&self, copies: &mut [Placement], rise: Vec3, twist: Vec3, center: Vec3) {
        if self.is_none() {
            return;
        }
        for copy in copies {
            let steps = f64::from(copy.step);
            let middle = copy.point(center, center);
            if self.twist != 0.0 {
                let twist = about(copy.direction(twist), self.twist * steps);
                // Turned about its middle where it is: the pivot moves there, the rest follows.
                let rotation = then(copy.rotation, twist);
                let placed = add(rotate(rotation, sub(center, copy.pivot)), copy.pivot);
                copy.offset = sub(middle, placed);
                copy.rotation = rotation;
            }
            copy.offset = add(copy.offset, scale(rise, self.rise * steps));
            copy.scale = (1.0 + self.grow * steps).max(0.1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        length(sub(a, b)) < 1e-9
    }

    const X: Vec3 = [1.0, 0.0, 0.0];
    const Y: Vec3 = [0.0, 1.0, 0.0];
    const Z: Vec3 = [0.0, 0.0, 1.0];

    #[test]
    fn a_copy_counts_once_the_mouse_is_past_its_middle() {
        // 20 long, touching: the first copy's middle is 10 past the end.
        assert_eq!(count_for(9.9, 20.0, 0.0), 0);
        assert_eq!(count_for(10.1, 20.0, 0.0), 1);
        assert_eq!(count_for(29.9, 20.0, 0.0), 1);
        assert_eq!(count_for(30.1, 20.0, 0.0), 2);
        // With a gap of 10: copies at 30 and 60 (their ends), middles at 20 and 50.
        assert_eq!(count_for(19.0, 20.0, 10.0), 0);
        assert_eq!(count_for(21.0, 20.0, 10.0), 1);
        assert_eq!(count_for(51.0, 20.0, 10.0), 2);
    }

    #[test]
    fn a_drag_back_or_a_flat_group_makes_none() {
        assert_eq!(count_for(-50.0, 20.0, 0.0), 0);
        assert_eq!(count_for(50.0, 0.0, 0.0), 0);
        assert_eq!(count_for(1e9, 1.0, 0.0), MOST_COPIES);
    }

    #[test]
    fn a_row_steps_by_its_pitch_on_one_or_both_sides() {
        let copies = row(X, 25.0, 3, false);
        let offsets: Vec<Vec3> = copies.iter().map(|copy| copy.offset).collect();
        assert_eq!(
            offsets,
            [[25.0, 0.0, 0.0], [50.0, 0.0, 0.0], [75.0, 0.0, 0.0]]
        );
        assert_eq!(copies[2].step, 3);
        let both = row(Y, 10.0, 2, true);
        assert_eq!(both.len(), 4);
        assert!(
            both.iter()
                .any(|copy| close(copy.offset, [0.0, -20.0, 0.0]))
        );
        assert!(both.iter().any(|copy| copy.step == -2));
    }

    #[test]
    fn a_grid_leaves_out_the_original_and_stops_at_the_most() {
        let copies = grid([X, Y], [10.0, 20.0], [2, 1], false);
        // 3 x 2 places, less the original.
        assert_eq!(copies.len(), 5);
        assert!(copies.iter().all(|copy| copy.offset != [0.0; 3]));
        assert!(
            copies
                .iter()
                .any(|copy| close(copy.offset, [20.0, 20.0, 0.0]))
        );
        let both = grid([X, Y], [1.0, 1.0], [1, 1], true);
        assert_eq!(both.len(), 8);
        let huge = grid([X, Y], [1.0, 1.0], [100, 100], false);
        assert_eq!(huge.len(), MOST_COPIES);
    }

    #[test]
    fn a_spread_puts_the_last_copy_at_the_distance() {
        let copies = spread(Z, 90.0, 3, false);
        assert!(close(copies[0].offset, [0.0, 0.0, 30.0]));
        assert!(close(copies[2].offset, [0.0, 0.0, 90.0]));
        assert!(spread(Z, 90.0, 0, false).is_empty());
    }

    #[test]
    fn a_ring_turns_each_copy_one_step_further_about_its_axis() {
        let pivot = [10.0, 0.0, 0.0];
        let copies = ring(pivot, Z, 90.0, 3, false);
        assert_eq!(copies.len(), 3);
        // A point 10 past the pivot along X goes round it.
        let point = [20.0, 0.0, 0.0];
        assert!(close(copies[0].point(point, point), [10.0, 10.0, 0.0]));
        assert!(close(copies[1].point(point, point), [0.0, 0.0, 0.0]));
        assert!(close(copies[2].point(point, point), [10.0, -10.0, 0.0]));
        assert!(close(copies[0].direction(X), Y));
    }

    #[test]
    fn a_full_turn_divides_into_the_nearest_whole_number_of_steps() {
        assert_eq!(ring_division(90.0), 4);
        assert_eq!(ring_division(100.0), 4);
        assert_eq!(ring_division(-60.0), 6);
        assert_eq!(ring_division(300.0), 2);
        assert_eq!(ring_division(0.0), MOST_COPIES + 1);
    }

    #[test]
    fn angles_about_an_axis_have_a_sign() {
        assert!((angle_about(Z, X, Y).unwrap() - 90.0).abs() < 1e-9);
        assert!((angle_about(Z, Y, X).unwrap() + 90.0).abs() < 1e-9);
        // Seen across the axis: what's along it doesn't count.
        assert!(
            (angle_about(Z, [1.0, 0.0, 5.0], [-1.0, 0.0, -3.0])
                .unwrap()
                .abs()
                - 180.0)
                .abs()
                < 1e-9
        );
        assert!(angle_about(Z, Z, X).is_none());
    }

    #[test]
    fn copies_along_a_path_turn_with_it() {
        // Along X for 20, then along Y for 20.
        let path = [[0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [20.0, 20.0, 0.0]];
        let copies = along(&path, 10.0, 10);
        // 4 fit (10, 20, 30, 40), the path is 40 long.
        assert_eq!(copies.len(), 4);
        assert!(close(copies[0].point([0.0; 3], [0.0; 3]), [10.0, 0.0, 0.0]));
        assert!(close(copies[0].direction(X), X));
        assert!(close(
            copies[2].point([0.0; 3], [0.0; 3]),
            [20.0, 10.0, 0.0]
        ));
        assert!(close(copies[2].direction(X), Y));
        assert!(along(&path[..1], 10.0, 3).is_empty());
    }

    #[test]
    fn the_smallest_rotation_between_directions_even_opposite() {
        assert!(close(rotate(between(X, Y), X), Y));
        assert!(close(rotate(between(X, X), X), X));
        assert!(close(
            rotate(between(X, [-1.0, 0.0, 0.0]), X),
            [-1.0, 0.0, 0.0]
        ));
    }

    #[test]
    fn rotations_compose_first_then_second() {
        let quarter_z = about(Z, 90.0);
        let quarter_x = about(X, 90.0);
        // X turns to Y about Z, then Y to Z about X.
        assert!(close(rotate(then(quarter_z, quarter_x), X), Z));
    }

    #[test]
    fn a_ring_that_rises_is_a_helix() {
        let mut copies = ring([0.0; 3], Z, 90.0, 4, false);
        let steps = Steps {
            rise: 5.0,
            ..Steps::default()
        };
        steps.apply(&mut copies, Z, Z, [10.0, 0.0, 0.0]);
        let point = [10.0, 0.0, 0.0];
        assert!(close(copies[0].point(point, point), [0.0, 10.0, 5.0]));
        assert!(close(copies[3].point(point, point), [10.0, 0.0, 20.0]));
    }

    #[test]
    fn a_twist_turns_each_copy_about_its_own_middle() {
        let mut copies = row(X, 10.0, 2, false);
        let center = [0.0, 0.0, 0.0];
        let steps = Steps {
            twist: 90.0,
            ..Steps::default()
        };
        steps.apply(&mut copies, X, X, center);
        // Middles stay on the row.
        assert!(close(copies[0].point(center, center), [10.0, 0.0, 0.0]));
        assert!(close(copies[1].point(center, center), [20.0, 0.0, 0.0]));
        // Turned a quarter, then a half about X.
        assert!(close(copies[0].direction(Y), Z));
        assert!(close(copies[1].direction(Y), [0.0, -1.0, 0.0]));
    }

    #[test]
    fn growing_copies_grow_about_their_middle() {
        let mut copies = row(X, 10.0, 2, false);
        let center = [0.0, 0.0, 0.0];
        let steps = Steps {
            grow: 0.5,
            ..Steps::default()
        };
        steps.apply(&mut copies, X, X, center);
        assert_eq!(copies[1].scale, 2.0);
        // A point 1 above the middle is 2 above the second copy's.
        assert!(close(
            copies[1].point([0.0, 0.0, 1.0], center),
            [20.0, 0.0, 2.0]
        ));
        let mut shrinking = row(X, 10.0, 30, false);
        Steps {
            grow: -0.5,
            ..Steps::default()
        }
        .apply(&mut shrinking, X, X, center);
        assert!(shrinking.iter().all(|copy| copy.scale >= 0.1));
    }

    #[test]
    fn turning_a_copy_about_a_point_keeps_that_point() {
        let copy = Placement::shifted([10.0, 0.0, 0.0], 1);
        let turned = copy.turned_about(about(Z, 90.0), [10.0, 0.0, 0.0]);
        // The original's origin went to (10, 0, 0), which stays; (1, 0, 0) turns to (10, 1, 0).
        assert!(close(turned.point([0.0; 3], [0.0; 3]), [10.0, 0.0, 0.0]));
        assert!(close(turned.point(X, [0.0; 3]), [10.0, 1.0, 0.0]));
    }

    #[test]
    fn the_rotation_between_two_directions_turns_one_onto_the_other() {
        let turn = turn_between(X, Y);
        assert!(close(rotate(turn, X), Y));
        assert!(close(rotate(turn_between(Z, Z), X), X));
        let back = turn_between(X, [-1.0, 0.0, 0.0]);
        assert!(close(rotate(back, X), [-1.0, 0.0, 0.0]));
    }

    #[test]
    fn copies_over_a_sphere_stand_on_it() {
        use crate::shape::Shape;
        let sphere = Shape::Sphere {
            center: [0.0; 3],
            radius: 100.0,
        };
        // The original on top of the sphere, a copy shifted far along X.
        let mut copies = row(X, 100.0, 1, false);
        onto(&mut copies, &[sphere], [0.0, 0.0, 100.0]);
        let middle = copies[0].point([0.0, 0.0, 100.0], [0.0, 0.0, 100.0]);
        assert!((length(middle) - 100.0).abs() < 1e-6, "{middle:?}");
        // Its up (Z) points out of the sphere where it is.
        let up = copies[0].direction(Z);
        assert!(
            close(up, normalized(middle).unwrap()),
            "{up:?} at {middle:?}"
        );
    }
}
