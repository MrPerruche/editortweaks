//! The camera a seat shows while driving (`USeatBrick`), and the key switching it.
//!
//! `FBrActionResult UVehicleInputComponent::Action_CycleCamera(const FBrActionParams&)` (reflected;
//! BRMK 0x2204D0, game 0xDCAFE0) is the key's handler, "Next camera" tapped and "Previous camera"
//! held. It only calls `bool USeatBrick::CycleCamera(int32 Steps, bool bTest)` (BRMK 0x13AED0, game
//! 0xD2EB40) of the seat the player is in, with 1 or -1, and nothing else calls that:
//!
//! ```text
//! GetSupportedCameras(Cameras);                  // ids of the camera bricks the seat can use
//! Index = third person: Cameras.Num(); first person: Cameras.Num() + 1; else its place (or -1)
//! Count = Cameras.Num() + (someone sits there ? 2 : 1);
//! Index = (Index + Steps) % Count;               // plus Count if negative
//! return SetCamera(mode of Index, its id, bTest);
//! ```
//!
//! `SetCamera` (BRMK 0x182F30, game 0xD6A640) keeps the seat's id when going to third person, so it's
//! the last camera brick there; first person sets it to 0. Found 2026-12-19; see
//! `docs/re/seat-cameras.md`.

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::tarray::TArray;

use crate::framework::sig::{self, CodeShape, SigMatch};
use crate::game::reflection;

/// `USeatBrick::CycleCamera(Steps, bTest)`.
pub type CycleCameraFn =
    unsafe extern "C" fn(seat: *mut UObjectBase, steps: i32, test: bool) -> bool;
/// `USeatBrick::GetSupportedCameras(TArray<FBrickEditorObjectID>&)`, ids of 2 bytes.
type SupportedCamerasFn = unsafe extern "C" fn(seat: *mut UObjectBase, cameras: *mut TArray<u16>);

/// The steps of "Previous camera" (the key held).
pub const PREVIOUS: i32 = -1;

/// `USeatBrick::ESeatCameraMode`; the only other one, 2, is a camera brick.
pub const THIRD_PERSON: u8 = 0;
pub const FIRST_PERSON: u8 = 1;

/// `UVehicleInputComponent::Action_CycleCamera`, up to its call of `CycleCamera`.
const ACTION: CodeShape = CodeShape {
    name: "UVehicleInputComponent::Action_CycleCamera",
    shape: "40 53 48 83 ec 20 48 8b 89 ?? ?? ?? ?? 49 8b c0 48 8b da 48 85 c9 75 13 b2 02 48 8b cb e8 ?? ?? ?? ?? 48 8b c3 48 83 c4 20 5b c3 41 80 38 00 ba ff ff ff ff 41 b9 01 00 00 00 41 0f 94 c0 80 78 08 00 41 0f 44 d1 e8 ?? ?? ?? ??",
};
/// Where [`ACTION`] holds the `call` of `CycleCamera`.
const CYCLE_CALL: usize = 0x46;

/// The start of `USeatBrick::CycleCamera`, up to where it compares the seat's camera id.
const CYCLE: CodeShape = CodeShape {
    name: "USeatBrick::CycleCamera",
    shape: "48 89 5c 24 10 48 89 6c 24 18 48 89 74 24 20 57 41 54 41 55 41 56 41 57 48 83 ec 30 44 8b fa 45 33 ed 48 8d 54 24 20 4c 89 6c 24 20 4c 89 6c 24 28 45 0f b6 e0 48 8b e9 e8 ?? ?? ?? ?? 48 63 7c 24 28 0f b6 85 ?? ?? ?? ?? 48 8b 74 24 20 44 8d 77 01 84 c0 75 04 8b df eb 2f 3c 01 75 05 41 8b de eb 26 48 8d 0c 7e 48 8b de 48 3b f1 74 15 0f b7 85 ?? ?? ?? ??",
};
// Where `CYCLE` holds what's read from it.
/// `call` of `GetSupportedCameras`.
const SUPPORTED_CALL: usize = 0x38;
/// The seat's camera mode (`movzx eax, byte [seat + x]`).
const MODE: usize = 0x45;
/// The seat's camera brick (`movzx eax, word [seat + x]`).
const BRICK: usize = 0x72;

/// A seat is a small object: offsets beyond this are misread code.
const LARGEST_OFFSET: usize = 0x1000;

/// Where a seat's cameras are (after engine init).
pub struct SeatCameras {
    /// `USeatBrick::CycleCamera` ([`CycleCameraFn`]), to hook.
    pub cycle: *const u8,
    supported: SupportedCamerasFn,
    /// Offset of the camera mode (one byte) in the seat.
    mode: usize,
    /// Offset of the camera brick's id (2 bytes) in the seat.
    brick: usize,
}

// SAFETY: game code and offsets, the same for the whole game; only used on the game thread.
unsafe impl Send for SeatCameras {}
unsafe impl Sync for SeatCameras {}

/// Finds them from the key's reflected handler.
pub fn find() -> Result<SeatCameras, String> {
    let class = reflection::find_class("VehicleInputComponent")
        .ok_or("class VehicleInputComponent not found")?;
    let function = reflection::find_function(class, "Action_CycleCamera")?;
    let thunk =
        reflection::native_thunk(function).map_err(|e| format!("Action_CycleCamera: {e}"))?;
    let action = sig::direct_calls(thunk)
        .into_iter()
        .find(|&called| ACTION.matches(called))
        .ok_or_else(|| format!("{} isn't as expected", ACTION.name))?;
    let within = |address| SigMatch {
        address,
        function: address,
    };
    // SAFETY: the call lies within the shape matched.
    let cycle = unsafe { within(action).call_target(CYCLE_CALL) }
        .filter(|&cycle| CYCLE.matches(cycle))
        .ok_or_else(|| format!("{} isn't as expected", CYCLE.name))?;
    // SAFETY: as above.
    let supported = unsafe { within(cycle).call_target(SUPPORTED_CALL) }
        .ok_or("CycleCamera doesn't get the seat's cameras")?;
    // SAFETY: both offsets lie within the shape matched.
    let read = |at: usize| unsafe { cycle.add(at).cast::<u32>().read_unaligned() } as usize;
    let (mode, brick) = (read(MODE), read(BRICK));
    if mode >= LARGEST_OFFSET || brick >= LARGEST_OFFSET || !brick.is_multiple_of(2) {
        return Err("a seat's camera isn't laid out as expected".into());
    }
    Ok(SeatCameras {
        cycle,
        // SAFETY: the function `CycleCamera` calls first, with the seat and an empty array of the
        // 2-byte ids it then reads; a function's start (checked by `call_target`).
        supported: unsafe { core::mem::transmute::<*const u8, SupportedCamerasFn>(supported) },
        mode,
        brick,
    })
}

impl SeatCameras {
    /// The camera `seat` shows: [`THIRD_PERSON`], [`FIRST_PERSON`], or else a camera brick.
    ///
    /// # Safety
    /// `seat` must be a live seat. Game thread only.
    pub unsafe fn mode(&self, seat: *const UObjectBase) -> u8 {
        // SAFETY: per the contract; read where the game's own code reads it.
        unsafe { seat.cast::<u8>().add(self.mode).read() }
    }

    /// The id of the camera brick `seat` shows, or showed before third person; 0 for none.
    ///
    /// # Safety
    /// As for [`Self::mode`].
    pub unsafe fn last_brick(&self, seat: *const UObjectBase) -> u16 {
        // SAFETY: per the contract; read where the game's own code reads it.
        unsafe { seat.cast::<u8>().add(self.brick).cast::<u16>().read() }
    }

    /// The ids of the camera bricks `seat` can use, in the order the key goes through them.
    ///
    /// # Safety
    /// As for [`Self::mode`].
    pub unsafe fn usable(&self, seat: *mut UObjectBase) -> Vec<u16> {
        // SAFETY: per the contract; called as `CycleCamera` does, with an empty array, which the
        // game fills from its allocator and is ours to free.
        unsafe {
            let mut cameras = TArray::<u16>::new();
            (self.supported)(seat, &mut cameras);
            let ids = cameras.iter().collect();
            if !cameras.data.is_null() {
                cameras.free();
            }
            ids
        }
    }
}
