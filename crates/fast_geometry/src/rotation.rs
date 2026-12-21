//! Rotations as quaternions `[x, y, z, w]`, as Unreal's `FQuat` holds them: the rotation that turns
//! the unit axes into given ones.

use crate::vector::{Vec3, add, cross, dot, scale};

/// The rotation turning the unit X, Y and Z axes into `x`, `y` and `z`: length 1, square to each
/// other, and `z` = `x` × `y` (as the unit axes are).
pub fn from_axes(x: Vec3, y: Vec3, z: Vec3) -> [f64; 4] {
    // The matrix with the axes as columns: m[row][column].
    let m = [[x[0], y[0], z[0]], [x[1], y[1], z[1]], [x[2], y[2], z[2]]];
    let trace = m[0][0] + m[1][1] + m[2][2];
    let [qx, qy, qz, qw] = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [
            (m[2][1] - m[1][2]) / s,
            (m[0][2] - m[2][0]) / s,
            (m[1][0] - m[0][1]) / s,
            s / 4.0,
        ]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt() * 2.0;
        [
            s / 4.0,
            (m[0][1] + m[1][0]) / s,
            (m[0][2] + m[2][0]) / s,
            (m[2][1] - m[1][2]) / s,
        ]
    } else if m[1][1] > m[2][2] {
        let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt() * 2.0;
        [
            (m[0][1] + m[1][0]) / s,
            s / 4.0,
            (m[1][2] + m[2][1]) / s,
            (m[0][2] - m[2][0]) / s,
        ]
    } else {
        let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt() * 2.0;
        [
            (m[0][2] + m[2][0]) / s,
            (m[1][2] + m[2][1]) / s,
            s / 4.0,
            (m[1][0] - m[0][1]) / s,
        ]
    };
    let norm = (qx * qx + qy * qy + qz * qz + qw * qw).sqrt();
    [qx / norm, qy / norm, qz / norm, qw / norm]
}

/// `vector` turned by the rotation `q` (length 1).
pub fn rotate(q: [f64; 4], vector: Vec3) -> Vec3 {
    let axis = [q[0], q[1], q[2]];
    let twice = scale(cross(axis, vector), 2.0);
    add(add(vector, scale(twice, q[3])), cross(axis, twice))
}

/// Whether `x`, `y`, `z` are unit axes square to each other with `z` = `x` × `y`, within
/// `tolerance`.
pub fn is_basis(x: Vec3, y: Vec3, z: Vec3, tolerance: f64) -> bool {
    let unit = |a: Vec3| (dot(a, a) - 1.0).abs() < tolerance;
    let square = |a: Vec3, b: Vec3| dot(a, b).abs() < tolerance;
    let handed = dot(cross(x, y), z) > 1.0 - tolerance;
    unit(x) && unit(y) && unit(z) && square(x, y) && square(y, z) && square(x, z) && handed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::{length, normalized, sub};

    fn close(a: Vec3, b: Vec3) -> bool {
        length(sub(a, b)) < 1e-9
    }

    fn check(x: Vec3, y: Vec3) {
        let x = normalized(x).unwrap();
        let y = normalized(sub(y, scale(x, dot(x, y)))).unwrap();
        let z = cross(x, y);
        assert!(is_basis(x, y, z, 1e-9));
        let q = from_axes(x, y, z);
        assert!(close(rotate(q, [1.0, 0.0, 0.0]), x), "{q:?}");
        assert!(close(rotate(q, [0.0, 1.0, 0.0]), y), "{q:?}");
        assert!(close(rotate(q, [0.0, 0.0, 1.0]), z), "{q:?}");
    }

    #[test]
    fn the_identity() {
        assert_eq!(
            from_axes([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
            [0.0, 0.0, 0.0, 1.0]
        );
    }

    #[test]
    fn every_branch_turns_the_axes_right() {
        // Small turns (trace > 0), half turns about each axis (the other branches), and odd ones.
        check([1.0, 0.1, 0.0], [0.0, 1.0, 0.2]);
        check([1.0, 0.0, 0.0], [0.0, -1.0, 0.0]);
        check([-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        check([-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]);
        check([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        check([0.3, -0.7, 0.2], [0.9, 0.1, -0.4]);
        check([-0.2, -0.3, -0.9], [0.5, -0.8, 0.1]);
        check([0.0, -1.0, 0.0], [0.0, 0.0, -1.0]);
    }
}
