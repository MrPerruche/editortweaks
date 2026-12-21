//! The logic of the mod's editor modes (`features/editor_modes`), without game code so that it's
//! tested:
//!
//! - [`Switch`]: which mode is on, when a switch that was asked for happens, and what the modes are
//!   told about it.
//! - [`bar`]: the columns of the modes' row in the editor's bar.
//! - [`NameSet`]: the game's set of names (`TSet<FName>`), which a mode fills with the actions whose
//!   keys it leaves out.
//! - [`tap`]: keys telling a tap from a hold (the Fast Edit mode's key, snapping on Space).

pub mod bar;
mod name_set;
mod switch;
pub mod tap;

pub use name_set::{Element, NameSet};
pub use switch::{Event, Switch};
