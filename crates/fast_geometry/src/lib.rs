//! Fast Edit's geometry, without game code so that it's tested (`docs/fast-edit-mode.md`):
//!
//! - [`array`]: where copies of bricks go in a pattern (rows, grids, rings, along a path).
//! - [`layout`]: a pattern still being changed, by handles or exact values.
//! - [`bridge`]: where a new brick goes to span two pieces of bricks (corners, edges, faces).
//! - [`shape`]: constraint shapes (point, line, plane, sphere, cylinder, box, path) points are kept on.
//! - [`constraint`]: constraints as the player makes them: points, relative to bricks or not.
//! - [`screen`]: lines as they show on the screen: what of them, and their dashes.
//! - [`guide_color`]: the color of guides beside a UI style's accent.
//! - [`rotation`]: the rotation giving a box its axes.
//!
//! Everything is in double precision, in one space (the vehicle's, in the mod), in centimeters.

pub mod array;
pub mod bridge;
pub mod constraint;
pub mod guide_color;
pub mod layout;
pub mod rotation;
pub mod screen;
pub mod shape;
pub mod vector;

pub use vector::Vec3;
