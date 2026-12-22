//! The editor's own snapping (`UBrickUserSettings`): whether it's on (Space in the game's modes),
//! and its grid and angle steps, which the move mode moves and turns bricks by. All through
//! reflection: the settings object from `GetUserSettings()`, the fields by name.
//!
//! Only the values, as `game::editor_settings`: a panel's row named as the game's property
//! ([`DISTANCE`], [`ANGLE`], [`ENABLED`]) has the game save them.

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::uclass::UStruct;

use crate::game::reflection::{self, BoolField, Getter};

/// The settings' names.
pub const ENABLED: &str = "bEditorSnappingEnabled";
pub const DISTANCE: &str = "EditorGridSnappingDistance";
pub const ANGLE: &str = "EditorGridSnappingAngle";

/// The settings' values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Snapping {
    pub enabled: bool,
    /// The grid's step (cm).
    pub distance: f32,
    /// The angles' step (degrees).
    pub angle: f32,
}

pub struct GridSnapping {
    /// `UBrickUserSettings`' default object, to call its static functions on.
    defaults: *mut UObjectBase,
    /// `static UBrickUserSettings* UBrickUserSettings::GetUserSettings()`.
    settings: Getter<*mut UObjectBase>,
    enabled: BoolField,
    /// Offsets of the two steps (floats).
    distance: usize,
    angle: usize,
}

// SAFETY: reflection records and an object living as long as the game; only used on the game
// thread.
unsafe impl Send for GridSnapping {}
unsafe impl Sync for GridSnapping {}

/// Finds the settings' fields. After engine init.
pub fn find() -> Result<GridSnapping, String> {
    let class =
        reflection::find_class("BrickUserSettings").ok_or("class BrickUserSettings not found")?;
    // SAFETY: a live class from reflection.
    let settings: *const UStruct = unsafe { &raw const (*class).ustruct };
    Ok(GridSnapping {
        defaults: reflection::find_object("Default__BrickUserSettings", "BrickUserSettings")
            .ok_or("BrickUserSettings' default object not found")?,
        settings: Getter::find(class, "GetUserSettings", "ObjectProperty")?,
        enabled: reflection::bool_field(settings, ENABLED)?,
        distance: reflection::field_offset(class, DISTANCE, "FloatProperty", 4)?,
        angle: reflection::field_offset(class, ANGLE, "FloatProperty", 4)?,
    })
}

impl GridSnapping {
    /// The settings object, if there is one.
    ///
    /// # Safety
    /// Game thread only.
    unsafe fn object(&self) -> Option<*mut u8> {
        // SAFETY: per the contract; a static function, called on the default object.
        let settings = unsafe { self.settings.call(self.defaults) };
        (!settings.is_null()).then_some(settings.cast())
    }

    /// The values now.
    ///
    /// # Safety
    /// Game thread only.
    pub unsafe fn get(&self) -> Option<Snapping> {
        // SAFETY: per the contract; the settings are a live UBrickUserSettings, and the fields'
        // places come from reflection.
        unsafe {
            let settings = self.object()?;
            Some(Snapping {
                enabled: self.enabled.get(settings),
                distance: settings.add(self.distance).cast::<f32>().read(),
                angle: settings.add(self.angle).cast::<f32>().read(),
            })
        }
    }

    /// Sets the values.
    ///
    /// # Safety
    /// Game thread only.
    pub unsafe fn set(&self, to: Snapping) {
        // SAFETY: as for `get`.
        unsafe {
            let Some(settings) = self.object() else {
                return;
            };
            self.enabled.set(settings, to.enabled);
            settings.add(self.distance).cast::<f32>().write(to.distance);
            settings.add(self.angle).cast::<f32>().write(to.angle);
        }
    }
}
