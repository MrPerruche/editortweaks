//! Importing a saved vehicle's bricks into the open one, as the vehicle browser's Import does: the
//! reflected `void ABrickPlayerController::EnterEditor(EUGCType, const FUGCFileInfo& InFileInfo,
//! bool bImport, AActor*)` (BRMK 0x2A5840) with `bImport`, called through `ProcessEvent`. In the
//! editor already, it loads the item additively (`UBrickEditorDefaultMode::LoadItem(Info, true)`):
//! one undo step, no unsaved-changes question, the open vehicle's file info untouched. Loading is
//! synchronous. A bad or too new file adds nothing, and the game neither tells the player nor says
//! so in the return value (seen in game 2026-12-19): the caller has to look whether bricks came.
//! Found 2026-12-06 in BRMK 1.11.6, see `docs/re/brv-save-import.md`.
//!
//! The file info names a saved vehicle (`FileType` 1 `Saved`, `UGCType` 1 `Vehicle`, its folder's
//! name as `LocalItemId`: values seen in game, `docs/re/references.md`). `FUGCFileInfo` has a
//! vtable (and its `AuthorId` another), so it isn't made from zeroes: the parameter is a bitwise
//! copy of the editor's own file info, a live one, with those three fields replaced. The game only
//! reads it (`const&`, copying what it keeps) and `ProcessEvent` destroys nothing, so the copy's
//! strings and arrays stay the editor's, never freed twice; the id is a string of ours, which the
//! game copies.

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::uclass::UStruct;

use crate::game::reflection::{self, Function, Parameters};
use crate::game::slider_text::{FString, OwnedFString};

/// `EUGCFileType::Saved` and `EUGCType::Vehicle`, as the editor's file info holds them for a saved
/// vehicle.
const SAVED: u8 = 1;
const VEHICLE: u8 = 1;
/// Where `ABrickEditor`'s file info is after its `PlayerController` (as `game::editor_file`).
const FILE_INFO_AFTER_CONTROLLER: usize = 0x30;
const MODE_AFTER_CONTROLLER: usize = 0x140;

/// Return values of `EnterEditor` that zeroed parameters make valid and that need no freeing.
const PLAIN_RETURNS: &[&str] = &[
    "BoolProperty",
    "ByteProperty",
    "EnumProperty",
    "IntProperty",
    "ObjectProperty",
];

pub struct ImportAction {
    /// Offset of `EnterEditor`'s return value if it's a `bool` (game 1.11.8): false is a refusal.
    succeeded: Option<usize>,
    enter_editor: Function,
    /// Offsets of the parameters: the type, the file info, `bImport` (and the actor, left null).
    ugc_type: usize,
    info: usize,
    import: usize,
    /// `FUGCFileInfo`'s size and the offsets of its `FileType`, `UGCType` and `LocalItemId`.
    info_size: usize,
    file_type_field: usize,
    ugc_type_field: usize,
    local_id_field: usize,
    /// Offsets of the editor's `PlayerController` and of its file info.
    controller: usize,
    editor_info: usize,
}

// SAFETY: reflection records living as long as the game; only used on the game thread.
unsafe impl Send for ImportAction {}
unsafe impl Sync for ImportAction {}

impl ImportAction {
    /// After engine init.
    pub fn find() -> Result<Self, String> {
        let class = |name| reflection::find_class(name).ok_or(format!("class {name} not found"));
        let enter_editor = Function::find(class("BrickPlayerController")?, "EnterEditor")?;
        // By name: game 1.11.8 added a return value (a plain one is left zeroed and read after).
        let ugc_type = enter_editor.parameter("InUGCType", "EnumProperty", 1)?;
        let import = enter_editor.parameter("bImport", "BoolProperty", 1)?;
        enter_editor.parameter("EntryPoint", "ObjectProperty", 8)?;
        let returned = enter_editor.return_kind(PLAIN_RETURNS)?;
        let succeeded = match returned {
            Some("BoolProperty") => {
                Some(enter_editor.parameter("ReturnValue", "BoolProperty", 1)?)
            }
            _ => None,
        };
        let info_struct: *const UStruct = reflection::find_object("UGCFileInfo", "ScriptStruct")
            .ok_or("struct UGCFileInfo not found")?
            .cast_const()
            .cast();
        // SAFETY: a live struct record.
        let info_size = unsafe { reflection::struct_size(info_struct) };
        let info = enter_editor.parameter("InFileInfo", "StructProperty", info_size as i32)?;
        let field =
            |name, kind, size| reflection::struct_field_offset(info_struct, name, kind, size);

        let editor = class("BrickEditor")?;
        let controller = reflection::field_offset(editor, "PlayerController", "ObjectProperty", 8)?;
        let mode = reflection::field_offset(editor, "CurrentEditorMode", "ObjectProperty", 8)?;
        if mode.checked_sub(controller) != Some(MODE_AFTER_CONTROLLER) {
            return Err("ABrickEditor's layout changed".into());
        }
        if controller + FILE_INFO_AFTER_CONTROLLER + info_size > mode {
            return Err("FUGCFileInfo doesn't fit in ABrickEditor".into());
        }
        Ok(Self {
            ugc_type,
            info,
            import,
            succeeded,
            info_size,
            file_type_field: field("FileType", "EnumProperty", 1)?,
            ugc_type_field: field("UGCType", "EnumProperty", 1)?,
            local_id_field: field("LocalItemId", "StrProperty", size_of::<FString>() as i32)?,
            controller,
            editor_info: controller + FILE_INFO_AFTER_CONTROLLER,
            enter_editor,
        })
    }

    /// Imports the bricks of the saved vehicle whose folder in `SavedRemastered\Vehicles` is
    /// `local_id` into the vehicle open in `editor`. Returns once loaded, or refused: `Ok` doesn't
    /// tell which (see the module's doc).
    ///
    /// # Safety
    /// `editor` must be the live editor. Game thread only.
    pub unsafe fn import(&self, editor: *mut UObjectBase, local_id: &str) -> Result<(), String> {
        // SAFETY: per the contract; the field is an object pointer of editors.
        let controller = unsafe {
            editor
                .cast::<u8>()
                .add(self.controller)
                .cast::<*mut UObjectBase>()
                .read()
        };
        if controller.is_null() {
            return Err("the editor has no player controller".into());
        }
        let id = OwnedFString::new(local_id);
        let mut parameters = Parameters::new();
        let base = parameters.as_mut_ptr();
        // SAFETY: every write lies within the parameters (checked to fit in `find`); the file info
        // is a bitwise copy of the editor's live one (place checked in `find`), only read by the
        // game, with plain fields and a string of ours (alive past the call) put in. Nothing in the
        // copy is freed: ProcessEvent destroys no parameter.
        unsafe {
            base.add(self.ugc_type).write(VEHICLE);
            let info = base.add(self.info);
            let editor_info = editor.cast::<u8>().add(self.editor_info);
            core::ptr::copy_nonoverlapping(editor_info, info, self.info_size);
            info.add(self.file_type_field).write(SAVED);
            info.add(self.ugc_type_field).write(VEHICLE);
            core::ptr::copy_nonoverlapping(
                id.as_ptr().cast::<u8>(),
                info.add(self.local_id_field),
                size_of::<FString>(),
            );
            base.add(self.import).write(1);
            self.enter_editor.call(controller, &mut parameters);
        }
        drop(id);
        match self.succeeded {
            // SAFETY: the call wrote its bool there.
            Some(offset) if unsafe { parameters.as_mut_ptr().add(offset).read() } == 0 => {
                Err("the game didn't load it".into())
            }
            _ => Ok(()),
        }
    }
}
