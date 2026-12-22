//! Lines in the world as they show on the screen: cut to what the camera can see, sampled evenly
//! on the screen rather than in the world, cut to a rectangle, and split into dashes.

use crate::vector::{Vec3, add, cross, dot, normalized, scale, sub};

/// How far to the sides of its middle the view is taken to reach, per unit of depth: more than any
/// field of view shows (a tangent; 143 degrees), so nothing seen is cut.
const WIDEST: f64 = 3.0;

/// Where a perspective camera is and looks.
#[derive(Clone, Copy, Debug)]
pub struct Lens {
    pub eye: Vec3,
    /// The camera's own direction (length 1), not that of a ray through the mouse.
    pub forward: Vec3,
    right: Vec3,
    down: Vec3,
}

impl Lens {
    /// Looking along `forward` (length 1), `right` being about the screen's right. `None` if that's
    /// along `forward`.
    pub fn new(eye: Vec3, forward: Vec3, right: Vec3) -> Option<Self> {
        let right = normalized(sub(right, scale(forward, dot(right, forward))))?;
        Some(Self {
            eye,
            forward,
            right,
            down: cross(forward, right),
        })
    }

    /// How far in front of the eye `point` is.
    pub fn depth(&self, point: Vec3) -> f64 {
        dot(sub(point, self.eye), self.forward)
    }

    /// Where `point` (in front of the eye) shows, per unit of depth.
    fn shown(&self, point: Vec3) -> [f64; 2] {
        let from = sub(point, self.eye);
        let depth = dot(from, self.forward);
        [dot(from, self.right) / depth, dot(from, self.down) / depth]
    }

    /// How long the line between `ends` (both in front of the eye) shows, per unit of depth.
    pub fn shown_length(&self, ends: [Vec3; 2]) -> f64 {
        let [a, b] = ends.map(|end| self.shown(end));
        (b[0] - a[0]).hypot(b[1] - a[1])
    }

    /// The part of the line between `ends` at least `nearest` in front of the eye and not far
    /// beside what any view shows.
    pub fn clip(&self, ends: [Vec3; 2], nearest: f64) -> Option<[Vec3; 2]> {
        let insides = ends.map(|end| {
            let from = sub(end, self.eye);
            let reach = WIDEST * dot(from, self.forward);
            let (right, down) = (dot(from, self.right), dot(from, self.down));
            [
                dot(from, self.forward) - nearest,
                reach - right,
                reach + right,
                reach - down,
                reach + down,
            ]
        });
        let [from, to] = cut(insides[0].into_iter().zip(insides[1]))?;
        let along = sub(ends[1], ends[0]);
        let at = |share: f64| match share {
            0.0 => ends[0],
            1.0 => ends[1],
            share => add(ends[0], scale(along, share)),
        };
        Some([at(from), at(to)])
    }

    /// The share of the way from one end to the other, `depths` in front of the eye, of the point
    /// that shows at `share` of the way on the screen.
    pub fn share_along(depths: [f64; 2], share: f64) -> f64 {
        let near = share * depths[0];
        let sum = (1.0 - share) * depths[1] + near;
        if sum > 0.0 { near / sum } else { share }
    }
}

/// The stretch of a line inside all of some borders, as shares of it: each given by how far inside
/// its start and its end are (negative: outside).
fn cut(borders: impl Iterator<Item = (f64, f64)>) -> Option<[f64; 2]> {
    let (mut from, mut to) = (0.0_f64, 1.0_f64);
    for (start, end) in borders {
        match (start >= 0.0, end >= 0.0) {
            (true, true) => {}
            (false, false) => return None,
            (false, true) => from = from.max(start / (start - end)),
            (true, false) => to = to.min(start / (start - end)),
        }
    }
    (from < to).then_some([from, to])
}

/// The stretch of the line between `ends` inside the rectangle from 0 to `size`, as shares of it.
pub fn inside(ends: [[f32; 2]; 2], size: [f32; 2]) -> Option<[f64; 2]> {
    let [start, end] = ends.map(|end| end.map(f64::from));
    let size = size.map(f64::from);
    cut((0..2).flat_map(|axis| {
        [
            (start[axis], end[axis]),
            (size[axis] - start[axis], size[axis] - end[axis]),
        ]
    }))
}

/// A few dashes in a row: where they start along the line, how long they are together, and how
/// many (a power of two).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dashes {
    pub from: f64,
    pub length: f64,
    pub count: u32,
}

/// The most dashes in one of [`dashes`]' pieces.
pub const MOST_DASHES: u32 = 32;

/// The dashes of a line `length` long, `period` from one to the next (stretched a little to end
/// with a whole one), those wholly within `[from, to]` of it.
pub fn dashes(length: f64, [from, to]: [f64; 2], period: f64) -> Vec<Dashes> {
    /// How far past a border a dash may be and still be within it (of a dash).
    const SLACK: f64 = 1e-3;
    if !(length > 0.0 && period > 0.0) {
        return Vec::new();
    }
    let period = length / (length / period).round().max(1.0);
    let first = (from / period - SLACK).ceil().max(0.0);
    let mut left = ((to / period + SLACK).floor() - first).max(0.0) as u32;
    let mut at = first * period;
    let mut pieces = Vec::new();
    while left > 0 {
        let count = MOST_DASHES.min(1 << left.ilog2());
        let length = period * f64::from(count);
        pieces.push(Dashes {
            from: at,
            length,
            count,
        });
        at += length;
        left -= count;
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    fn off_line(point: Vec3, [start, end]: [Vec3; 2]) -> f64 {
        let along = normalized(sub(end, start)).unwrap();
        crate::vector::length(cross(sub(point, start), along))
    }

    fn lens() -> Lens {
        Lens::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]).unwrap()
    }

    #[test]
    fn a_line_across_the_view_stays_whole() {
        let ends = [[100.0, -90.0, 0.0], [100.0, 90.0, 0.0]];
        assert_eq!(lens().clip(ends, 1.0), Some(ends));
    }

    #[test]
    fn a_line_passing_the_camera_is_cut_in_front_of_it() {
        let ends = [[-500.0, 20.0, 5.0], [500.0, 20.0, 5.0]];
        let [start, end] = lens().clip(ends, 1.0).unwrap();
        assert!(lens().depth(start) >= 1.0 - 1e-9);
        assert_eq!(end, ends[1]);
        assert!(off_line(start, ends) < 1e-9);
        // At the side of the widest view: 20 to the right shows from 20 / 3 ahead.
        assert!((start[0] - 20.0 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn a_line_behind_or_far_beside_goes() {
        assert!(
            lens()
                .clip([[-5.0, 0.0, 0.0], [-1.0, 9.0, 0.0]], 1.0)
                .is_none()
        );
        assert!(
            lens()
                .clip([[1.0, 50.0, 0.0], [2.0, 90.0, 0.0]], 1.0)
                .is_none()
        );
    }

    #[test]
    fn halfway_on_the_screen_is_nearer_the_near_end() {
        let ends = [[10.0, -10.0, 0.0], [1000.0, 1000.0, 0.0]];
        let share = Lens::share_along([10.0, 1000.0], 0.5);
        let at = add(ends[0], scale(sub(ends[1], ends[0]), share));
        // The ends show at -1 and 1: the middle at 0.
        assert!(lens().shown(at)[0].abs() < 1e-9);
        assert!(share < 0.02);
        assert_eq!(Lens::share_along([10.0, 10.0], 0.25), 0.25);
    }

    #[test]
    fn a_line_is_cut_to_the_rectangle() {
        let size = [100.0, 50.0];
        assert_eq!(inside([[10.0, 10.0], [90.0, 40.0]], size), Some([0.0, 1.0]));
        assert_eq!(
            inside([[-100.0, 25.0], [300.0, 25.0]], size),
            Some([0.25, 0.5])
        );
        assert_eq!(inside([[-10.0, 0.0], [-1.0, 50.0]], size), None);
        // Past a corner: each side alone would keep some of it.
        assert_eq!(inside([[-10.0, 20.0], [20.0, -50.0]], size), None);
    }

    #[test]
    fn dashes_fill_the_line() {
        let pieces = dashes(1003.0, [0.0, 1003.0], 10.0);
        assert_eq!(pieces.iter().map(|piece| piece.count).sum::<u32>(), 100);
        assert!(pieces.iter().all(|piece| piece.count <= MOST_DASHES));
        let last = pieces.last().unwrap();
        assert!((last.from + last.length - 1003.0).abs() < 1e-6);
        assert!(pieces.len() < 8);
    }

    #[test]
    fn a_huge_line_only_gets_the_dashes_that_show() {
        let shown = [500_000.0, 500_900.0];
        let pieces = dashes(1e6, shown, 9.0);
        let count: u32 = pieces.iter().map(|piece| piece.count).sum();
        assert!((98..=100).contains(&count));
        for piece in pieces {
            assert!(piece.from >= shown[0] - 0.1);
            assert!(piece.from + piece.length <= shown[1] + 0.1);
        }
    }

    #[test]
    fn a_short_line_is_one_dash() {
        assert_eq!(
            dashes(3.0, [0.0, 3.0], 10.0),
            [Dashes {
                from: 0.0,
                length: 3.0,
                count: 1
            }]
        );
        assert!(dashes(0.0, [0.0, 0.0], 10.0).is_empty());
    }
}
