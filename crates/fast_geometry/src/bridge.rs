//! Bridges: a new box spanning two pieces of bricks (`docs/fast-edit-mode.md`, "Round 2: Bridge").
//!
//! A box's ends are always square to its length, so what a bridge can be depends on the pieces:
//!
//! | From, to | The box |
//! |---|---|
//! | corner, corner | a strut from one to the other, through the middles of its ends; how it's rolled about its length is free: one [`Span`] per way, from the hints given (the bricks' faces) |
//! | edge, parallel edge | a plank lying on both edges (they're in its bottom face, at its ends), on either side |
//! | edge, edge not parallel | a strut along the shortest segment between their lines: square to both, so each edge lies flat in one of its ends; rolled along either edge, or between |
//! | edge, corner | a plank hinged on the edge, reaching the corner with its far end, on either side |
//! | face, face facing it | a spacer filling the gap, as wide as they overlap |
//! | face, corner | a pillar standing on the face, its top's middle at the corner |
//! | face, edge flat to it | a wall standing on the face, the edge along its top: in the middle or along either side |
//!
//! Every [`Span`] says whether it's exact: whether it meets the pieces themselves rather than the
//! lines through them, or the faces' overlap rather than nothing. The caller shows the first and
//! lets the player cycle through the others.

use crate::vector::{self, Vec3, across, add, cross, dot, length, normalized, scale, sub};

/// Below this (cm), two points are the same.
const SAME: f64 = 1e-3;

/// Below this sine, two directions are parallel (about 0.5°).
const PARALLEL: f64 = 0.0087;

/// A piece of a brick a bridge starts or ends at.
#[derive(Clone, Copy, Debug)]
pub enum Piece {
    Corner(Vec3),
    Edge([Vec3; 2]),
    Face(Face),
}

/// A rectangular face.
#[derive(Clone, Copy, Debug)]
pub struct Face {
    pub center: Vec3,
    /// Outward, length 1.
    pub normal: Vec3,
    /// Along its sides, length 1, square to each other and to the normal.
    pub axes: [Vec3; 2],
    /// Half its size along each of `axes`.
    pub half: [f64; 2],
}

/// The cross-section a bridge gets where the pieces don't give it: its width and its thickness.
#[derive(Clone, Copy, Debug)]
pub struct Profile {
    pub width: f64,
    pub thickness: f64,
}

/// A box placed to bridge two pieces.
#[derive(Clone, Copy, Debug)]
pub struct Span {
    pub center: Vec3,
    /// Its length (from the first piece to the second), its width, its thickness: length 1, square
    /// to each other, the third the cross product of the first two.
    pub axes: [Vec3; 3],
    /// Its size along each of `axes`.
    pub extents: Vec3,
    /// Whether it meets the pieces themselves (see the module's doc).
    pub exact: bool,
}

/// Why two pieces have no bridge.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NoBridge {
    /// They touch or cross: nothing to span.
    Touching,
    /// Faces that don't face each other, or don't overlap.
    NotFacing,
    /// Faces pointing the same way (side by side, or one above the other).
    SameWay,
    /// At an angle a box can't fill flush (tilted faces, an edge not flat to a face): a wedge's.
    Tilted,
}

/// The bridges from `from` to `to`: the best first. `hints` are directions a strut's sides may
/// line up with, and planks prefer to lie on the side they point to (the bricks' faces' normals,
/// say); `profile` is the cross-section where the pieces don't give one.
pub fn bridges(
    from: &Piece,
    to: &Piece,
    profile: Profile,
    hints: &[Vec3],
) -> Result<Vec<Span>, NoBridge> {
    match (from, to) {
        (Piece::Corner(a), Piece::Corner(b)) => corner_corner(*a, *b, profile, hints),
        (Piece::Edge(a), Piece::Edge(b)) => edge_edge(*a, *b, profile, hints),
        (Piece::Edge(edge), Piece::Corner(point)) => edge_corner(*edge, *point, profile, hints),
        (Piece::Corner(point), Piece::Edge(edge)) => {
            reversed(edge_corner(*edge, *point, profile, hints))
        }
        (Piece::Face(a), Piece::Face(b)) => face_face(a, b),
        (Piece::Face(face), Piece::Corner(point)) => face_corner(face, *point, profile),
        (Piece::Corner(point), Piece::Face(face)) => reversed(face_corner(face, *point, profile)),
        (Piece::Face(face), Piece::Edge(edge)) => face_edge(face, *edge, profile),
        (Piece::Edge(edge), Piece::Face(face)) => reversed(face_edge(face, *edge, profile)),
    }
}

/// The same boxes, their length the other way (from the second piece to the first).
fn reversed(spans: Result<Vec<Span>, NoBridge>) -> Result<Vec<Span>, NoBridge> {
    spans.map(|spans| {
        spans
            .into_iter()
            .map(|span| {
                let [x, y, _] = span.axes;
                let (x, y) = (scale(x, -1.0), y);
                Span {
                    axes: [x, y, cross(x, y)],
                    ..span
                }
            })
            .collect()
    })
}

/// A box along `x` (length 1) with its width along `y` (square to it, length 1).
fn span(center: Vec3, x: Vec3, y: Vec3, extents: Vec3, exact: bool) -> Span {
    Span {
        center,
        axes: [x, y, cross(x, y)],
        extents,
        exact,
    }
}

/// Unit directions across `x` from `candidates`, without repeats (a direction and its opposite
/// give the same box), then the world's axes if none is left.
fn rolls(x: Vec3, candidates: &[Vec3]) -> Vec<Vec3> {
    let mut rolls: Vec<Vec3> = Vec::new();
    let world = [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]];
    for (index, &candidate) in candidates.iter().chain(&world).enumerate() {
        if index >= candidates.len() && !rolls.is_empty() {
            break;
        }
        let Some(roll) = normalized(across(candidate, x)) else {
            continue;
        };
        if length(across(candidate, x)) < 0.1 * length(candidate) {
            continue;
        }
        if rolls.iter().all(|known| dot(*known, roll).abs() < 0.999) {
            rolls.push(roll);
        }
    }
    rolls
}

fn corner_corner(
    a: Vec3,
    b: Vec3,
    profile: Profile,
    hints: &[Vec3],
) -> Result<Vec<Span>, NoBridge> {
    let along = sub(b, a);
    let length = vector::length(along);
    let x = normalized(along)
        .filter(|_| length > SAME)
        .ok_or(NoBridge::Touching)?;
    let center = scale(add(a, b), 0.5);
    let extents = [length, profile.width, profile.thickness];
    // The thickness along a hint: its width across it.
    Ok(rolls(x, hints)
        .into_iter()
        .map(|up| span(center, x, cross(up, x), extents, true))
        .collect())
}

fn edge_edge(
    a: [Vec3; 2],
    b: [Vec3; 2],
    profile: Profile,
    hints: &[Vec3],
) -> Result<Vec<Span>, NoBridge> {
    let (da, db) = (sub(a[1], a[0]), sub(b[1], b[0]));
    let length_a = length(da);
    let (Some(ua), Some(ub)) = (normalized(da), normalized(db)) else {
        return Err(NoBridge::Touching);
    };
    if length(cross(ua, ub)) < PARALLEL {
        return parallel_edges(a, ua, length_a, b, profile, hints);
    }
    // The closest points of the two lines.
    let w = sub(a[0], b[0]);
    let (p, q, r) = (dot(da, da), dot(da, db), dot(db, db));
    let (d, e) = (dot(da, w), dot(db, w));
    let denominator = p * r - q * q;
    let s = (q * e - r * d) / denominator;
    let t = (p * e - q * d) / denominator;
    let (on_a, on_b) = (add(a[0], scale(da, s)), add(b[0], scale(db, t)));
    let gap = sub(on_b, on_a);
    let length = vector::length(gap);
    let x = normalized(gap)
        .filter(|_| length > SAME)
        .ok_or(NoBridge::Touching)?;
    let exact = (0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&t);
    let center = scale(add(on_a, on_b), 0.5);
    let extents = [length, profile.width, profile.thickness];
    // Square to the gap already; between them, the bisector of the sharper angle.
    let towards = if dot(ua, ub) >= 0.0 {
        ub
    } else {
        scale(ub, -1.0)
    };
    let between = normalized(add(ua, towards)).unwrap_or(ua);
    Ok([ua, ub, between]
        .into_iter()
        .map(|roll| span(center, x, roll, extents, exact))
        .collect())
}

/// Two parallel edges: a plank lying on both, the edges in its bottom face at its ends, as wide as
/// they overlap (else as the shorter one, not exact).
fn parallel_edges(
    a: [Vec3; 2],
    along: Vec3,
    length_a: f64,
    b: [Vec3; 2],
    profile: Profile,
    hints: &[Vec3],
) -> Result<Vec<Span>, NoBridge> {
    let offset = across(sub(b[0], a[0]), along);
    let length = vector::length(offset);
    let x = normalized(offset)
        .filter(|_| length > SAME)
        .ok_or(NoBridge::Touching)?;
    let on_a = (0.0_f64, length_a);
    let (b0, b1) = (dot(sub(b[0], a[0]), along), dot(sub(b[1], a[0]), along));
    let on_b = (b0.min(b1), b0.max(b1));
    let overlap = (on_a.0.max(on_b.0), on_a.1.min(on_b.1));
    let (range, exact) = if overlap.1 - overlap.0 > SAME {
        (overlap, true)
    } else if on_a.1 - on_a.0 <= on_b.1 - on_b.0 {
        (on_a, false)
    } else {
        (on_b, false)
    };
    let middle = add(
        add(a[0], scale(along, (range.0 + range.1) / 2.0)),
        scale(offset, 0.5),
    );
    let extents = [length, range.1 - range.0, profile.thickness];
    Ok(sides(
        x,
        along,
        middle,
        extents,
        profile.thickness,
        exact,
        hints,
    ))
}

/// A plank along `x`, its width along `y`, its bottom face's middle at `middle`: on either side of
/// that face, the side the first hint points to first.
fn sides(
    x: Vec3,
    y: Vec3,
    middle: Vec3,
    extents: Vec3,
    thickness: f64,
    exact: bool,
    hints: &[Vec3],
) -> Vec<Span> {
    let up = cross(x, y);
    let first = match hints.first() {
        Some(&hint) if dot(hint, up) < 0.0 => -1.0,
        _ => 1.0,
    };
    [first, -first]
        .into_iter()
        .map(|side| {
            let center = add(middle, scale(up, side * thickness / 2.0));
            // Its own thickness axis points away from the edges.
            let y = scale(y, side);
            span(center, x, y, extents, exact)
        })
        .collect()
}

fn edge_corner(
    edge: [Vec3; 2],
    point: Vec3,
    profile: Profile,
    hints: &[Vec3],
) -> Result<Vec<Span>, NoBridge> {
    let direction = sub(edge[1], edge[0]);
    let along = normalized(direction).ok_or(NoBridge::Touching)?;
    let offset = across(sub(point, edge[0]), along);
    let length = vector::length(offset);
    let x = normalized(offset)
        .filter(|_| length > SAME)
        .ok_or(NoBridge::Touching)?;
    // As wide as the edge, or more to take the corner in.
    let at = dot(sub(point, edge[0]), along);
    let range = (at.min(0.0), at.max(vector::length(direction)));
    let middle = add(
        add(edge[0], scale(along, (range.0 + range.1) / 2.0)),
        scale(offset, 0.5),
    );
    let extents = [length, range.1 - range.0, profile.thickness];
    Ok(sides(
        x,
        along,
        middle,
        extents,
        profile.thickness,
        true,
        hints,
    ))
}

fn face_face(a: &Face, b: &Face) -> Result<Vec<Span>, NoBridge> {
    let cosine = dot(a.normal, b.normal);
    if cosine > 1.0 - PARALLEL * PARALLEL / 2.0 {
        return Err(NoBridge::SameWay);
    }
    if cosine > -(1.0 - PARALLEL * PARALLEL / 2.0) {
        return Err(NoBridge::Tilted);
    }
    let gap = dot(sub(b.center, a.center), a.normal);
    if gap <= SAME {
        return Err(if gap > -SAME {
            NoBridge::Touching
        } else {
            NoBridge::NotFacing
        });
    }
    let x = a.normal;
    let y = a.axes[0];
    let z = cross(x, y);
    // Each face's extent along `y` and `z` from `a`'s middle; the box takes their overlap.
    let extent = |face: &Face, axis: Vec3| {
        let middle = dot(sub(face.center, a.center), axis);
        let reach = face.half[0] * dot(face.axes[0], axis).abs()
            + face.half[1] * dot(face.axes[1], axis).abs();
        (middle - reach, middle + reach)
    };
    let overlap = |axis: Vec3| {
        let (first, second) = (extent(a, axis), extent(b, axis));
        (first.0.max(second.0), first.1.min(second.1))
    };
    let (along_y, along_z) = (overlap(y), overlap(z));
    if along_y.1 - along_y.0 <= SAME || along_z.1 - along_z.0 <= SAME {
        return Err(NoBridge::NotFacing);
    }
    let aligned = |axis: Vec3| dot(axis, y).abs() > 0.9999 || dot(axis, z).abs() > 0.9999;
    let exact = aligned(b.axes[0]) && aligned(b.axes[1]);
    let center = add(
        add(a.center, scale(x, gap / 2.0)),
        add(
            scale(y, (along_y.0 + along_y.1) / 2.0),
            scale(z, (along_z.0 + along_z.1) / 2.0),
        ),
    );
    let extents = [gap, along_y.1 - along_y.0, along_z.1 - along_z.0];
    Ok(vec![span(center, x, y, extents, exact)])
}

/// A wall standing on the face, its top reaching the edge (which must lie flat to the face): the
/// edge along the middle of its top, or along either of its top's edges.
fn face_edge(face: &Face, edge: [Vec3; 2], profile: Profile) -> Result<Vec<Span>, NoBridge> {
    let along = sub(edge[1], edge[0]);
    let length = vector::length(along);
    let y = normalized(along).ok_or(NoBridge::Touching)?;
    if dot(y, face.normal).abs() > PARALLEL {
        return Err(NoBridge::Tilted);
    }
    let middle = scale(add(edge[0], edge[1]), 0.5);
    let height = dot(sub(middle, face.center), face.normal);
    if height <= SAME {
        return Err(NoBridge::Touching);
    }
    let x = face.normal;
    // Square to the normal exactly (the edge may be off flat by the tolerance).
    let y = normalized(across(y, x)).ok_or(NoBridge::Tilted)?;
    let z = cross(x, y);
    let foot = sub(middle, scale(x, height));
    let on_face = |point: Vec3| {
        (0..2).all(|axis| {
            dot(sub(point, face.center), face.axes[axis]).abs() <= face.half[axis] + SAME
        })
    };
    let extents = [height, length, profile.thickness];
    Ok([0.0, 1.0, -1.0]
        .into_iter()
        .map(|side| {
            let shift = scale(z, side * profile.thickness / 2.0);
            let center = add(sub(middle, scale(x, height / 2.0)), shift);
            span(center, x, y, extents, on_face(add(foot, shift)))
        })
        .collect())
}

fn face_corner(face: &Face, point: Vec3, profile: Profile) -> Result<Vec<Span>, NoBridge> {
    let height = dot(sub(point, face.center), face.normal);
    if height <= SAME {
        return Err(NoBridge::Touching);
    }
    let x = face.normal;
    let center = sub(point, scale(x, height / 2.0));
    let extents = [height, profile.width, profile.thickness];
    Ok(vec![
        span(center, x, face.axes[0], extents, true),
        span(center, x, face.axes[1], extents, true),
    ])
}

/// The cross-section of a brick with box `extents` (any order): its middle extent wide, its
/// smallest thick.
pub fn profile_of(extents: Vec3) -> Profile {
    let mut sorted = extents.map(f64::abs);
    sorted.sort_by(f64::total_cmp);
    Profile {
        width: sorted[1],
        thickness: sorted[0],
    }
}

/// A [`Span`] as a brick with box `extents` (along its own X, Y, Z) is placed to fill it: its
/// longest axis along the span's length, its middle one across, its smallest through the
/// thickness, so that a brick keeping one of its sizes (a plate's thickness, say) keeps it.
#[derive(Clone, Copy, Debug)]
pub struct Fit {
    /// Where the brick's own X, Y and Z go: length 1, square to each other, Z = X × Y.
    pub axes: [Vec3; 3],
    /// Its extents along its own X, Y and Z (positive).
    pub extents: Vec3,
    /// The rotation turning the unit axes into `axes` (`[x, y, z, w]`).
    pub rotation: [f64; 4],
}

pub fn fit(span: &Span, extents: Vec3) -> Fit {
    // The brick's axes, longest first (the first of equal ones first).
    let mut order = [0, 1, 2];
    order.sort_by(|&a, &b| extents[b].abs().total_cmp(&extents[a].abs()));
    let mut axes = [[0.0; 3]; 3];
    let mut sized = [0.0; 3];
    for (rank, &axis) in order.iter().enumerate() {
        axes[axis] = span.axes[rank];
        sized[axis] = span.extents[rank];
    }
    // A box is the same turned over: flip the width to keep the axes right-handed.
    if dot(cross(axes[0], axes[1]), axes[2]) < 0.0 {
        axes[order[1]] = scale(axes[order[1]], -1.0);
    }
    Fit {
        axes,
        extents: sized,
        rotation: crate::rotation::from_axes(axes[0], axes[1], axes[2]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rotation::is_basis;

    const PROFILE: Profile = Profile {
        width: 10.0,
        thickness: 4.0,
    };

    fn close(a: Vec3, b: Vec3) -> bool {
        length(sub(a, b)) < 1e-6
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    /// The point of `span` at `local` (in its axes, from its center).
    fn point(span: &Span, local: Vec3) -> Vec3 {
        let [x, y, z] = span.axes;
        add(
            span.center,
            add(
                add(scale(x, local[0]), scale(y, local[1])),
                scale(z, local[2]),
            ),
        )
    }

    /// `world` in `span`'s axes, from its center.
    fn local(span: &Span, world: Vec3) -> Vec3 {
        let offset = sub(world, span.center);
        span.axes.map(|axis| dot(offset, axis))
    }

    /// Whether `world` is in `span`'s box (or on it).
    fn inside(span: &Span, world: Vec3) -> bool {
        let local = local(span, world);
        (0..3).all(|axis| local[axis].abs() <= span.extents[axis] / 2.0 + 1e-6)
    }

    fn check_axes(spans: &[Span]) {
        for span in spans {
            let [x, y, z] = span.axes;
            assert!(is_basis(x, y, z, 1e-9), "{span:?}");
            assert!(span.extents.iter().all(|&extent| extent > 0.0), "{span:?}");
        }
    }

    #[test]
    fn a_strut_between_two_corners() {
        let (a, b) = ([0.0, 0.0, 0.0], [30.0, 40.0, 0.0]);
        let hints = [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0]];
        let spans = bridges(&Piece::Corner(a), &Piece::Corner(b), PROFILE, &hints).unwrap();
        check_axes(&spans);
        assert_eq!(spans.len(), 2);
        let first = &spans[0];
        assert!(near(first.extents[0], 50.0));
        assert!(close(point(first, [-25.0, 0.0, 0.0]), a));
        assert!(close(point(first, [25.0, 0.0, 0.0]), b));
        // Its thickness along the first hint.
        assert!(close(first.axes[2], [0.0, 0.0, 1.0]));
        assert!(spans.iter().all(|span| span.exact));
    }

    #[test]
    fn corners_at_the_same_place_touch() {
        let a = [1.0, 2.0, 3.0];
        let result = bridges(&Piece::Corner(a), &Piece::Corner(a), PROFILE, &[]);
        assert_eq!(result.unwrap_err(), NoBridge::Touching);
    }

    #[test]
    fn a_strut_along_a_hint_still_rolls_somehow() {
        // The only hint is along the strut: the world's axes take over.
        let spans = bridges(
            &Piece::Corner([0.0; 3]),
            &Piece::Corner([0.0, 0.0, 10.0]),
            PROFILE,
            &[[0.0, 0.0, 1.0]],
        )
        .unwrap();
        check_axes(&spans);
        assert!(!spans.is_empty());
    }

    #[test]
    fn a_plank_on_two_parallel_edges() {
        // Two blocks' top edges facing each other across a 50 cm gap, along Y.
        let a = [[0.0, 0.0, 10.0], [0.0, 30.0, 10.0]];
        let b = [[50.0, 10.0, 10.0], [50.0, 60.0, 10.0]];
        let up = [0.0, 0.0, 1.0];
        let spans = bridges(&Piece::Edge(a), &Piece::Edge(b), PROFILE, &[up]).unwrap();
        check_axes(&spans);
        assert_eq!(spans.len(), 2);
        let plank = &spans[0];
        assert!(plank.exact);
        // From one to the other, as wide as they overlap (10 to 30), lying on top.
        assert!(near(plank.extents[0], 50.0));
        assert!(near(plank.extents[1], 20.0));
        assert!(near(plank.extents[2], PROFILE.thickness));
        assert!(close(plank.center, [25.0, 20.0, 12.0]));
        for corner in [
            [0.0, 10.0, 10.0],
            [0.0, 30.0, 10.0],
            [50.0, 10.0, 10.0],
            [50.0, 30.0, 10.0],
        ] {
            assert!(inside(plank, corner), "{corner:?}");
        }
        // The other one hangs below.
        assert!(close(spans[1].center, [25.0, 20.0, 8.0]));
    }

    #[test]
    fn parallel_edges_not_overlapping_are_not_exact() {
        let a = [[0.0, 0.0, 0.0], [0.0, 10.0, 0.0]];
        let b = [[20.0, 30.0, 0.0], [20.0, 50.0, 0.0]];
        let spans = bridges(&Piece::Edge(a), &Piece::Edge(b), PROFILE, &[]).unwrap();
        assert!(!spans[0].exact);
        assert!(near(spans[0].extents[1], 10.0));
    }

    #[test]
    fn edges_on_one_line_touch() {
        let a = [[0.0, 0.0, 0.0], [0.0, 10.0, 0.0]];
        let b = [[0.0, 20.0, 0.0], [0.0, 30.0, 0.0]];
        let result = bridges(&Piece::Edge(a), &Piece::Edge(b), PROFILE, &[]);
        assert_eq!(result.unwrap_err(), NoBridge::Touching);
    }

    #[test]
    fn a_strut_between_skew_edges_is_square_to_both() {
        // An edge along X at height 0, another along Y at height 40: they cross 40 cm apart.
        let a = [[-20.0, 5.0, 0.0], [20.0, 5.0, 0.0]];
        let b = [[3.0, -20.0, 40.0], [3.0, 20.0, 40.0]];
        let spans = bridges(&Piece::Edge(a), &Piece::Edge(b), PROFILE, &[]).unwrap();
        check_axes(&spans);
        assert!(spans.len() >= 2);
        for span in &spans {
            assert!(span.exact);
            assert!(near(span.extents[0], 40.0));
            assert!(close(span.axes[0], [0.0, 0.0, 1.0]));
            // Each edge lies in one of its ends' planes.
            for end in a {
                assert!(near(local(span, end)[0], -20.0), "{span:?}");
            }
            for end in b {
                assert!(near(local(span, end)[0], 20.0), "{span:?}");
            }
            assert!(close(span.center, [3.0, 5.0, 20.0]));
        }
        // Rolled along the first edge, then the second.
        assert!(close(spans[0].axes[1], [1.0, 0.0, 0.0]));
        assert!(close(spans[1].axes[1], [0.0, 1.0, 0.0]));
    }

    #[test]
    fn skew_edges_meeting_beyond_their_ends_are_not_exact() {
        let a = [[10.0, 0.0, 0.0], [20.0, 0.0, 0.0]];
        let b = [[0.0, -5.0, 30.0], [0.0, 5.0, 30.0]];
        let spans = bridges(&Piece::Edge(a), &Piece::Edge(b), PROFILE, &[]).unwrap();
        assert!(spans.iter().all(|span| !span.exact));
    }

    #[test]
    fn crossing_edges_touch() {
        let a = [[-10.0, 0.0, 0.0], [10.0, 0.0, 0.0]];
        let b = [[0.0, -10.0, 0.0], [0.0, 10.0, 0.0]];
        let result = bridges(&Piece::Edge(a), &Piece::Edge(b), PROFILE, &[]);
        assert_eq!(result.unwrap_err(), NoBridge::Touching);
    }

    #[test]
    fn a_plank_hinged_on_an_edge_reaches_a_corner() {
        // A ramp: the edge on the floor along Y, the corner 30 up and 40 out.
        let edge = [[0.0, 0.0, 0.0], [0.0, 20.0, 0.0]];
        let corner = [40.0, 10.0, 30.0];
        let spans = bridges(
            &Piece::Edge(edge),
            &Piece::Corner(corner),
            PROFILE,
            &[[0.0, 0.0, 1.0]],
        )
        .unwrap();
        check_axes(&spans);
        let plank = &spans[0];
        assert!(near(plank.extents[0], 50.0));
        assert!(near(plank.extents[1], 20.0));
        assert!(inside(plank, corner));
        assert!(inside(plank, edge[0]) && inside(plank, edge[1]));
        // The edge and the corner are on its bottom face.
        assert!(near(local(plank, corner)[2], -PROFILE.thickness / 2.0));
        assert!(near(local(plank, edge[0])[2], -PROFILE.thickness / 2.0));
        // Reversed, it's the same box, its length the other way.
        let back = bridges(
            &Piece::Corner(corner),
            &Piece::Edge(edge),
            PROFILE,
            &[[0.0, 0.0, 1.0]],
        )
        .unwrap();
        check_axes(&back);
        assert!(close(back[0].center, plank.center));
        assert!(close(back[0].axes[0], scale(plank.axes[0], -1.0)));
    }

    #[test]
    fn a_plank_widens_to_take_a_corner_past_the_edge() {
        let edge = [[0.0, 0.0, 0.0], [0.0, 20.0, 0.0]];
        let corner = [10.0, 30.0, 0.0];
        let spans = bridges(&Piece::Edge(edge), &Piece::Corner(corner), PROFILE, &[]).unwrap();
        assert!(near(spans[0].extents[1], 30.0));
        assert!(inside(&spans[0], corner));
    }

    fn face(center: Vec3, normal: Vec3, axes: [Vec3; 2], half: [f64; 2]) -> Face {
        Face {
            center,
            normal,
            axes,
            half,
        }
    }

    #[test]
    fn a_spacer_between_facing_faces() {
        let a = face(
            [0.0; 3],
            [1.0, 0.0, 0.0],
            [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [15.0, 15.0],
        );
        let b = face(
            [25.0, 10.0, 0.0],
            [-1.0, 0.0, 0.0],
            [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0]],
            [5.0, 15.0],
        );
        let spans = bridges(&Piece::Face(a), &Piece::Face(b), PROFILE, &[]).unwrap();
        check_axes(&spans);
        let spacer = &spans[0];
        assert!(spacer.exact);
        // From x 0 to 25, y overlap -5..15, z overlap -5..5.
        assert!(near(spacer.extents[0], 25.0));
        assert!(near(spacer.extents[1], 20.0));
        assert!(near(spacer.extents[2], 10.0));
        assert!(close(spacer.center, [12.5, 5.0, 0.0]));
    }

    #[test]
    fn faces_must_face_each_other() {
        let a = face(
            [0.0; 3],
            [1.0, 0.0, 0.0],
            [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [5.0, 5.0],
        );
        let tilted = face(
            [20.0, 0.0, 0.0],
            [-0.8, 0.6, 0.0],
            [[0.6, 0.8, 0.0], [0.0, 0.0, 1.0]],
            [5.0, 5.0],
        );
        let behind = face(
            [-20.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0],
            [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [5.0, 5.0],
        );
        let apart = face(
            [20.0, 50.0, 0.0],
            [-1.0, 0.0, 0.0],
            [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [5.0, 5.0],
        );
        let bridge = |b: Face| bridges(&Piece::Face(a), &Piece::Face(b), PROFILE, &[]);
        assert_eq!(bridge(tilted).unwrap_err(), NoBridge::Tilted);
        let same = face(
            [20.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [5.0, 5.0],
        );
        assert_eq!(bridge(same).unwrap_err(), NoBridge::SameWay);
        assert_eq!(bridge(behind).unwrap_err(), NoBridge::NotFacing);
        assert_eq!(bridge(apart).unwrap_err(), NoBridge::NotFacing);
    }

    #[test]
    fn a_pillar_from_a_face_to_a_corner() {
        let floor = face(
            [0.0; 3],
            [0.0, 0.0, 1.0],
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            [50.0, 50.0],
        );
        let corner = [10.0, 20.0, 60.0];
        let spans = bridges(&Piece::Face(floor), &Piece::Corner(corner), PROFILE, &[]).unwrap();
        check_axes(&spans);
        assert_eq!(spans.len(), 2);
        assert!(near(spans[0].extents[0], 60.0));
        assert!(close(point(&spans[0], [30.0, 0.0, 0.0]), corner));
        assert!(close(
            point(&spans[0], [-30.0, 0.0, 0.0]),
            [10.0, 20.0, 0.0]
        ));
        // Under the face: nothing.
        let below = bridges(
            &Piece::Face(floor),
            &Piece::Corner([0.0, 0.0, -5.0]),
            PROFILE,
            &[],
        );
        assert_eq!(below.unwrap_err(), NoBridge::Touching);
    }

    #[test]
    fn a_wall_from_a_face_to_an_edge() {
        let floor = face(
            [0.0; 3],
            [0.0, 0.0, 1.0],
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            [50.0, 50.0],
        );
        let edge = [[0.0, -10.0, 30.0], [0.0, 10.0, 30.0]];
        let spans = bridges(&Piece::Face(floor), &Piece::Edge(edge), PROFILE, &[]).unwrap();
        check_axes(&spans);
        assert_eq!(spans.len(), 3);
        // The edge along the middle of the top, then along either side of it.
        for (span, off) in spans.iter().zip([0.0, 2.0, 2.0]) {
            assert!(span.exact);
            assert_eq!(span.extents, [30.0, 20.0, PROFILE.thickness]);
            for end in edge {
                let local = local(span, end);
                assert!(near(local[0], 15.0), "{local:?}");
                assert!(near(local[1].abs(), 10.0), "{local:?}");
                assert!(near(local[2].abs(), off), "{local:?}");
            }
        }
        assert!(close(spans[0].center, [0.0, 0.0, 15.0]));
        // Reversed: the same boxes.
        let back = bridges(&Piece::Edge(edge), &Piece::Face(floor), PROFILE, &[]).unwrap();
        check_axes(&back);
        assert!(close(back[0].center, spans[0].center));
    }

    #[test]
    fn an_edge_must_lie_flat_above_the_face() {
        let floor = face(
            [0.0; 3],
            [0.0, 0.0, 1.0],
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            [5.0, 5.0],
        );
        let sloped = [[0.0, 0.0, 10.0], [10.0, 0.0, 20.0]];
        let result = bridges(&Piece::Face(floor), &Piece::Edge(sloped), PROFILE, &[]);
        assert_eq!(result.unwrap_err(), NoBridge::Tilted);
        let below = [[0.0, 0.0, -10.0], [10.0, 0.0, -10.0]];
        let result = bridges(&Piece::Face(floor), &Piece::Edge(below), PROFILE, &[]);
        assert_eq!(result.unwrap_err(), NoBridge::Touching);
    }

    #[test]
    fn a_wall_beside_the_face_is_not_exact() {
        let floor = face(
            [0.0; 3],
            [0.0, 0.0, 1.0],
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            [5.0, 5.0],
        );
        let edge = [[40.0, 0.0, 10.0], [40.0, 10.0, 10.0]];
        let spans = bridges(&Piece::Face(floor), &Piece::Edge(edge), PROFILE, &[]).unwrap();
        assert!(spans.iter().all(|span| !span.exact));
    }

    #[test]
    fn the_profile_is_the_two_smaller_extents() {
        let profile = profile_of([4.0, -30.0, 10.0]);
        assert!(near(profile.width, 10.0) && near(profile.thickness, 4.0));
    }

    #[test]
    fn a_fit_keeps_a_plate_flat() {
        // A plate 30 x 10 x 1.2 (thin along Z) fills a plank 50 long, 20 wide, 4 thick.
        let span = span(
            [0.0; 3],
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
            [50.0, 20.0, 4.0],
            true,
        );
        let fit = fit(&span, [30.0, 10.0, 1.2]);
        assert!(is_basis(fit.axes[0], fit.axes[1], fit.axes[2], 1e-9));
        assert_eq!(fit.extents, [50.0, 20.0, 4.0]);
        assert!(close(fit.axes[0], [0.0, 1.0, 0.0]));
        assert!(close(fit.axes[2], span.axes[2]));
        let rotation = fit.rotation;
        for axis in 0..3 {
            let mut unit = [0.0; 3];
            unit[axis] = 1.0;
            assert!(close(
                crate::rotation::rotate(rotation, unit),
                fit.axes[axis]
            ));
        }
    }

    #[test]
    fn a_fit_of_a_brick_long_along_z_stays_right_handed() {
        // Longest along Z, then X, then Y: an odd order of axes.
        let span = span(
            [0.0; 3],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [40.0, 12.0, 6.0],
            true,
        );
        let fit = fit(&span, [10.0, 5.0, 30.0]);
        assert!(is_basis(fit.axes[0], fit.axes[1], fit.axes[2], 1e-9));
        assert_eq!(fit.extents, [12.0, 6.0, 40.0]);
        assert!(close(fit.axes[2], [1.0, 0.0, 0.0]));
        // The width (its X) may be flipped; it still lies across.
        assert!(near(fit.axes[0][1].abs(), 1.0));
    }
}
