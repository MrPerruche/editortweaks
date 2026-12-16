//! Keeps what other versions of the mod wrote in the player's files.
//!
//! Players switch between versions (0.2 and 1.0 live side by side), and the mod rewrites a file
//! whole when something in it changes. What this version doesn't know must survive that:
//!
//! - [`ini`]: the settings, `EditorTweaks.ini`;
//! - [`Unknown`]: the TOML files, a vehicle's `editortweaks.toml` and `EditorTweaks-Folders.toml`.

pub mod ini;
mod unknown;

pub use unknown::Unknown;
