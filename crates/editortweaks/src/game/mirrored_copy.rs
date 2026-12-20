//! The mirrored copies of mirror mode, for computing their places again in `f64`
//! (`features/precise_moves`): which brick a moved copy is computed from, how its type mirrors, and
//! the function that mirrors an object in place when a copy is created. Found through BRMK 1.11.6's
//! exports, then in game 1.11.8; see `docs/re/editor-operations.md` ("Mirrored copies").
//!
//! ```text
//! // UBrickEditorMoveMode::GetEffectiveObjectTransform(Object, Moved, MirroredMoved)
//! //     (BRMK 0xADA10, game 0xCE3140), past the two reference bricks:
//! Mirrored = Object->EditorParams->MirroredObject
//! Source = Flags & 0x200 && Mirrored && Mirrored->EditorParams->SelectionState ? Mirrored : null
//! ...                                         // Source (or Object) carried along the move
//! if (Source && MirrorAxis) Source->MirrorTransform(Location, Rotation, out, out, MirrorAxis)
//! ```

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::tshared::FWeakObjectPtr;
use brickrust::ue::uclass::UClass;

use crate::framework::sig::FunctionSig;
use crate::game::editor_object::Vector;
use crate::game::move_mode::MoveMode;
use crate::game::reflection;
use crate::game::weak_object;
use crate::math::mirror::{Mirroring, Mode};
use crate::math::{self, Quat, Vec3};

/// Its source looked up: the mirrored object's weak pointer, first in `EditorParams`, read (call at
/// +6), `EditorParams` again (offset at +21), the copy's flag (+24) in the flags (offset at +31),
/// the mirrored object's `EditorParams` (offset at +54) and selection state (offset at +63).
const SOURCE: FunctionSig = FunctionSig {
    name: "UBrickEditorMoveMode::GetEffectiveObjectTransform source",
    pattern: "48 85 c9 74 ?? e8 ?? ?? ?? ?? 48 8b f0 eb ?? 49 8b f4 48 8b 57 ?? 41 b9 ?? ?? ?? ?? 48 8d 42 ?? 48 85 d2 74 ?? 66 44 85 08 74 ?? 48 8b c8 48 85 f6 74 ?? 4c 8b 46 ?? 4d 85 c0 74 ?? 45 38 60 ??",
};

/// Its end: the move's mirror axis read (offset at +8), then the source mirrored.
const AXIS: FunctionSig = FunctionSig {
    name: "UBrickEditorMoveMode::GetEffectiveObjectTransform mirror axis",
    pattern: "48 85 f6 74 ?? 41 8b 4f ?? 85 c9 74 ?? 0f 28 c7 89 4c 24 ?? 0f c6 c7 55 48 8d 43 10",
};

/// `void UBrickEditorObject::MirrorBrickEditorObject(EAxis::Type)` (BRMK 0xBFCB0, game 0xCEDF40):
/// the object's own spawn rotation (offset at +26) and location (offsets at +50, +59) mirrored in
/// place, then `OnMirrorBrickEditorObject` (sizes, spinner angles). Only called while creating
/// mirrored copies.
const MIRROR_OBJECT: FunctionSig = FunctionSig {
    name: "UBrickEditorObject::MirrorBrickEditorObject",
    pattern: "0f 28 05 ?? ?? ?? ?? 8b f2 4c 8b f1 66 0f 7f 44 24 ?? 48 8d 54 24 ?? 48 83 c1 ?? e8 ?? ?? ?? ?? 4c 8b c0 89 74 24 ?? 48 8d 44 24 ?? 49 8b ce 4d 8d 4e ?? 48 89 44 24 ?? 49 8d 56 ?? e8",
};

/// `void UBrickEditorObject::MirrorBrickEditorObject(EAxis::Type Axis)`.
pub type MirrorObjectFn = unsafe extern "C" fn(object: *mut UObjectBase, axis: u32);

/// [`MIRROR_OBJECT`], to hook, if it mirrors the place `moves` knows.
pub fn mirror_object(moves: &MoveMode) -> Result<*const u8, String> {
    let found = MIRROR_OBJECT.locate()?;
    // SAFETY: each offset lies inside the matched pattern (see its comment).
    let byte = |offset| usize::from(unsafe { found.address.add(offset).read() });
    let (location, rotation) = moves.spawn_offsets();
    if [byte(50), byte(59), byte(26)] != [location, location, rotation] {
        return Err(format!("{}: offsets disagree", MIRROR_OBJECT.name));
    }
    Ok(found.function)
}

/// Where the game keeps what tells a moved mirrored copy (offsets from its code).
pub struct MovedCopies {
    /// In editor objects.
    editor_params: usize,
    /// In `EditorParams`: the flags, the one of copies moved with their source, the selection state.
    flags: usize,
    copy: u16,
    selected: usize,
    /// In the move mode.
    axis: usize,
}

impl MovedCopies {
    pub fn find() -> Result<Self, String> {
        let source = SOURCE.locate()?;
        let axis = AXIS.locate()?;
        if source.function != axis.function {
            return Err(format!("{} isn't where expected", AXIS.name));
        }
        // SAFETY: each offset lies inside its matched pattern (see the patterns' comments).
        unsafe {
            let byte = |offset| usize::from(source.address.add(offset).read());
            let copy = source.address.add(24).cast::<u32>().read_unaligned();
            if byte(21) != byte(54) {
                return Err(format!("{}: offsets disagree", SOURCE.name));
            }
            Ok(Self {
                editor_params: byte(21),
                flags: byte(31),
                copy: u16::try_from(copy).map_err(|_| format!("{}: flag", SOURCE.name))?,
                selected: byte(63),
                axis: usize::from(axis.address.add(8).read()),
            })
        }
    }

    /// The brick the move mode `mode` computes `object`'s place from by mirroring it, and the axis
    /// (0 to 2: X to Z), if `object` is a copy moved with its source.
    ///
    /// # Safety
    /// `mode` must be a live move mode, `object` a live editor object. Game thread only.
    pub unsafe fn source(
        &self,
        mode: *const UObjectBase,
        object: *const UObjectBase,
    ) -> Option<(*mut UObjectBase, usize)> {
        // SAFETY: per the contract; the offsets come from the game's own code reading them here,
        // `EditorParams` is null or points to the object's parameters, living as long as it.
        unsafe {
            let params = |object: *const UObjectBase| {
                let params = object
                    .byte_add(self.editor_params)
                    .cast::<*const u8>()
                    .read();
                (!params.is_null()).then_some(params)
            };
            let own = params(object)?;
            if own.add(self.flags).cast::<u16>().read_unaligned() & self.copy == 0 {
                return None;
            }
            let source = weak_object::resolve(own.cast::<FWeakObjectPtr>().read_unaligned())?;
            if params(source)?.add(self.selected).read() == 0 {
                return None;
            }
            let axis = mode.byte_add(self.axis).cast::<u32>().read();
            Some((source, axis_index(axis)?))
        }
    }
}

/// An `EAxis` (X 1, Y 2, Z 3) as a coordinate's index.
pub fn axis_index(axis: u32) -> Option<usize> {
    (1..=3).contains(&axis).then(|| axis as usize - 1)
}

/// How brick types mirror, from their static info by reflection (after engine init).
pub struct TypeMirroring {
    /// Offset of `UBrickEditorObject::StaticInfoClass`.
    static_info_class: usize,
    /// Offsets of `UBrickEditorObjectStaticInfo::MirrorMode` (one byte) and `MirrorRotationOrigin`.
    mode: usize,
    origin: usize,
    /// The values of `EMirrorMode`.
    modes: [(i64, Mode); 4],
}

impl TypeMirroring {
    pub fn find() -> Result<Self, String> {
        let class = |name| reflection::find_class(name).ok_or(format!("class {name} not found"));
        let object = class("BrickEditorObject")?;
        let info = class("BrickEditorObjectStaticInfo")?;
        let value = |entry| reflection::enum_value("EMirrorMode", entry);
        Ok(Self {
            static_info_class: reflection::field_offset(
                object,
                "StaticInfoClass",
                "ClassProperty",
                8,
            )?,
            mode: reflection::field_offset(info, "MirrorMode", "ByteProperty", 1)
                .or_else(|_| reflection::field_offset(info, "MirrorMode", "EnumProperty", 1))?,
            origin: reflection::field_offset(info, "MirrorRotationOrigin", "StructProperty", 12)?,
            modes: [
                (value("EMirrorMode::YForward")?, Mode::YForward),
                (value("EMirrorMode::ZForward")?, Mode::ZForward),
                (value("EMirrorMode::XYSymmetry")?, Mode::XYSymmetry),
                (value("EMirrorMode::XYNegSymmetry")?, Mode::XYNegSymmetry),
            ],
        })
    }

    /// The mirror image of `object` if it's at `location` with `rotation` (pitch, yaw, roll),
    /// across the plane of `axis` (0 to 2). `None` if it has no static info.
    ///
    /// # Safety
    /// `object` must be a live editor object. Game thread only.
    pub unsafe fn mirrored(
        &self,
        object: *const UObjectBase,
        location: Vector,
        rotation: Vector,
        axis: usize,
    ) -> Option<(Vec3, Quat)> {
        // SAFETY: per the contract; the offsets come from reflection, the class field holds null or
        // a live `BrickEditorObjectStaticInfo` class, whose default object is one too.
        let mirroring = unsafe {
            let class = object
                .byte_add(self.static_info_class)
                .cast::<*const UClass>()
                .read();
            if class.is_null() {
                return None;
            }
            let info = reflection::default_object(class)?.cast::<u8>();
            let mode = i64::from(info.add(self.mode).read());
            Mirroring {
                mode: self
                    .modes
                    .iter()
                    .find(|(value, _)| *value == mode)
                    .map_or(Mode::Right, |(_, mode)| *mode),
                origin: math::widen(info.add(self.origin).cast::<Vector>().read_unaligned()),
            }
        };
        let rotation = Quat::from_rotator(math::widen(rotation));
        Some(mirroring.mirrored(math::widen(location), rotation, axis))
    }
}
