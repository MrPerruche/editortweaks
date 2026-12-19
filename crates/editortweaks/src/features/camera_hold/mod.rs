//! Holding the camera key in a vehicle goes to third person, and held again back to the camera before,
//! as before game 1.11: a setting ([`HOLD_FOR_THIRD_PERSON`], off by default). The game's own hold is
//! "Previous camera". Tapping stays "Next camera".
//!
//! How: the seat's `CycleCamera` (`game::seat_camera`) is only called by that key, one step forward
//! for a tap and one back for a hold. A step back becomes the number of steps to third person or
//! back ([`steps`]): the game itself switches the camera, and the seat remembers the last camera
//! brick while in third person.

mod steps;

use std::sync::OnceLock;

use brickrust::ue::coreuobject::UObjectBase;

use crate::framework::settings::{Section, Setting, Toggle};
use crate::framework::{hook, timings};
use crate::game::seat_camera::{self, CycleCameraFn, SeatCameras};
use crate::prelude::*;
use steps::{View, to_third_person_or_back};

pub static HOLD_FOR_THIRD_PERSON: Toggle = Toggle::new(
    "HoldForThirdPerson",
    "Hold for third person",
    "Hold the camera key to switch between third person and your last camera.",
    false,
);

pub static SETTINGS: [Section; 1] = [Section {
    title: "Driving",
    settings: &[Setting::Toggle(&HOLD_FOR_THIRD_PERSON)],
    unlisted: &[],
}];

static ORIGINAL: OnceLock<CycleCameraFn> = OnceLock::new();
static CAMERAS: OnceLock<SeatCameras> = OnceLock::new();

pub struct CameraHold;

impl Feature for CameraHold {
    fn id(&self) -> &'static str {
        "camera_hold"
    }

    fn on_engine_init(&self) {
        match engine_init() {
            Ok(()) => log!(
                "active: holding the camera key goes to third person while the setting is on (now {})",
                if HOLD_FOR_THIRD_PERSON.get() {
                    "on"
                } else {
                    "off"
                }
            ),
            Err(reason) => log!("inactive: {reason}"),
        }
    }
}

fn engine_init() -> Result<(), String> {
    let cameras = seat_camera::find()?;
    let target = cameras.cycle;
    let _ = CAMERAS.set(cameras);
    // SAFETY: `target` is the start of `USeatBrick::CycleCamera`, whose signature `cycle_camera` has.
    unsafe {
        hook::install_typed(
            "USeatBrick::CycleCamera",
            target,
            cycle_camera as CycleCameraFn,
            &ORIGINAL,
        )
    }
}

unsafe extern "C" fn cycle_camera(seat: *mut UObjectBase, steps: i32, test: bool) -> bool {
    let _span = timings::span("camera_hold::cycle_camera");
    let original = *ORIGINAL.get().expect("hook recorded before use");
    // SAFETY: the game's live seat, on the game thread (input runs there).
    let steps = unsafe { steps_for(seat, steps) };
    // SAFETY: the original with its own arguments, but for the steps: any number works.
    unsafe { timings::game("USeatBrick::CycleCamera", || original(seat, steps, test)) }
}

/// The steps to take instead of the game's `steps`: others only for a hold, with the setting on.
///
/// # Safety
/// `seat` must be a live seat. Game thread only.
unsafe fn steps_for(seat: *mut UObjectBase, steps: i32) -> i32 {
    if steps != seat_camera::PREVIOUS || !HOLD_FOR_THIRD_PERSON.get() {
        return steps;
    }
    let Some(cameras) = CAMERAS.get() else {
        return steps;
    };
    // SAFETY: per the contract.
    let (mode, last, usable) = unsafe {
        (
            cameras.mode(seat),
            cameras.last_brick(seat),
            cameras.usable(seat),
        )
    };
    let view = match mode {
        seat_camera::THIRD_PERSON => View::ThirdPerson,
        seat_camera::FIRST_PERSON => View::FirstPerson,
        _ => View::Brick,
    };
    to_third_person_or_back(view, last, &usable)
}
