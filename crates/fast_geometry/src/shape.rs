//! Constraint shapes (`docs/fast-edit-mode.md`, "Round 4: Constraints"): what Fast Edit's tools keep
//! points on. Each shape gives the point of it nearest a point ([`Shape::nearest`]), where a line
//! meets it ([`Shape::along_line`], for drags that can only go one way), and which way it faces at a
//! point ([`Shape::normal_at`], to turn copies with a surface). Several shapes at once keep a point
//! where they meet ([`hold`]): two planes a line, a plane and a sphere a circle.

use crate::vector::{Vec3, add, cross, dot, length, normalized, scale, sub};

/// Below this, a length is nothing.
const NOTHING: f64 = 1e-9;

/// A shape points are kept on.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Point(Vec3),
    /// The line through `point` along the unit `direction`.
    Line {
        point: Vec3,
        direction: Vec3,
    },
    /// The plane through `point` across the unit `normal`.
    Plane {
        point: Vec3,
        normal: Vec3,
    },
    Sphere {
        center: Vec3,
        radius: f64,
    },
    /// The (endless) cylinder about the line through `point` along the unit `axis`.
    Cylinder {
        point: Vec3,
        axis: Vec3,
        radius: f64,
    },
    /// The surface of a box: its middle, its unit axes (square to each other) and half its size
    /// along each.
    Box {
        center: Vec3,
        axes: [Vec3; 3],
        half: Vec3,
    },
    /// A path: the polyline through its points.
    Path(Vec<Vec3>),
}

impl Shape {
    /// What it is, in a word.
    pub fn name(&self) -> &'static str {
        match self {
            Shape::Point(_) => "Point",
            Shape::Line { .. } => "Line",
            Shape::Plane { .. } => "Plane",
            Shape::Sphere { .. } => "Sphere",
            Shape::Cylinder { .. } => "Cylinder",
            Shape::Box { .. } => "Box",
            Shape::Path(_) => "Path",
        }
    }

    /// Its point nearest `point`.
    pub fn nearest(&self, point: Vec3) -> Vec3 {
        match *self {
            Shape::Point(at) => at,
            Shape::Line {
                point: on,
                direction,
            } => add(on, scale(direction, dot(sub(point, on), direction))),
            Shape::Plane { point: on, normal } => {
                sub(point, scale(normal, dot(sub(point, on), normal)))
            }
            Shape::Sphere { center, radius } => {
                let out = normalized(sub(point, center)).unwrap_or([0.0, 0.0, 1.0]);
                add(center, scale(out, radius))
            }
            Shape::Cylinder {
                point: on,
                axis,
                radius,
            } => {
                let foot = add(on, scale(axis, dot(sub(point, on), axis)));
                let out = normalized(sub(point, foot)).unwrap_or_else(|| any_across(axis));
                add(foot, scale(out, radius))
            }
            Shape::Box { center, axes, half } => box_nearest(center, axes, half, point),
            Shape::Path(ref path) => path_nearest(path, point).0,
        }
    }

    /// Which way it faces at `point` (on it): out of a sphere, a cylinder or a box, a plane's
    /// normal, along a path's direction there; `None` for a point or a line.
    pub fn normal_at(&self, point: Vec3) -> Option<Vec3> {
        match *self {
            Shape::Point(_) | Shape::Line { .. } => None,
            Shape::Plane { normal, .. } => Some(normal),
            Shape::Sphere { center, .. } => normalized(sub(point, center)),
            Shape::Cylinder {
                point: on, axis, ..
            } => {
                let foot = add(on, scale(axis, dot(sub(point, on), axis)));
                normalized(sub(point, foot))
            }
            Shape::Box { center, axes, half } => {
                let local = axes.map(|axis| dot(sub(point, center), axis));
                let face = (0..3).max_by(|&a, &b| {
                    let share = |axis: usize| local[axis].abs() / half[axis].max(NOTHING);
                    share(a).total_cmp(&share(b))
                })?;
                Some(scale(axes[face], local[face].signum()))
            }
            Shape::Path(ref points) => {
                let (_, stretch) = path_nearest(points, point);
                normalized(sub(*points.get(stretch + 1)?, points[stretch]))
            }
        }
    }

    /// Where the line through `origin` along the unit `direction` meets it, the meeting nearest
    /// `near`; for a point, a line or a path (which a line seldom meets), the line's point nearest
    /// to it. `None` if they never meet (parallel to a plane, past a sphere).
    pub fn along_line(&self, origin: Vec3, direction: Vec3, near: Vec3) -> Option<Vec3> {
        let on_line = |distance: f64| add(origin, scale(direction, distance));
        let nearest_of = |distances: &[f64]| {
            distances
                .iter()
                .map(|&distance| on_line(distance))
                .min_by(|a, b| length(sub(*a, near)).total_cmp(&length(sub(*b, near))))
        };
        match *self {
            Shape::Point(at) => Some(on_line(dot(sub(at, origin), direction))),
            Shape::Line {
                point,
                direction: other,
            } => {
                // The two lines' closest points: on ours, the one facing the other line.
                let across = sub(origin, point);
                let cosine = dot(direction, other);
                let denominator = 1.0 - cosine * cosine;
                if denominator < 1e-9 {
                    return Some(on_line(dot(sub(near, origin), direction)));
                }
                let distance = (cosine * dot(other, across) - dot(direction, across)) / denominator;
                Some(on_line(distance))
            }
            Shape::Plane { point, normal } => {
                let cosine = dot(direction, normal);
                if cosine.abs() < 1e-9 {
                    return None;
                }
                Some(on_line(dot(sub(point, origin), normal) / cosine))
            }
            Shape::Sphere { center, radius } => {
                let distances = sphere_hits(origin, direction, center, radius);
                nearest_of(&distances)
            }
            Shape::Cylinder {
                point,
                axis,
                radius,
            } => {
                // Seen across the axis, a circle.
                let flat = |vector: Vec3| sub(vector, scale(axis, dot(vector, axis)));
                let from = flat(sub(origin, point));
                let way = flat(direction);
                let a = dot(way, way);
                if a < 1e-12 {
                    return None;
                }
                let b = 2.0 * dot(from, way);
                let c = dot(from, from) - radius * radius;
                let discriminant = b * b - 4.0 * a * c;
                if discriminant < 0.0 {
                    return None;
                }
                let root = discriminant.sqrt();
                nearest_of(&[(-b - root) / (2.0 * a), (-b + root) / (2.0 * a)])
            }
            Shape::Box { center, axes, half } => {
                let local_origin = axes.map(|axis| dot(sub(origin, center), axis));
                let local_way = axes.map(|axis| dot(direction, axis));
                let mut distances = Vec::new();
                for axis in 0..3 {
                    if local_way[axis].abs() < 1e-12 {
                        continue;
                    }
                    for side in [-1.0, 1.0] {
                        let distance = (side * half[axis] - local_origin[axis]) / local_way[axis];
                        let inside = (0..3).filter(|&other| other != axis).all(|other| {
                            (local_origin[other] + local_way[other] * distance).abs()
                                <= half[other] + 1e-9
                        });
                        if inside {
                            distances.push(distance);
                        }
                    }
                }
                nearest_of(&distances)
            }
            Shape::Path(ref path) => {
                let target = path_nearest(path, near).0;
                Some(on_line(dot(sub(target, origin), direction)))
            }
        }
    }
}

/// `point` kept on every one of `shapes` as well as it can: projected onto each in turn, again and
/// again (where convex shapes meet, this finds a point they share; elsewhere a point near them
/// all). The last shape counts the most: the point ends on it.
pub fn hold(shapes: &[Shape], point: Vec3) -> Vec3 {
    match shapes {
        [] => point,
        [only] => only.nearest(point),
        _ => {
            let mut held = point;
            for _ in 0..32 {
                let before = held;
                for shape in shapes {
                    held = shape.nearest(held);
                }
                if length(sub(held, before)) < 1e-7 {
                    break;
                }
            }
            held
        }
    }
}

/// Where the mouse ray (from `origin` along the unit `direction`) puts a point kept on every one of
/// `shapes`: where the ray meets the last shape (the meeting nearest `near`, the point held so far),
/// else the ray's point nearest `near`, then held on them all (see [`hold`]).
pub fn under_ray(shapes: &[Shape], origin: Vec3, direction: Vec3, near: Vec3) -> Vec3 {
    let on_ray = || {
        add(
            origin,
            scale(direction, dot(sub(near, origin), direction).max(0.0)),
        )
    };
    let met = shapes
        .last()
        .and_then(|shape| shape.along_line(origin, direction, near))
        .unwrap_or_else(on_ray);
    hold(shapes, met)
}

/// Whether points held on it can still spread out over it: copies are kept on surfaces and paths,
/// not on a point or a line (they'd all meet there).
impl Shape {
    pub fn is_surface(&self) -> bool {
        !matches!(self, Shape::Point(_) | Shape::Line { .. })
    }
}

/// A unit direction across the unit `axis`.
fn any_across(axis: Vec3) -> Vec3 {
    let other = if axis[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    normalized(cross(axis, other)).unwrap_or([0.0, 0.0, 1.0])
}

/// How far along the line (from `origin`, along the unit `direction`) it meets the sphere.
fn sphere_hits(origin: Vec3, direction: Vec3, center: Vec3, radius: f64) -> Vec<f64> {
    let from = sub(origin, center);
    let b = dot(from, direction);
    let c = dot(from, from) - radius * radius;
    let discriminant = b * b - c;
    if discriminant < 0.0 {
        return Vec::new();
    }
    let root = discriminant.sqrt();
    vec![-b - root, -b + root]
}

/// The point of the box's surface nearest `point`.
fn box_nearest(center: Vec3, axes: [Vec3; 3], half: Vec3, point: Vec3) -> Vec3 {
    let local = axes.map(|axis| dot(sub(point, center), axis));
    let clamped: Vec3 = core::array::from_fn(|axis| local[axis].clamp(-half[axis], half[axis]));
    let inside = (0..3).all(|axis| local[axis].abs() <= half[axis]);
    let surface = if inside {
        // Out through the nearest face.
        let face = (0..3)
            .min_by(|&a, &b| (half[a] - local[a].abs()).total_cmp(&(half[b] - local[b].abs())))
            .unwrap_or(0);
        let mut on = local;
        on[face] = half[face] * if local[face] < 0.0 { -1.0 } else { 1.0 };
        on
    } else {
        clamped
    };
    (0..3).fold(center, |sum, axis| {
        add(sum, scale(axes[axis], surface[axis]))
    })
}

/// The point of the polyline nearest `point`, and the stretch it's on.
fn path_nearest(points: &[Vec3], point: Vec3) -> (Vec3, usize) {
    let mut best = (points.first().copied().unwrap_or(point), 0, f64::MAX);
    for (index, pair) in points.windows(2).enumerate() {
        let along = sub(pair[1], pair[0]);
        let squared = dot(along, along);
        let share = if squared > NOTHING {
            (dot(sub(point, pair[0]), along) / squared).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let on = add(pair[0], scale(along, share));
        let distance = length(sub(point, on));
        if distance < best.2 {
            best = (on, index, distance);
        }
    }
    (best.0, best.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        length(sub(a, b)) < 1e-6
    }

    const X: Vec3 = [1.0, 0.0, 0.0];
    const Y: Vec3 = [0.0, 1.0, 0.0];
    const Z: Vec3 = [0.0, 0.0, 1.0];

    fn unit_box() -> Shape {
        Shape::Box {
            center: [0.0; 3],
            axes: [X, Y, Z],
            half: [10.0, 20.0, 30.0],
        }
    }

    #[test]
    fn nearest_points_lie_on_each_shape() {
        let point = [3.0, 4.0, 12.0];
        assert!(close(Shape::Point(X).nearest(point), X));
        let line = Shape::Line {
            point: [0.0; 3],
            direction: Z,
        };
        assert!(close(line.nearest(point), [0.0, 0.0, 12.0]));
        let plane = Shape::Plane {
            point: [0.0, 0.0, 5.0],
            normal: Z,
        };
        assert!(close(plane.nearest(point), [3.0, 4.0, 5.0]));
        let sphere = Shape::Sphere {
            center: [0.0; 3],
            radius: 26.0,
        };
        // |(3, 4, 12)| = 13.
        assert!(close(sphere.nearest(point), [6.0, 8.0, 24.0]));
        let cylinder = Shape::Cylinder {
            point: [0.0; 3],
            axis: Z,
            radius: 10.0,
        };
        assert!(close(cylinder.nearest(point), [6.0, 8.0, 12.0]));
    }

    #[test]
    fn a_box_holds_points_on_its_surface_from_inside_and_out() {
        let shape = unit_box();
        // Inside, nearest the X face.
        assert!(close(shape.nearest([8.0, 0.0, 0.0]), [10.0, 0.0, 0.0]));
        // Outside, past a corner.
        assert!(close(shape.nearest([50.0, 50.0, 50.0]), [10.0, 20.0, 30.0]));
        assert!(close(shape.normal_at([10.0, 1.0, 1.0]).unwrap(), X));
        assert!(close(
            shape.normal_at([0.0, 0.0, -30.0]).unwrap(),
            [0.0, 0.0, -1.0]
        ));
    }

    #[test]
    fn lines_meet_shapes_where_they_cross_them_nearest_the_mouse() {
        let plane = Shape::Plane {
            point: [0.0, 0.0, 5.0],
            normal: Z,
        };
        assert!(close(
            plane.along_line([1.0, 1.0, 0.0], Z, [0.0; 3]).unwrap(),
            [1.0, 1.0, 5.0]
        ));
        assert!(plane.along_line([0.0; 3], X, [0.0; 3]).is_none());
        let sphere = Shape::Sphere {
            center: [0.0; 3],
            radius: 10.0,
        };
        // Through the middle along X: at -10 and 10; nearest the mouse at 8.
        assert!(close(
            sphere
                .along_line([-50.0, 0.0, 0.0], X, [8.0, 0.0, 0.0])
                .unwrap(),
            [10.0, 0.0, 0.0]
        ));
        assert!(sphere.along_line([0.0, 50.0, 0.0], X, [0.0; 3]).is_none());
        let cylinder = Shape::Cylinder {
            point: [0.0; 3],
            axis: Z,
            radius: 5.0,
        };
        assert!(close(
            cylinder
                .along_line([0.0, 0.0, 3.0], Y, [0.0, -9.0, 3.0])
                .unwrap(),
            [0.0, -5.0, 3.0]
        ));
        assert!(cylinder.along_line([0.0; 3], Z, [0.0; 3]).is_none());
        let shape = unit_box();
        assert!(close(
            shape
                .along_line([-100.0, 0.0, 0.0], X, [-20.0, 0.0, 0.0])
                .unwrap(),
            [-10.0, 0.0, 0.0]
        ));
    }

    #[test]
    fn a_line_meets_a_point_or_line_where_it_comes_nearest() {
        let point = Shape::Point([5.0, 3.0, 0.0]);
        assert!(close(
            point.along_line([0.0; 3], X, [0.0; 3]).unwrap(),
            [5.0, 0.0, 0.0]
        ));
        let line = Shape::Line {
            point: [0.0, 0.0, 7.0],
            direction: Y,
        };
        // Our line along X at z 0; theirs along Y at x 0, z 7: nearest at the origin.
        assert!(close(
            line.along_line([-4.0, 0.0, 0.0], X, [9.0; 3]).unwrap(),
            [0.0; 3]
        ));
    }

    #[test]
    fn two_planes_hold_a_point_on_their_line() {
        let shapes = [
            Shape::Plane {
                point: [0.0; 3],
                normal: Z,
            },
            Shape::Plane {
                point: [0.0, 5.0, 0.0],
                normal: normalized([0.0, 1.0, 1.0]).unwrap(),
            },
        ];
        let held = hold(&shapes, [3.0, 40.0, 20.0]);
        assert!(held[2].abs() < 1e-4, "{held:?}");
        assert!((held[1] - 5.0).abs() < 1e-4, "{held:?}");
        assert!((held[0] - 3.0).abs() < 1e-6);
        assert!(close(hold(&[], X), X));
    }

    #[test]
    fn a_path_holds_points_on_its_stretches() {
        let path = Shape::Path(vec![[0.0; 3], [10.0, 0.0, 0.0], [10.0, 10.0, 0.0]]);
        assert!(close(path.nearest([5.0, 3.0, 0.0]), [5.0, 0.0, 0.0]));
        assert!(close(path.nearest([12.0, 6.0, 0.0]), [10.0, 6.0, 0.0]));
        assert!(close(path.normal_at([10.0, 6.0, 0.0]).unwrap(), Y));
    }

    #[test]
    fn the_mouse_ray_puts_points_where_it_meets_the_shapes() {
        let plane = Shape::Plane {
            point: [0.0, 0.0, 10.0],
            normal: Z,
        };
        let down = [0.0, 0.0, -1.0];
        assert!(close(
            under_ray(&[plane], [3.0, 4.0, 100.0], down, [0.0; 3]),
            [3.0, 4.0, 10.0]
        ));
        // A line it doesn't cross: the nearest point on the line.
        let line = Shape::Line {
            point: [0.0, 0.0, 10.0],
            direction: X,
        };
        assert!(close(
            under_ray(&[line], [3.0, 4.0, 100.0], down, [0.0, 0.0, 10.0]),
            [3.0, 0.0, 10.0]
        ));
    }
}
