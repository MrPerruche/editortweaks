//! Turning moved bricks about a point: a constraint of one point ([`super::constraints`]). The
//! grabbed point goes round it as on a ball, under the mouse, the bricks turning the shortest way.

use fast_geometry::shape::Shape;

use super::geometry::{self, Ray, Vec3};
use super::hinge;
use super::motion::Motion;
use crate::math::Quat;

/// The nearest the grabbed point may be to the pivot and still go round it (cm).
const MIN_RADIUS: f64 = 1e-3;

/// A drag of the moved bricks about a point.
#[derive(Clone, Copy, Debug)]
pub struct Pivot {
    /// The point turned about.
    pub at: Vec3,
    /// The grabbed point, as grabbed.
    grabbed: Vec3,
}

impl Pivot {
    /// `None` with the grabbed point on the pivot: it can't go round it.
    pub fn new(at: Vec3, grabbed: Vec3) -> Option<Self> {
        let radius = geometry::length(geometry::sub(grabbed, at));
        (radius > MIN_RADIUS).then_some(Self { at, grabbed })
    }

    /// The motion turning the grabbed point to the side of the pivot the mouse `ray` is on: where it
    /// meets the ball the point goes round on (the meeting nearest `now`, where the point is), or
    /// passes it nearest.
    pub fn follow(&self, ray: &Ray, now: Vec3, step: f64) -> Motion {
        let ball = Shape::Sphere {
            center: self.at,
            radius: geometry::length(geometry::sub(self.grabbed, self.at)),
        };
        let target = ball
            .along_line(ray.origin, ray.direction, now)
            .unwrap_or_else(|| {
                let along = geometry::dot(geometry::sub(self.at, ray.origin), ray.direction);
                geometry::along(ray, along)
            });
        self.toward(target, step)
    }

    /// The motion turning the grabbed point toward `target`, by whole `step`s of degrees if it's not
    /// 0.
    pub fn toward(&self, target: Vec3, step: f64) -> Motion {
        let from = geometry::sub(self.grabbed, self.at);
        let onto = geometry::sub(target, self.at);
        let across = geometry::cross(from, onto);
        let degrees = geometry::length(across)
            .atan2(geometry::dot(from, onto))
            .to_degrees();
        let rotation = match geometry::normalized(across) {
            Some(axis) => Quat::from_axis_angle(axis, hinge::stepped(degrees, step)),
            // Straight on, or straight back (any way round does: none is taken).
            None => Quat::IDENTITY,
        };
        Motion {
            rotation,
            pivot: self.at,
            to: self.at,
        }
    }
}
