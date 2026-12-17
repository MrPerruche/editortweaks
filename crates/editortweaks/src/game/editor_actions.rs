//! Running the editor's own actions as their keys do: the functions the game binds to its input
//! actions, `FBrActionResult UBaseEditorInputComponent::Action_...(const FBrActionParams& Params)`,
//! all reflected and called through `ProcessEvent`. With the parameters' `Mode` at `Test` they only
//! tell whether they would do something now, at `Real` they do it (`docs/re/editor-menu.md`, "Action
//! widgets and `ExecuteAction`").
//!
//! The result struct holds texts, which the call fills: they're released afterwards. It also holds
//! an icon (`IconTextureOverride`, a soft object pointer in game 1.11.8; BRMK's notes didn't say its
//! kind, and the first build refused it): zeroed it's a null pointer, and a path the call may put
//! there is freed afterwards. It's checked to hold nothing else that needs freeing, and the
//! parameters nothing that needs making.

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::fname::FName;
use brickrust::ue::uclass::UStruct;

use crate::game::input_help::ExecuteActionFn;
use crate::game::reflection::{self, Function, Parameters};
use crate::game::slider_text::FString;
use crate::game::text::Text;

/// Kinds of fields that zeroed memory makes valid and that need no freeing: plain values, and
/// object pointers (null), strong or weak.
const PLAIN_FIELDS: &[&str] = &[
    "EnumProperty",
    "ByteProperty",
    "BoolProperty",
    "FloatProperty",
    "IntProperty",
    "ObjectProperty",
    "WeakObjectProperty",
];

/// UE 4.27's `TSoftObjectPtr`: `FWeakObjectPtr` (8 bytes), `int32 TagAtLastTest` (and padding),
/// then the `FSoftObjectPath`: `FName AssetPathName` (8) and `FString SubPathString`, the only
/// part needing freeing. Zeroed, it's a null pointer with an empty path.
const SOFT_POINTER_SIZE: i32 = 40;
const SOFT_POINTER_STRING: usize = 24;

/// One of the editor's actions.
pub struct EditorAction {
    function: Function,
    /// Offsets of the `Params` parameter and of its `Mode`, and `EBrActionMode::Real` (`Test` is 0).
    params: usize,
    mode: usize,
    real: u8,
    /// Offset of the return value.
    result: usize,
    layout: ResultLayout,
    /// Offset of the editor's (`ABrickEditor`'s) `InputComponent`.
    input: usize,
}

/// An `FBrActionResult`, as far as it's read and freed.
struct ResultLayout {
    size: usize,
    /// Offset of `State`, and `EBrActionState::Enabled`.
    state: usize,
    enabled: u8,
    /// Offsets of its texts.
    texts: Vec<usize>,
    /// Offsets of the strings of its soft object pointers.
    strings: Vec<usize>,
}

// SAFETY: reflection records living as long as the game; only used on the game thread.
unsafe impl Send for EditorAction {}
unsafe impl Sync for EditorAction {}

impl EditorAction {
    /// The one whose function is called `name`. After engine init.
    pub fn find(name: &'static str) -> Result<Self, String> {
        let class = |name| reflection::find_class(name).ok_or(format!("class {name} not found"));
        let function = Function::find(class("BaseEditorInputComponent")?, name)?;
        let params_struct = plain_params()?;
        let layout = ResultLayout::find()?;
        // SAFETY: a live reflected struct.
        let params_size = unsafe { reflection::struct_size(params_struct) };
        let params = function.parameter("Params", "StructProperty", params_size as i32)?;
        let result = function.parameter("ReturnValue", "StructProperty", layout.size as i32)?;
        Ok(Self {
            params,
            mode: reflection::struct_field_offset(params_struct, "Mode", "EnumProperty", 1)?,
            real: byte("EBrActionMode", "EBrActionMode::Real")?,
            result,
            layout,
            input: reflection::field_offset(
                class("BrickEditor")?,
                "InputComponent",
                "ObjectProperty",
                8,
            )?,
            function,
        })
    }
}

impl ResultLayout {
    fn find() -> Result<Self, String> {
        let result_struct = script_struct("BrActionResult")?;
        // SAFETY: live reflected structs.
        let (texts, strings) = unsafe {
            check_plain(result_struct, &["TextProperty", "SoftObjectProperty"])?;
            let offsets = |kind| -> Vec<usize> {
                reflection::properties(result_struct)
                    .filter(|&field| reflection::is_kind(field, kind))
                    .map(|field| (*field).offset_internal as usize)
                    .collect()
            };
            for field in reflection::properties(result_struct) {
                if reflection::is_kind(field, "SoftObjectProperty")
                    && (*field).element_size != SOFT_POINTER_SIZE
                {
                    return Err(format!(
                        "BrActionResult: a soft object pointer of {} bytes",
                        (*field).element_size
                    ));
                }
            }
            let strings = offsets("SoftObjectProperty")
                .into_iter()
                .map(|offset| offset + SOFT_POINTER_STRING)
                .collect();
            (offsets("TextProperty"), strings)
        };
        Ok(Self {
            // SAFETY: a live reflected struct.
            size: unsafe { reflection::struct_size(result_struct) },
            state: reflection::struct_field_offset(result_struct, "State", "EnumProperty", 1)?,
            enabled: byte("EBrActionState", "EBrActionState::Enabled")?,
            texts,
            strings,
        })
    }

    /// Frees what the result at `result` holds. Its state, which stays there, is told: whether it
    /// was enabled, and as it is (`EBrActionState`).
    ///
    /// # Safety
    /// `result` must be a result a call of the game's made, or zeros, not used again but for this.
    /// Game thread only.
    unsafe fn finish(&self, result: *const u8) -> (bool, u8) {
        // SAFETY: per the contract, at reflected offsets.
        unsafe {
            for &text in &self.texts {
                result.add(text).cast::<Text>().read_unaligned().release();
            }
            for &string in &self.strings {
                result.add(string).cast::<FString>().read_unaligned().free();
            }
            let state = result.add(self.state).read();
            (state == self.enabled, state)
        }
    }
}

/// Asking an input component what one of its actions would do now, as the game's buttons do:
/// `ExecuteAction` in `Test` mode, which does nothing ([`crate::game::input_help::EXECUTE_ACTION`];
/// how that was checked: `docs/re/input-bindings.md`).
pub struct ActionTest {
    execute: ExecuteActionFn,
    params_size: usize,
    result: ResultLayout,
}

impl ActionTest {
    /// Memory for the parameters and the result, aligned for both.
    const ROOM: usize = 64;

    /// With `execute` the address of [`crate::game::input_help::EXECUTE_ACTION`]. After engine init.
    pub fn find(execute: *const u8) -> Result<Self, String> {
        let result = ResultLayout::find()?;
        // SAFETY: a live reflected struct.
        let params_size = unsafe { reflection::struct_size(plain_params()?) };
        let room = Self::ROOM * size_of::<u64>();
        if result.size > room || params_size > room {
            return Err("an action's parameters or result don't fit".into());
        }
        Ok(Self {
            // SAFETY: the start of ExecuteAction, whose signature `ExecuteActionFn` is.
            execute: unsafe { core::mem::transmute::<*const u8, ExecuteActionFn>(execute) },
            params_size,
            result,
        })
    }

    /// What `component` would do with the action `name` now: whether it's enabled, and its state
    /// (`EBrActionState`: 0 enabled, 1 disabled, 2 hidden or not bound there).
    ///
    /// # Safety
    /// `component` must be a live `UBaseInputComponent` and `name` a valid name, with no lock held
    /// that our hooks need. Game thread only.
    pub unsafe fn state(&self, component: *mut UObjectBase, name: FName) -> (bool, u8) {
        // Zeros: `Test` mode, no axis value, not the secondary action.
        let params = [0u64; Self::ROOM];
        let mut result = [0u64; Self::ROOM];
        debug_assert!(self.params_size <= size_of_val(&params));
        let result = result.as_mut_ptr().cast::<u8>();
        // SAFETY: per the contract; both have room for their structs (checked in `find`), and the
        // call constructs the result, finished after.
        unsafe {
            (self.execute)(component, result, &raw const name, params.as_ptr().cast());
            self.result.finish(result)
        }
    }
}

/// `FBrActionParams`, checked to hold nothing that needs making.
fn plain_params() -> Result<*const UStruct, String> {
    let params = script_struct("BrActionParams")?;
    // SAFETY: a live reflected struct.
    unsafe { check_plain(params, &[])? };
    Ok(params)
}

fn script_struct(name: &'static str) -> Result<*const UStruct, String> {
    reflection::find_object(name, "ScriptStruct")
        .map(|found| found.cast_const().cast::<UStruct>())
        .ok_or(format!("struct {name} not found"))
}

/// The value of `entry` of the byte enum `enumeration`.
fn byte(enumeration: &'static str, entry: &str) -> Result<u8, String> {
    reflection::enum_value(enumeration, entry)?
        .try_into()
        .map_err(|_| format!("{entry}: unexpected value"))
}

impl EditorAction {
    /// Runs it in `editor`. Whether it was enabled.
    ///
    /// # Safety
    /// `editor` must be the live editor, outside of its mode's functions, with no lock held that our
    /// hooks need. Game thread only.
    pub unsafe fn run(&self, editor: *mut UObjectBase) -> Result<bool, String> {
        // SAFETY: per the contract.
        unsafe { self.call(editor, self.real) }
    }

    /// Whether it's enabled now, as the game's buttons show it. Does nothing.
    ///
    /// # Safety
    /// `editor` must be the live editor. Game thread only.
    pub unsafe fn is_enabled(&self, editor: *mut UObjectBase) -> bool {
        /// `EBrActionMode::Test`.
        const TEST: u8 = 0;
        // SAFETY: per the contract.
        unsafe { self.call(editor, TEST) }.unwrap_or(false)
    }

    /// Calls it with `mode`. Whether it's enabled.
    ///
    /// # Safety
    /// As for [`Self::run`].
    unsafe fn call(&self, editor: *mut UObjectBase, mode: u8) -> Result<bool, String> {
        // SAFETY: per the contract; the field is an object pointer of editors.
        let input = unsafe {
            editor
                .cast::<u8>()
                .add(self.input)
                .cast::<*mut UObjectBase>()
                .read()
        };
        if input.is_null() {
            return Err("the editor has no input component".into());
        }
        let mut parameters = Parameters::new();
        // SAFETY: the parameters checked in `find`: zeroed, they're valid but for the mode set
        // here; the call fills the result's texts, released after (ProcessEvent destroys nothing).
        unsafe {
            reflection::put(&mut parameters, self.params + self.mode, mode);
            self.function.call(input, &mut parameters);
            let result = parameters.as_mut_ptr().add(self.result);
            Ok(self.layout.finish(result).0)
        }
    }
}

/// Checks that `ustruct` holds only fields of [`PLAIN_FIELDS`] or `also`.
///
/// # Safety
/// `ustruct` must be a live reflected struct.
unsafe fn check_plain(ustruct: *const UStruct, also: &[&'static str]) -> Result<(), String> {
    // SAFETY: per the contract.
    unsafe {
        for field in reflection::properties(ustruct) {
            let plain = PLAIN_FIELDS
                .iter()
                .chain(also)
                .any(|&kind| reflection::is_kind(field, kind));
            if !plain {
                let class = (*field).field.class_private;
                let kind = if class.is_null() {
                    "?".to_owned()
                } else {
                    reflection::name_text(&(*class).name)
                };
                return Err(format!(
                    "{} has a field of another kind now: {} ({kind})",
                    reflection::name_text(reflection::struct_name(ustruct)),
                    reflection::name_text(&(*field).field.name_private),
                ));
            }
        }
    }
    Ok(())
}

/// The actions moving bricks.
pub struct MoveActions {
    /// G. In the default mode, starts moving the selected bricks with the mouse; disabled with
    /// nothing selected. While they move with the mouse, lets go of it and shows the gizmo; after
    /// that, the mouse again (BRMK 0x222BB0, then `HandleStartMoveOrSetGizmoAxis` 0x23F010, which
    /// keeps the same move mode: `UBrickEditorMoveMode::SetGizmoAxis`).
    pub toggle: EditorAction,
    /// Enter: applies the move, or the pick, and goes back to the default mode
    /// (`ABrickEditor::OnPressedCommit`, BRMK 0x2218D0).
    pub commit: EditorAction,
}

/// After engine init.
pub fn moves() -> Result<MoveActions, String> {
    Ok(MoveActions {
        toggle: EditorAction::find("Action_MoveSelection")?,
        commit: EditorAction::find("Action_EditorCommit")?,
    })
}
