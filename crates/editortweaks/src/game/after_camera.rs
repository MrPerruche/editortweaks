//! Running things once the frame's camera is final, for what's drawn over the 3D view where
//! something shows in it. The editor's tick (`game::brick_editor::after_tick`) is too early: the
//! engine moves the camera after every actor ticked (`UWorld::Tick`, then each player controller's
//! `UpdateCameraManager`), so places on the screen worked out in the tick are the last frame's, and
//! what's drawn there trails the view by a frame while the camera moves. The frame's scene and its UI
//! are both drawn after that, so what's placed then is exactly where the scene shows it.
//!
//! Each editor tick is followed by one call: after the camera's update, else (the game paused, or
//! the camera manager not found) at the end of the tick, as before ([`order`]).

mod order;

use std::panic::Location;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use brickrust::ue::coreuobject::UObjectBase;

use crate::framework::hook;
use crate::framework::timings;
use crate::game::brick_editor::{self, AfterTick, BrickEditor};
use crate::game::camera_manager::{DO_UPDATE_CAMERA, DoUpdateCameraFn};
use crate::game::reflection;
use crate::game::weak_object::WeakObject;
use crate::prelude::*;

use order::{Order, Update};

/// What runs when no editor ticked since the camera's last update: it was left.
pub type NoEditor = fn();

static ORIGINAL: OnceLock<DoUpdateCameraFn> = OnceLock::new();
static CALLBACKS: Mutex<Vec<(AfterTick, &'static str)>> = Mutex::new(Vec::new());
static NO_EDITOR: Mutex<Vec<NoEditor>> = Mutex::new(Vec::new());
static ORDER: Mutex<Order<Ticked>> = Mutex::new(Order::new());
static GAME: OnceLock<Option<Game>> = OnceLock::new();

/// Tells whose camera a camera manager is.
struct Game {
    editor: BrickEditor,
    /// Offset of `APlayerCameraManager::PCOwner`.
    owner: usize,
}

/// An editor's tick.
#[derive(Clone, Copy)]
struct Ticked {
    editor: WeakObject,
    delta: f32,
}

// SAFETY: a weak pointer to a game object, only used on the game thread.
unsafe impl Send for Ticked {}

fn order() -> MutexGuard<'static, Order<Ticked>> {
    ORDER.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `callback` once for every editor tick, when the frame's camera is final (see the module's
/// notes), in the order features asked.
#[track_caller]
pub fn after_camera(callback: AfterTick) -> Result<(), String> {
    // The editor's tick is what's followed.
    brick_editor::hook_tick()?;
    CALLBACKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((callback, brick_editor::caller_name(Location::caller())));
    install();
    Ok(())
}

/// Runs `callback` when the camera's updated with no editor having ticked, every such frame.
pub fn without_editor(callback: NoEditor) {
    NO_EDITOR
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(callback);
}

/// Hooks the camera's update, once.
fn install() {
    static TRIED: std::sync::Once = std::sync::Once::new();
    TRIED.call_once(|| {
        let hooked = DO_UPDATE_CAMERA.resolve().and_then(|target| {
            // SAFETY: `target` is the start of ABrickCameraManager::DoUpdateCamera, and the detour
            // has its signature.
            unsafe {
                hook::install_typed(
                    DO_UPDATE_CAMERA.name,
                    target,
                    do_update_camera as DoUpdateCameraFn,
                    &ORIGINAL,
                )
            }
        });
        if let Err(reason) = hooked {
            log!("what's drawn over the view trails the camera by a frame: {reason}");
        }
    });
}

/// `editor` ticked, and everything that runs after it did (called by `game::brick_editor`).
pub(super) fn editor_ticked(editor: *mut UObjectBase, delta: f32) {
    // SAFETY: the live editor ticking.
    let editor = unsafe { WeakObject::new(editor) };
    let now = order().tick(Ticked { editor, delta });
    if let Some(ticked) = now {
        run(&ticked);
    }
}

fn run(ticked: &Ticked) {
    let Some(editor) = ticked.editor.get_live() else {
        return;
    };
    // Copied out, so that no lock is held meanwhile.
    let callbacks = CALLBACKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    for (callback, name) in callbacks {
        let _span = timings::span(name);
        callback(editor, ticked.delta);
    }
}

/// What tells whose camera it is, looked for once (after engine init: cameras are updated then).
fn game() -> Option<&'static Game> {
    GAME.get_or_init(|| {
        let found = (|| {
            let manager = reflection::find_class("PlayerCameraManager")
                .ok_or("class PlayerCameraManager not found")?;
            Ok::<_, String>(Game {
                editor: brick_editor::find()?,
                owner: reflection::field_offset(manager, "PCOwner", "ObjectProperty", 8)?,
            })
        })();
        found
            .map_err(|reason| log!("what's drawn over the view trails the camera: {reason}"))
            .ok()
    })
    .as_ref()
}

unsafe extern "C" fn do_update_camera(manager: *mut UObjectBase, delta: f32) {
    let original = *ORIGINAL.get().expect("hook recorded before use");
    // SAFETY: the original function with its own arguments.
    timings::game(DO_UPDATE_CAMERA.name, || unsafe {
        original(manager, delta)
    });
    let waiting = order().waiting();
    // SAFETY: the live camera manager updating.
    let is_editors = waiting.is_some_and(|ticked| unsafe { is_camera_of(manager, &ticked) });
    let update = order().update(manager as usize, is_editors);
    match update {
        Update::Show(ticked) => run(&ticked),
        Update::NoEditor => {
            let callbacks = NO_EDITOR
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            for callback in callbacks {
                callback();
            }
        }
        Update::Nothing => {}
    }
}

/// Whether `manager` is the camera of the player whose editor `ticked`.
///
/// # Safety
/// `manager` must be a live camera manager. Game thread only.
unsafe fn is_camera_of(manager: *mut UObjectBase, ticked: &Ticked) -> bool {
    let (Some(editor), Some(game)) = (ticked.editor.get_live(), game()) else {
        return false;
    };
    // SAFETY: per the contract, its field read at its reflected offset; the editor is live
    // (`WeakObject::get_live`).
    unsafe {
        let owner = manager
            .cast::<u8>()
            .add(game.owner)
            .cast::<*mut UObjectBase>()
            .read();
        !owner.is_null() && owner == game.editor.player_controller(editor)
    }
}
