//! Saving the open vehicle as Ctrl+S does: the editor's action `SaveItem`
//! (`UBaseEditorInputComponent::Action_SaveItem`, BRMK 0x223950), run through
//! [`EditorAction`]. Found 2026-12-06 in BRMK 1.11.6, see `docs/re/brv-save-import.md`.
//!
//! - A vehicle saved before is written in place, synchronously (`Vehicle.brv` in its folder is
//!   complete when the call returns); with no unsaved changes nothing happens (the file is
//!   already the vehicle).
//! - A vehicle never saved (no local id, or the autosave's) opens the game's Save dialog, asking
//!   for a name: nothing is written until the player confirms there.

use brickrust::ue::coreuobject::UObjectBase;

use crate::game::editor_actions::EditorAction;

pub struct SaveAction(EditorAction);

impl SaveAction {
    /// After engine init.
    pub fn find() -> Result<Self, String> {
        EditorAction::find("Action_SaveItem").map(Self)
    }

    /// Saves the vehicle open in `editor` as Ctrl+S does. Whether the game's Save ran (it doesn't
    /// with no unsaved changes, or outside of the editor's normal mode).
    ///
    /// # Safety
    /// `editor` must be the live editor. Game thread only.
    pub unsafe fn save(&self, editor: *mut UObjectBase) -> Result<bool, String> {
        // SAFETY: per the contract.
        unsafe { self.0.run(editor) }
    }
}
