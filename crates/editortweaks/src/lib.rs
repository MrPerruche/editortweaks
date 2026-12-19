//! editortweaks: a native Brick Rigs mod that extends the vehicle editor.
//!
//! The brickworks loader loads this DLL from `<game>/brickworks/editortweaks.dll` very early in
//! process start-up (before the engine exists) and calls [`mod_info`] then [`mod_init`].
//! From there [`framework::lifecycle`] drives every feature listed in [`features::ALL`].

mod features;
mod framework;
mod game;
mod math;
mod platform;
mod prelude;

use core::ffi::CStr;

use brickworks::modinfo::ModInfo;

/// Game version this build was developed against. Informational: the loader logs it and the
/// `hello` feature warns when the running game reports a different version.
pub const TARGET_GAME_VERSION: &CStr = c"1.11.8";

/// The mod's name in the game's menus, with its version: "Editor tweaks 0.2" for 0.2.0, "Editor
/// tweaks 0.2.1" for 0.2.1.
pub const MENU_TITLE: &str = match env!("CARGO_PKG_VERSION_PATCH").as_bytes() {
    b"0" => concat!(
        "Editor tweaks ",
        env!("CARGO_PKG_VERSION_MAJOR"),
        ".",
        env!("CARGO_PKG_VERSION_MINOR")
    ),
    _ => concat!("Editor tweaks ", env!("CARGO_PKG_VERSION")),
};

/// Describes the mod to the loader (printed in `brickworks.txt`).
#[unsafe(no_mangle)]
pub extern "C" fn mod_info() -> ModInfo {
    ModInfo {
        name: c"editortweaks".as_ptr().cast(),
        description: c"Vehicle editor improvements".as_ptr().cast(),
        version: concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr(),
        game_version: TARGET_GAME_VERSION.as_ptr().cast(),
        authors: c"Perru".as_ptr().cast(),
    }
}

/// Called once by the loader, before the engine initializes.
#[unsafe(no_mangle)]
pub extern "C" fn mod_init() {
    // A test build past its expiry date starts nothing.
    if !framework::expiry::allows_start() {
        return;
    }
    framework::lifecycle::start(features::ALL, features::SETTINGS);
}
