//! Which stretches of Fast Edit's lines bricks hide, for the lines drawn over the view
//! ([`super::screen_lines`]), which the engine doesn't test against the bricks' depth: each line
//! is tried at points along it (rays from the camera through the bricks' boxes, or their models
//! where they have them), the changes between seen and hidden found more closely, and cut there.
//! What's hidden then goes, or shows faint and thin ([`Behind`]).
//!
//! A line lying on a brick (its edges) isn't hidden by that brick: a brick hides a point only
//! if the ray meets it a few pixels before the point. The camera inside a brick's box sees through
//! it (as the mouse points through it, see `Scene::pick`). In the orthographic view (no camera
//! point), nothing is hidden.
//!
//! The points tried are evenly spaced on the screen: evenly along the line, one passing the camera
//! had a few steps for all that shows of it, and whole stretches came and went.

use std::cell::Cell;

use fast_geometry::screen::Lens;

use super::draw::{self, Behind, PixelSize, ScreenStroke, Stroke};
use super::geometry::{self, Frame, Ray, Vec3};
use super::scene::Scene;
use crate::math;

/// How close to the camera a line may come (cm): nearer, it's cut off (it would show from behind).
const NEAREST: f64 = 1.0;
/// How far a brick must be in front of a point to hide it: pixels at the point, and a share of
/// its distance.
const AHEAD_PIXELS: f64 = 3.0;
const AHEAD_SHARE: f64 = 0.002;
/// How many pixels apart the points tried along a line are, and the most tried on one line.
const STEP_PIXELS: f64 = 8.0;
const MOST_STEPS: usize = 96;
/// How many halvings find where a line goes behind a brick.
const HALVINGS: u32 = 6;
/// A faint stretch's width (the canvas's units, at most) and how much of its color shows.
const FAINT_UNITS: f32 = 2.5;
const FAINT_OPACITY: f32 = 0.5;
/// The most triangles of bricks' models tried in a frame: past that, bricks hide by their boxes.
const MOST_TRIANGLES: usize = 200_000;

/// A brick that may hide lines: its box, its model if it shows by it, and a ball round it.
struct Occluder<'a> {
    frame: &'a Frame,
    bounds: &'a geometry::Bounds,
    model: Option<&'a super::model::BrickModel>,
    center: Vec3,
    radius: f64,
}

/// `strokes` (in the vehicle) as they show over the view: hidden stretches cut off or faint, in
/// the world (the vehicle at `vehicle`), the faint ones first (under the others).
pub fn resolve(
    strokes: &[Stroke],
    scene: &Scene,
    pixels: &PixelSize,
    vehicle: &Frame,
) -> Vec<ScreenStroke> {
    // In the orthographic view, rays are parallel: no camera to test from.
    let perspective = pixels.per_distance > 1e-9;
    let tested = perspective && strokes.iter().any(|stroke| stroke.behind != Behind::Shows);
    let occluders: Vec<Occluder> = if tested {
        scene
            .bricks()
            .iter()
            .map(|placed| {
                let center = placed.frame.point(placed.bounds.point([0; 3]));
                let radius =
                    geometry::length(geometry::sub(placed.bounds.max, placed.bounds.min)) / 2.0;
                Occluder {
                    frame: &placed.frame,
                    bounds: &placed.bounds,
                    // Its real shape, whatever the mouse points at: an empty corner of its
                    // box hides nothing.
                    model: placed.model.as_ref(),
                    center,
                    radius,
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    let world = |stroke: &Stroke, [start, end]: [Vec3; 2], faint: bool| {
        let ends = [start, end].map(|point| math::narrow(vehicle.point(point)));
        if faint {
            let mut color = stroke.color;
            color[3] *= FAINT_OPACITY;
            ScreenStroke {
                ends,
                color,
                units: stroke.units.min(FAINT_UNITS),
                rim: false,
                dash: Some(draw::dots(stroke.units.min(FAINT_UNITS))),
            }
        } else {
            ScreenStroke {
                ends,
                color: stroke.color,
                units: stroke.units,
                rim: stroke.rim,
                dash: stroke.dash,
            }
        }
    };
    let lens = perspective
        .then(|| Lens::new(pixels.camera, pixels.forward, pixels.right))
        .flatten();
    let triangles = Cell::new(0);
    let mut faint = Vec::new();
    let mut seen = Vec::new();
    for stroke in strokes {
        let ends = match &lens {
            Some(lens) => match lens.clip(stroke.ends, NEAREST) {
                Some(ends) => ends,
                None => continue,
            },
            None => stroke.ends,
        };
        let Some(lens) = lens.filter(|_| stroke.behind != Behind::Shows) else {
            seen.push(world(stroke, ends, false));
            continue;
        };
        let near: Vec<&Occluder> = occluders
            .iter()
            .filter(|occluder| may_hide(occluder, ends, pixels.camera))
            .collect();
        for (piece, hidden) in pieces(ends, &lens, pixels, |point| {
            is_hidden(point, &near, pixels, &triangles)
        }) {
            match (hidden, stroke.behind) {
                (false, _) => seen.push(world(stroke, piece, false)),
                (true, Behind::Fades) => faint.push(world(stroke, piece, true)),
                (true, _) => {}
            }
        }
    }
    faint.extend(seen);
    faint
}

/// The line between `ends` cut where `hidden` changes along it, each piece with whether it's
/// hidden.
fn pieces(
    ends: [Vec3; 2],
    lens: &Lens,
    pixels: &PixelSize,
    hidden: impl Fn(Vec3) -> bool,
) -> Vec<([Vec3; 2], bool)> {
    let shown_pixels = lens.shown_length(ends) / pixels.per_distance;
    let steps = ((shown_pixels / STEP_PIXELS).ceil() as usize).clamp(1, MOST_STEPS);
    let depths = ends.map(|end| lens.depth(end));
    let at = |share: f64| geometry::lerp(ends, Lens::share_along(depths, share));
    let mut cuts = vec![(0.0, hidden(ends[0]))];
    let mut before = cuts[0];
    for step in 1..=steps {
        let share = step as f64 / steps as f64;
        let now = hidden(at(share));
        if now != before.1 {
            // Where between the two it changes.
            let (mut low, mut high) = (before.0, share);
            for _ in 0..HALVINGS {
                let half = (low + high) / 2.0;
                if hidden(at(half)) == before.1 {
                    low = half;
                } else {
                    high = half;
                }
            }
            let cut = (low + high) / 2.0;
            cuts.push((cut, now));
        }
        before = (share, now);
    }
    cuts.push((1.0, before.1));
    cuts.windows(2)
        .filter(|pair| pair[1].0 > pair[0].0)
        .map(|pair| ([at(pair[0].0), at(pair[1].0)], pair[0].1))
        .collect()
}

/// Whether `occluder` may be in front of some point of the line between `ends`, seen from
/// `camera`: whether its ball meets the triangle they make, nearer than the line's far end.
fn may_hide(occluder: &Occluder, ends: [Vec3; 2], camera: Vec3) -> bool {
    let farthest = ends
        .map(|point| geometry::length(geometry::sub(point, camera)))
        .into_iter()
        .fold(0.0, f64::max);
    let nearest = geometry::length(geometry::sub(occluder.center, camera)) - occluder.radius;
    if nearest > farthest {
        return false;
    }
    let closest = closest_on_triangle(occluder.center, [camera, ends[0], ends[1]]);
    geometry::length(geometry::sub(closest, occluder.center)) <= occluder.radius
}

/// Whether a brick of `near` is in front of `point`, seen from the camera. `triangles`: how many of
/// models were tried this frame.
fn is_hidden(point: Vec3, near: &[&Occluder], pixels: &PixelSize, triangles: &Cell<usize>) -> bool {
    let between = geometry::sub(point, pixels.camera);
    let distance = geometry::length(between);
    let Some(direction) = geometry::normalized(between) else {
        return false;
    };
    let ray = Ray {
        origin: pixels.camera,
        direction,
    };
    let ahead = AHEAD_PIXELS * pixels.at(point) + AHEAD_SHARE * distance;
    let limit = distance - ahead;
    near.iter().any(|occluder| {
        let local = occluder.frame.local_ray(&ray);
        // The camera inside its box sees through it; a box met past the point can't hide it.
        let Some((enter, _, _)) = geometry::ray_box(&local, occluder.bounds) else {
            return false;
        };
        if enter >= limit {
            return false;
        }
        let model = occluder.model.filter(|_| triangles.get() < MOST_TRIANGLES);
        match model {
            Some(model) => {
                triangles.set(triangles.get() + model.triangle_count());
                model.hit(&local).is_some_and(|(at, _)| at < limit)
            }
            None => true,
        }
    })
}

/// The point of the triangle `corners` closest to `point` (Ericson, "Real-Time Collision
/// Detection", 5.1.5).
fn closest_on_triangle(point: Vec3, [a, b, c]: [Vec3; 3]) -> Vec3 {
    use geometry::{add, dot, scale, sub};
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(point, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = sub(point, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return add(a, scale(ab, d1 / (d1 - d3)));
    }
    let cp = sub(point, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return add(a, scale(ac, d2 / (d2 - d6)));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return add(b, scale(sub(c, b), (d4 - d3) / ((d4 - d3) + (d5 - d6))));
    }
    let denominator = 1.0 / (va + vb + vc);
    add(
        a,
        add(scale(ab, vb * denominator), scale(ac, vc * denominator)),
    )
}
