//! The mod's own icon (a pear), for the game's widgets: they take an icon as a texture's path
//! (`TSoftObjectPtr<UTexture2D>`), not as a texture.
//!
//! How: the picture is in the DLL, decoded by the engine into a texture ([`Textures::import_buffer`]),
//! which lies in the engine's package of temporary objects, `/Engine/Transient`. A soft pointer
//! looks for a loaded object by its path before loading a file, so the path
//! `/Engine/Transient.<the texture's name>` finds it, for as long as it lives: it's marked as a root
//! of garbage collection, and lives until the game ends.
//!
//! Made like the game's icons (64 x 64, a 2 px black outline, 2 px of margin) with
//! `tools/make_icon.py`; `assets/icon_128.png` is the same, larger, and not in the DLL.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, Ordering};

use brickrust::ue::coreuobject::{GObjects, UObjectBase};
use brickrust::ue::fname::FName;

use crate::game::kismet;
use crate::game::menu::SoftPointer;
use crate::game::reflection::{self, Parameters, put, take};
use crate::game::textures::{Call, POINTER, Textures};
use crate::prelude::log;

const PNG: &[u8] = include_bytes!("../../assets/icon_64.png");

/// The icon used if ours can't be made: the game's car and wrench.
const FALLBACK: &str = "/Game/BrickRigs/UI/Textures/Icons/T_VehicleEditor.T_VehicleEditor";

/// The package of objects made without one (`GetTransientPackage()`).
const TRANSIENT: &str = "/Engine/Transient";

/// `EInternalObjectFlags::RootSet`: never garbage collected (`UObjectBaseUtility::AddToRoot`).
const ROOT_SET: i32 = 1 << 30;

static PATH: OnceLock<String> = OnceLock::new();

/// The path of the mod's icon, made the first time. Game thread only, from the game's loading of its
/// assets on.
pub fn path() -> Result<FName, String> {
    let path = PATH.get_or_init(|| {
        make().unwrap_or_else(|reason| {
            log!("the mod's icon wasn't made, the game's is used: {reason}");
            FALLBACK.into()
        })
    });
    kismet::string_to_name(path)
}

fn make() -> Result<String, String> {
    const LIBRARY: &str = "KismetSystemLibrary";
    let library = reflection::find_object("Default__KismetSystemLibrary", LIBRARY)
        .ok_or("KismetSystemLibrary's default object not found")?;
    let resolve = Call::find(
        LIBRARY,
        "Conv_SoftObjectReferenceToObject",
        [
            (
                "SoftObject",
                "SoftObjectProperty",
                size_of::<SoftPointer>() as i32,
            ),
            ("ReturnValue", "ObjectProperty", POINTER),
        ],
    )?;
    let textures = Textures::find()?;
    // SAFETY: on the game thread; the engine's function doesn't use its context, any live object
    // does.
    let texture = unsafe { textures.import_buffer(library, PNG) };
    if texture.is_null() {
        return Err("the engine didn't decode it".into());
    }
    // SAFETY: the live texture just made; nothing has run since that could collect it.
    let path = unsafe {
        let path = transient_path(texture)?;
        keep(texture)?;
        path
    };
    let mut parameters = Parameters::new();
    // SAFETY: a static function called on its library's default object, with its parameters at their
    // reflected offsets; it only reads the pointer, which owns nothing.
    let found = unsafe {
        put(
            &mut parameters,
            resolve.parameters[0],
            SoftPointer::new(kismet::string_to_name(&path)?),
        );
        resolve.function.call(library, &mut parameters);
        take::<*mut UObjectBase>(&parameters, resolve.parameters[1])
    };
    if found != texture {
        return Err(format!("{path} doesn't lead to it"));
    }
    log!("the mod's icon is {path}");
    Ok(path)
}

/// The path of `object`, which must lie directly in [`TRANSIENT`].
///
/// # Safety
/// `object` must be a live object. Game thread only.
unsafe fn transient_path(object: *const UObjectBase) -> Result<String, String> {
    // SAFETY: per the contract; a live object's outer is live.
    unsafe {
        let outer = (*object).outer_private;
        if outer.is_null() || !reflection::name_is(&(*outer).name_private, TRANSIENT) {
            return Err(format!("it isn't in {TRANSIENT}"));
        }
        let name = &(*object).name_private;
        let text = reflection::name_text(name);
        // `FName` keeps the number of `Texture2D_5` apart, plus one (0: none).
        Ok(match name.number {
            0 => format!("{TRANSIENT}.{text}"),
            number => format!("{TRANSIENT}.{text}_{}", number - 1),
        })
    }
}

/// Keeps `object` from being garbage collected until the game ends.
///
/// # Safety
/// `object` must be a live object. Game thread only.
unsafe fn keep(object: *mut UObjectBase) -> Result<(), String> {
    // SAFETY: a live object's index is its slot in the global object array, whose flags the engine
    // also changes atomically.
    unsafe {
        let item = GObjects().array.Get((*object).internal_index);
        if (*item).object != object {
            return Err("it isn't in the global object array".into());
        }
        AtomicI32::from_ptr(&raw mut (*item).flags).fetch_or(ROOT_SET, Ordering::Relaxed);
    }
    Ok(())
}
