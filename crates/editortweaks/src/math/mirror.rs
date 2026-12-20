//! Mirroring a brick's place across a plane through the vehicle's origin, in `f64`: what the game's
//! `UBrickEditorObject::MirrorTransform` (BRMK 0xBFD60, game RVA 0xCEDFE0) computes in `f32`,
//! through a matrix and back.
//!
//! ```text
//! Location[Axis] = -Location[Axis]
//! each of the rotation's axes (the rows of its matrix): its component along Axis negated
//! then, as a mirrored rotation isn't one, the axes picked again by the brick type's MirrorMode:
//!     None: X, -Y, Z     YForward: -X, Y, Z     ZForward: X, Y, -Z
//!     XYSymmetry: Y, X, Z     XYNegSymmetry: -Y, -X, Z
//! Location += the mirrored rotation applied to the type's MirrorRotationOrigin
//! ```
//!
//! As rotations, that is `half turn about Axis * Rotation * half turn`, the last one about the
//! brick's own axis the mode says ([`Mode::half_turn`]): a mirror image is a half turn and a point
//! reflection, and the two point reflections (the plane's, the picked axes') cancel out. A half turn
//! about X, Y or Z only swaps and negates a quaternion's components, so nothing is rounded.

use core::f64::consts::FRAC_1_SQRT_2;

use super::{Quat, Vec3, add};

/// How a brick type mirrors (`EMirrorMode`): which of its own axes its mirror image has flipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Y, the right side (`None`, and any value the game doesn't know).
    Right,
    YForward,
    ZForward,
    /// X and Y swapped: the mirror image is itself turned a quarter turn.
    XYSymmetry,
    XYNegSymmetry,
}

impl Mode {
    /// The half turn about the brick's own axis that its mirror image has.
    fn half_turn(self) -> Quat {
        let [x, y, z] = match self {
            Self::Right => [0.0, 1.0, 0.0],
            Self::YForward => [1.0, 0.0, 0.0],
            Self::ZForward => [0.0, 0.0, 1.0],
            Self::XYSymmetry => [FRAC_1_SQRT_2, -FRAC_1_SQRT_2, 0.0],
            Self::XYNegSymmetry => [FRAC_1_SQRT_2, FRAC_1_SQRT_2, 0.0],
        };
        Quat { x, y, z, w: 0.0 }
    }
}

/// How a brick type mirrors: its mode and its `MirrorRotationOrigin`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mirroring {
    pub mode: Mode,
    pub origin: Vec3,
}

impl Mirroring {
    /// The mirror image of a brick at `location` turned by `rotation`, across the plane of `axis`
    /// (0 to 2: X to Z).
    pub fn mirrored(&self, location: Vec3, rotation: Quat, axis: usize) -> (Vec3, Quat) {
        let mut location = location;
        location[axis] = -location[axis];
        let mut about = [0.0; 3];
        about[axis] = 1.0;
        let [x, y, z] = about;
        let rotation = Quat { x, y, z, w: 0.0 } * rotation * self.mode.half_turn();
        if self.origin != [0.0; 3] {
            location = add(location, rotation.rotate(self.origin));
        }
        (location, rotation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{narrow_settled, scale, widen};

    const MODES: [Mode; 5] = [
        Mode::Right,
        Mode::YForward,
        Mode::ZForward,
        Mode::XYSymmetry,
        Mode::XYNegSymmetry,
    ];

    fn plain(mode: Mode) -> Mirroring {
        Mirroring {
            mode,
            origin: [0.0; 3],
        }
    }

    /// The axes of a rotation, as the rows of the game's matrix.
    fn axes(rotation: Quat) -> [Vec3; 3] {
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|axis| rotation.rotate(axis))
    }

    /// The game's way, step by step: the mirrored axes, picked again (1-based, negative: flipped).
    fn game_axes(rotation: Quat, axis: usize, mode: Mode) -> [Vec3; 3] {
        let rows = axes(rotation).map(|mut row| {
            row[axis] = -row[axis];
            row
        });
        let picked: [i32; 3] = match mode {
            Mode::Right => [1, -2, 3],
            Mode::YForward => [-1, 2, 3],
            Mode::ZForward => [1, 2, -3],
            Mode::XYSymmetry => [2, 1, 3],
            Mode::XYNegSymmetry => [-2, -1, 3],
        };
        picked.map(|pick| {
            scale(
                rows[pick.unsigned_abs() as usize - 1],
                f64::from(pick.signum()),
            )
        })
    }

    /// Rotators all over: every quarter turn, and odd angles. None within 0.006° of straight up or
    /// down once mirrored, which `to_rotator` takes as exactly that, like the game.
    fn rotators() -> Vec<[f32; 3]> {
        let angles = [
            -180.0f32, -135.0, -90.0, -45.0, -12.1, 0.0, 0.25, 30.0, 45.0, 77.77, 90.0, 180.0,
        ];
        let mut rotators = Vec::new();
        for pitch in angles.into_iter().filter(|pitch| pitch.abs() <= 90.0) {
            for yaw in angles {
                for roll in angles {
                    rotators.push([pitch, yaw, roll]);
                }
            }
        }
        rotators
    }

    #[test]
    fn mirrors_like_the_game_in_every_mode_and_axis() {
        for rotator in rotators() {
            let rotation = Quat::from_rotator(widen(rotator));
            for mode in MODES {
                for axis in 0..3 {
                    let (_, mirrored) = plain(mode).mirrored([0.0; 3], rotation, axis);
                    let expected = game_axes(rotation, axis, mode);
                    for (ours, game) in axes(mirrored).into_iter().zip(expected) {
                        for (ours, game) in ours.into_iter().zip(game) {
                            assert!(
                                (ours - game).abs() < 1e-12,
                                "{rotator:?} {mode:?} axis {axis}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn places_are_exact_mirror_images() {
        let location = [12.1f32, -0.3, 12345.678];
        for mode in MODES {
            for axis in 0..3 {
                let (mirrored, _) = plain(mode).mirrored(widen(location), Quat::IDENTITY, axis);
                let mut expected = location;
                expected[axis] = -expected[axis];
                assert_eq!(narrow_settled(mirrored), expected);
            }
        }
    }

    #[test]
    fn mirroring_twice_stores_the_same_place() {
        let location = [-12.1f32, 7.7, 0.1];
        for rotator in rotators() {
            let rotation = Quat::from_rotator(widen(rotator));
            for mode in MODES {
                for axis in 0..3 {
                    let mirroring = plain(mode);
                    let (there, turned) = mirroring.mirrored(widen(location), rotation, axis);
                    // Stored in between, as the copy's place is.
                    let there = widen(narrow_settled(there));
                    let turned = Quat::from_rotator(widen(narrow_settled(turned.to_rotator())));
                    let (back, rotation_back) = mirroring.mirrored(there, turned, axis);
                    assert_eq!(narrow_settled(back), location);
                    // Storing three angles as `f32` rounds each by up to 7.6e-6°: 6.7e-8 here.
                    assert!(
                        rotation_back.distance(rotation) < 2e-7,
                        "{rotator:?} {mode:?} axis {axis}"
                    );
                }
            }
        }
    }

    #[test]
    fn quarter_turns_stay_quarter_turns() {
        let quarters = [-90.0f32, 0.0, 90.0, 180.0];
        for pitch in [-90.0f32, 0.0, 90.0] {
            for yaw in quarters {
                for roll in quarters {
                    let rotation = Quat::from_rotator(widen([pitch, yaw, roll]));
                    for mode in MODES {
                        for axis in 0..3 {
                            let (_, mirrored) = plain(mode).mirrored([0.0; 3], rotation, axis);
                            for angle in narrow_settled(mirrored.to_rotator()) {
                                assert_eq!(angle % 90.0, 0.0, "{pitch} {yaw} {roll} {mode:?}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_rotation_origin_turns_with_the_mirror_image() {
        let mirroring = Mirroring {
            mode: Mode::Right,
            origin: [0.0, 10.0, 0.0],
        };
        // Across Y's plane, yaw 90° becomes yaw -90°: the brick's Y points along X.
        let quarter = Quat::from_rotator([0.0, 90.0, 0.0]);
        let (location, rotation) = mirroring.mirrored([5.0, 1.0, 2.0], quarter, 1);
        let turned = rotation.rotate([0.0, 10.0, 0.0]);
        let expected = [5.0 + turned[0], -1.0 + turned[1], 2.0 + turned[2]];
        assert_eq!(location, expected);
        assert_eq!(narrow_settled(rotation.to_rotator()), [0.0, -90.0, 0.0]);
        assert_eq!(narrow_settled(location), [15.0, -1.0, 2.0]);
    }
}
