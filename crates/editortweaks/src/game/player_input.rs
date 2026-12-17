//! The keys bound to the game's input actions, as the game uses them: the local player's
//! `UBrickPlayerInput` (a `UPlayerInput`, `APlayerController::PlayerInput`). See
//! `docs/re/input-bindings.md`.
//!
//! Its action bindings are a `TArray<FInputActionKeyMapping>` (the action's name, the modifier keys
//! it needs, the key), not reflected: each input table row's default keys, or those the player
//! rebound it to (`game::input_table`). Its offset is read from
//! `UBrickPlayerInput::IsInputActionKeyPressed` ([`ACTION_KEY`]), which looks a key up in them;
//! the elements' layout comes from reflection (`FInputActionKeyMapping` is a reflected struct).
//!
//! Keys reach it through `UPlayerInput::InputKey` ([`INPUT_KEY`]), and [`ViewTargets`] tells what a
//! player looks through (the editor, while editing).

use core::ffi::c_void;

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::fname::FName;
use brickrust::ue::tarray::TArray;
use brickrust::ue::uclass::{UClass, UStruct};

use crate::framework::sig::{self, CodeShape, FunctionSig};
use crate::game::reflection::{self, BoolField};
use crate::game::world;
use crate::platform::memory;

/// `virtual bool UPlayerInput::InputKey(FKey Key, EInputEvent Event, float AmountDepressed, bool
/// bGamepad)` (engine; BRMK engine module 0x1758A30, game RVA 0x29C9DB0, slot +0x278 of
/// `UBrickPlayerInput`'s vtable, which keeps it): every key and mouse button the player's
/// controller gets (`APlayerController::InputKey`, from the game's viewport, not what menus take),
/// before the bindings see it. UE 4.27:
///
/// ```text
/// FKeyState& KeyState = KeyStateMap.FindOrAdd(Key);
/// switch (Event) {
/// case IE_Pressed: case IE_Repeat:  KeyState.RawValueAccumulator.X = AmountDepressed; ...
/// case IE_Released:                 KeyState.RawValueAccumulator.X = 0; ...
/// case IE_DoubleClick:              ...
/// }
/// ```
///
/// The bindings then read the key states each frame (`ProcessInputStack`), so a key renamed here
/// acts as the other key everywhere.
pub const INPUT_KEY: FunctionSig = FunctionSig {
    name: "UPlayerInput::InputKey",
    // The switch on the event (pressed, released, repeat, double click), then the double click's
    // value written to the key state (`RawValueAccumulator.X`, +0xC0).
    pattern: "83 ea 01 0f 84 ?? ?? ?? ?? 83 ea 01 0f 84 ?? ?? ?? ?? 83 fa 01 0f 85 ?? ?? ?? ?? f3 0f 11 ?? c0 00 00 00",
};

/// The key comes as a pointer to the caller's copy (an `FKey` by value), which the function
/// destroys when it's done (Microsoft's x64 convention).
pub type InputKeyFn = unsafe extern "C" fn(
    input: *mut UObjectBase,
    key: *mut Key,
    event: i32,
    amount: f32,
    gamepad: bool,
) -> bool;

/// `EInputEvent`: what happened to the key.
pub const PRESSED: i32 = 0;
pub const RELEASED: i32 = 1;
pub const REPEAT: i32 = 2;
pub const DOUBLE_CLICK: i32 = 3;

/// An `FKey` (UE 4.27, 0x18 bytes): its name, and its details (`TSharedPtr<FKeyDetails>`: the
/// details, then their reference controller), which the engine looks up from the name while null.
#[repr(C)]
pub struct Key {
    pub name: FName,
    details: *mut c_void,
    controller: *mut ReferenceController,
}

/// `SharedPointerInternals::FReferenceControllerBase`: its vtable, then the counts. `FKey`'s
/// pointer isn't thread safe (UE 4.27's default on Windows): plain counts.
#[repr(C)]
struct ReferenceController {
    vtable: *const c_void,
    shared: i32,
    weak: i32,
}

impl Key {
    /// Makes this key the one called `name`: its details are let go (the engine finds the new
    /// key's from its name when it needs them).
    ///
    /// # Safety
    /// `self` must be a live `FKey` of the game's. Game thread only (the counts aren't atomic).
    pub unsafe fn rename(&mut self, name: FName) {
        self.name = name;
        // SAFETY: per the contract; the controller is null or the details' live controller. The
        // engine's list of keys keeps its own reference to every key's details, so this one is
        // never the last: if it seems to be, it's kept (the details stay alive, unused).
        unsafe {
            if let Some(controller) = self.controller.as_mut()
                && controller.shared > 1
            {
                controller.shared -= 1;
            }
        }
        self.details = core::ptr::null_mut();
        self.controller = core::ptr::null_mut();
    }

    /// Lets go of its details, as its destructor would: for a key taken from `InputKey` instead of
    /// passed on (the function destroys the key it's given, so whoever takes it must).
    ///
    /// # Safety
    /// As [`Self::rename`].
    pub unsafe fn discard(&mut self) {
        // SAFETY: per the contract.
        unsafe { self.rename(self.name) };
    }
}

/// What players look through: `APlayerController::PlayerCameraManager`'s `ViewTarget.Target` (all
/// reflected). The editor makes itself its player's (`ABrickEditor::BecomeViewTarget`).
pub struct ViewTargets {
    /// `PlayerController`.
    controller: *const UStruct,
    /// Offset of `APlayerController::PlayerCameraManager`.
    camera_manager: usize,
    /// Offset of `ViewTarget.Target` in a camera manager.
    target: usize,
    /// `BrickEditor`.
    editor: *const UStruct,
}

// SAFETY: reflection records and offsets living as long as the game; only used on the game thread.
unsafe impl Send for ViewTargets {}
unsafe impl Sync for ViewTargets {}

pub fn view_targets() -> Result<ViewTargets, String> {
    let class = |name| reflection::find_class(name).ok_or(format!("class {name} not found"));
    let controller = class("PlayerController")?;
    let manager = class("PlayerCameraManager")?;
    // SAFETY: a live class; property records live as long as their class.
    let target = unsafe {
        let view_target = reflection::find_property(manager.cast(), "ViewTarget");
        if view_target.is_null() {
            return Err("PlayerCameraManager: field 'ViewTarget' not found".into());
        }
        let view = reflection::struct_type(view_target);
        if view.is_null() {
            return Err("PlayerCameraManager: 'ViewTarget' isn't a struct".into());
        }
        (*view_target).offset_internal as usize
            + reflection::struct_field_offset(view, "Target", "ObjectProperty", 8)?
    };
    Ok(ViewTargets {
        controller: controller.cast(),
        camera_manager: reflection::field_offset(
            controller,
            "PlayerCameraManager",
            "ObjectProperty",
            8,
        )?,
        target,
        editor: class("BrickEditor")?.cast(),
    })
}

impl ViewTargets {
    /// Whether the player whose input is `input` (a `UPlayerInput`, inside its player controller)
    /// looks through an editor: is editing.
    ///
    /// # Safety
    /// `input` must be a live player input. Game thread only.
    pub unsafe fn in_editor(&self, input: *const UObjectBase) -> bool {
        // SAFETY: per the contract; an object's outer is live or null, and each pointer read is a
        // reflected field of an object checked to have it (or null).
        unsafe {
            let controller = (*input).outer_private;
            if controller.is_null() || !is_a(controller, self.controller) {
                return false;
            }
            let read = |object: *const UObjectBase, offset: usize| {
                object
                    .cast::<u8>()
                    .add(offset)
                    .cast::<*const UObjectBase>()
                    .read()
            };
            let manager = read(controller, self.camera_manager);
            if manager.is_null() {
                return false;
            }
            let target = read(manager, self.target);
            !target.is_null() && is_a(target, self.editor)
        }
    }
}

/// Whether `object` is of `class` or a subclass.
///
/// # Safety
/// `object` must be a live object.
unsafe fn is_a(object: *const UObjectBase, class: *const UStruct) -> bool {
    // SAFETY: per the contract.
    unsafe { reflection::with_parents(reflection::class_of(object.cast())) }
        .any(|parent| parent == class)
}

/// `bool UBrickPlayerInput::IsInputActionKeyPressed(FName ActionName, const FKey& Key) const` (BRMK
/// 0x331B20, game RVA 0xE75440): whether `Key` is bound to the action, ignoring modifier keys.
///
/// ```text
/// for (const FInputActionKeyMapping& Mapping : ActionMappings)
///     if (Mapping.ActionName == ActionName && Mapping.Key.KeyName == Key.KeyName) return true;
/// return false;
/// ```
///
/// A leaf function, called by its reflected thunk (found through reflection).
pub const ACTION_KEY: CodeShape = CodeShape {
    name: "UBrickPlayerInput::IsInputActionKeyPressed",
    // The bindings' data pointer (offset at +3) and count (+10), elements 0x28 bytes apart.
    shape: "48 8b 81 ?? ?? ?? ?? 48 63 89 ?? ?? ?? ?? 4c 8d 0c 89 4e 8d 14 c8 49 3b c2",
};

/// Distance between bindings that [`ACTION_KEY`] steps by.
const BINDING_SIZE: usize = 0x28;

/// A key bound to an action, with the modifier keys it needs too (any others may be held).
#[derive(Clone, Copy, Debug)]
pub struct Chord {
    /// The key's name (`FKey::KeyName`, e.g. `LeftAlt`).
    pub key: FName,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// The Windows key.
    pub cmd: bool,
}

/// A key bound to one of the game's input actions or axes (see [`PlayerInputs::bindings`]).
pub struct Binding {
    /// The action's or axis' name: its input table row's.
    pub name: FName,
    /// Its key, with the modifier keys it needs (an axis needs none).
    pub chord: Chord,
    /// For an axis: what the key adds to it.
    pub scale: Option<f32>,
}

/// An action or axis an input component handles (see [`PlayerInputs::handled`]).
pub struct Handled {
    /// Its name: its input table row's.
    pub name: FName,
    /// Whether its keys are taken from the components after this one (`FInputBinding::bConsumeInput`,
    /// the row's), also while it does nothing.
    pub takes: bool,
}

/// What's read of `UInputComponent`, from its only reflected array, `CachedKeyToActionInfo`
/// (`TArray`); the rest is where UE 4.27 declares it (BRMK's editor build and the game agree:
/// `ProcessInputStack`, BRMK engine module 0x1767CE0, game RVA 0x29D24F0, reads all of it).
struct ComponentLayout {
    /// Offset of `CachedKeyToActionInfo`.
    cached: usize,
}

impl ComponentLayout {
    /// `AxisBindings` (`TArray<FInputAxisBinding>`) before it, and an element's size.
    const AXES_BEFORE: usize = 0x50;
    const AXIS_SIZE: usize = 0x38;
    /// `ActionBindings` (`TArray<TSharedPtr<FInputActionBinding>>`) right before it: an object and
    /// its reference controller each.
    const ACTIONS_BEFORE: usize = 0x10;
    const ACTION_SIZE: usize = 0x10;
    /// Both kinds of bindings start with `FInputBinding`, whose first bit is `bConsumeInput`, and
    /// have their name at the same place (after `bPaired` and `KeyEvent`, for actions).
    const NAME: usize = 4;
    /// `Priority` (`int32`) after it, then `bBlockInput`, the first bit of its byte (BRMK's
    /// `BuildInputStackForInputHelp`, 0x299ED0, reads it there too).
    const BLOCKS_AFTER: usize = 0x14;

    fn find() -> Result<Self, String> {
        let class =
            reflection::find_class("InputComponent").ok_or("class InputComponent not found")?;
        let cached =
            reflection::field_offset(class, "CachedKeyToActionInfo", "ArrayProperty", 0x10)?;
        if cached < Self::AXES_BEFORE {
            return Err("CachedKeyToActionInfo: unexpected offset".into());
        }
        Ok(Self { cached })
    }
}

/// How many bindings an array can have before it's taken for something else.
const MOST_BINDINGS: i32 = 4096;

/// Where the local player's bindings are (after engine init).
pub struct PlayerInputs {
    /// Offset of `UWorld::OwningGameInstance`.
    game_instance: usize,
    /// Offset of `UGameInstance::LocalPlayers`.
    local_players: usize,
    /// Offset of `UPlayer::PlayerController`.
    controller: usize,
    /// Offset of `APlayerController::PlayerInput`.
    input: usize,
    /// `BrickPlayerInput`.
    brick_input: *const UStruct,
    /// Offset of the action bindings in a `UBrickPlayerInput`.
    bindings: usize,
    binding: BindingLayout,
    /// What [`PlayerInputs::axes`], [`PlayerInputs::stack`] and [`PlayerInputs::handled`] read, or
    /// why it wasn't found.
    axis: Result<AxisLayout, String>,
    stack: Result<usize, String>,
    component: Result<ComponentLayout, String>,
}

// SAFETY: reflection records and offsets living as long as the game; only used on the game thread.
unsafe impl Send for PlayerInputs {}
unsafe impl Sync for PlayerInputs {}

/// Offsets in an `FInputActionKeyMapping`.
struct BindingLayout {
    /// `ActionName`.
    action: usize,
    /// `Key.KeyName`.
    key_name: usize,
    shift: BoolField,
    ctrl: BoolField,
    alt: BoolField,
    cmd: BoolField,
}

impl BindingLayout {
    /// The key of `binding` and the modifier keys it needs.
    ///
    /// # Safety
    /// `binding` must point to a live `FInputActionKeyMapping`.
    unsafe fn chord(&self, binding: *const u8) -> Chord {
        // SAFETY: per the contract, at reflected offsets.
        unsafe {
            Chord {
                key: binding.add(self.key_name).cast::<FName>().read_unaligned(),
                shift: self.shift.get(binding),
                ctrl: self.ctrl.get(binding),
                alt: self.alt.get(binding),
                cmd: self.cmd.get(binding),
            }
        }
    }
}

/// Offsets in an `FInputAxisKeyMapping`.
struct AxisLayout {
    /// `AxisName`.
    name: usize,
    /// `Scale`.
    scale: usize,
    /// `Key.KeyName`.
    key_name: usize,
}

impl AxisLayout {
    fn find() -> Result<Self, String> {
        let mapping = reflection::find_object("InputAxisKeyMapping", "ScriptStruct")
            .ok_or("struct InputAxisKeyMapping not found")?
            .cast_const()
            .cast::<UStruct>();
        // SAFETY: a live struct.
        if unsafe { reflection::struct_size(mapping) } != BINDING_SIZE {
            return Err("InputAxisKeyMapping: unexpected size".into());
        }
        let key = reflection::struct_field(mapping, "Key", "StructProperty", 0x18)?;
        // SAFETY: a live StructProperty record.
        let (key_offset, key_struct) = unsafe {
            (
                (*key).offset_internal as usize,
                reflection::struct_type(key),
            )
        };
        Ok(Self {
            name: reflection::struct_field_offset(mapping, "AxisName", "NameProperty", 8)?,
            scale: reflection::struct_field_offset(mapping, "Scale", "FloatProperty", 4)?,
            key_name: key_offset
                + reflection::struct_field_offset(key_struct, "KeyName", "NameProperty", 8)?,
        })
    }
}

/// The offset of `UBrickPlayerInput::LastInputStack` (`TArray<UInputComponent*>`): what
/// `ProcessInputStack` was last given (BRMK 0x33F630 copies it there, then calls the engine's).
fn stack_offset(brick_input: *const UClass) -> Result<usize, String> {
    let stack = reflection::field(brick_input, "LastInputStack", "ArrayProperty", 0x10)?;
    // SAFETY: a live ArrayProperty record, and its element's.
    unsafe {
        if !reflection::is_kind(reflection::array_inner(stack), "ObjectProperty") {
            return Err("LastInputStack: not an array of objects".into());
        }
        Ok((*stack).offset_internal as usize)
    }
}

pub fn find() -> Result<PlayerInputs, String> {
    let class = |name| reflection::find_class(name).ok_or(format!("class {name} not found"));
    let object = |class, name| reflection::field_offset(class, name, "ObjectProperty", 8);
    let brick_input = class("BrickPlayerInput")?;
    let bindings = bindings_offset(brick_input)?;

    let binding = reflection::find_object("InputActionKeyMapping", "ScriptStruct")
        .ok_or("struct InputActionKeyMapping not found")?
        .cast_const()
        .cast::<UStruct>();
    // SAFETY: a live struct.
    if unsafe { reflection::struct_size(binding) } != BINDING_SIZE {
        return Err("InputActionKeyMapping: unexpected size".into());
    }
    let key = reflection::struct_field(binding, "Key", "StructProperty", 0x18)?;
    // SAFETY: a live StructProperty record.
    let (key_offset, key_struct) = unsafe {
        (
            (*key).offset_internal as usize,
            reflection::struct_type(key),
        )
    };
    let key_name =
        key_offset + reflection::struct_field_offset(key_struct, "KeyName", "NameProperty", 8)?;
    // ACTION_KEY reads the key's name there.
    if key_name != 0x10 {
        return Err("InputActionKeyMapping: unexpected key offset".into());
    }
    let flag = |name| reflection::bool_field(binding, name);
    Ok(PlayerInputs {
        game_instance: object(class("World")?, "OwningGameInstance")?,
        local_players: reflection::field_offset(
            class("GameInstance")?,
            "LocalPlayers",
            "ArrayProperty",
            0x10,
        )?,
        controller: object(class("Player")?, "PlayerController")?,
        input: object(class("PlayerController")?, "PlayerInput")?,
        brick_input: brick_input.cast(),
        bindings,
        binding: BindingLayout {
            action: reflection::struct_field_offset(binding, "ActionName", "NameProperty", 8)?,
            key_name,
            shift: flag("bShift")?,
            ctrl: flag("bCtrl")?,
            alt: flag("bAlt")?,
            cmd: flag("bCmd")?,
        },
        axis: AxisLayout::find(),
        stack: stack_offset(brick_input),
        component: ComponentLayout::find(),
    })
}

/// The offset of the action bindings in a `UBrickPlayerInput`, read from [`ACTION_KEY`]: the
/// function its reflected thunk calls.
fn bindings_offset(brick_input: *const UClass) -> Result<usize, String> {
    let function = reflection::find_function(brick_input, "IsInputActionKeyPressed")?;
    let thunk = reflection::native_thunk(function)
        .map_err(|reason| format!("IsInputActionKeyPressed: {reason}"))?;
    let found = sig::direct_calls(thunk)
        .into_iter()
        .find(|&target| ACTION_KEY.matches(target))
        .ok_or(format!("{} not found", ACTION_KEY.name))?;
    // SAFETY: both offsets lie within the matched shape.
    let (data, count) = unsafe {
        (
            found.add(3).cast::<u32>().read_unaligned() as usize,
            found.add(10).cast::<u32>().read_unaligned() as usize,
        )
    };
    if count != data + 8 {
        return Err(format!("{}: unexpected offsets", ACTION_KEY.name));
    }
    Ok(data)
}

/// The elements, `size` bytes each, of what should be a `TArray` at `address`, if it looks like one.
///
/// # Safety
/// `address` must point to 0x10 readable bytes, aligned as an array, and the array must not change
/// while iterating.
unsafe fn array(address: *const u8, size: usize) -> Option<impl Iterator<Item = *const u8>> {
    // SAFETY: per the contract; any bytes are a valid pointer and numbers.
    let array = unsafe { &*address.cast::<TArray<u8>>() };
    let data = array.data.cast_const();
    let plausible = (0..=MOST_BINDINGS).contains(&array.num)
        && array.max >= array.num
        && (array.num == 0 || memory::is_readable(data, array.num as usize * size));
    plausible.then(|| (0..array.num as usize).map(move |index| data.wrapping_add(index * size)))
}

impl PlayerInputs {
    /// The local player's input (a `UBrickPlayerInput`), if there's one now (none before the first
    /// map, for instance).
    ///
    /// # Safety
    /// Game thread only.
    pub unsafe fn local(&self) -> Option<*mut UObjectBase> {
        // SAFETY: per the contract; each pointer is null or a live object of the class whose
        // reflected field is read (the world's game instance, its first local player, ...).
        unsafe {
            let field = |object: *mut UObjectBase, offset: usize| {
                (!object.is_null())
                    .then(|| {
                        object
                            .cast::<u8>()
                            .add(offset)
                            .cast::<*mut UObjectBase>()
                            .read()
                    })
                    .filter(|found| !found.is_null())
            };
            let game_instance = field(world::current(), self.game_instance)?;
            let players = &*game_instance
                .cast::<u8>()
                .add(self.local_players)
                .cast::<TArray<*mut UObjectBase>>();
            if players.num <= 0 || players.data.is_null() {
                return None;
            }
            let controller = field(players.data.read(), self.controller)?;
            let input = field(controller, self.input)?;
            reflection::with_parents(reflection::class_of(input.cast_const().cast()))
                .any(|class| class == self.brick_input)
                .then_some(input)
        }
    }

    /// Whether the components below `component` in the stack get no keys (a menu's, say).
    ///
    /// # Safety
    /// `component` must be a live `UInputComponent`. Game thread only.
    pub unsafe fn blocks(&self, component: *mut UObjectBase) -> bool {
        self.component.as_ref().is_ok_and(|layout| {
            let blocks = layout.cached + ComponentLayout::BLOCKS_AFTER;
            // SAFETY: per the contract; the byte lies within the component.
            unsafe { component.cast::<u8>().add(blocks).read() & 1 != 0 }
        })
    }

    /// The actions and axes `component` handles, each once.
    ///
    /// # Safety
    /// As for [`Self::blocks`].
    pub unsafe fn handled(&self, component: *mut UObjectBase) -> Result<Vec<Handled>, String> {
        let layout = self.component.as_ref().map_err(Clone::clone)?;
        let mut found: Vec<Handled> = Vec::new();
        // SAFETY: per the contract; both arrays lie within the component (the first one's offset is
        // checked in `find`), and what they point to is only read if that memory can be. Names are
        // only compared.
        unsafe {
            let mut add = |binding: *const u8| {
                let name = binding
                    .add(ComponentLayout::NAME)
                    .cast::<FName>()
                    .read_unaligned();
                let takes = binding.read() & 1 != 0;
                // One pressed and released has two.
                let known = found.iter_mut().find(|known| {
                    known.name.comparison_index == name.comparison_index
                        && known.name.number == name.number
                });
                match known {
                    Some(known) => known.takes |= takes,
                    None => found.push(Handled { name, takes }),
                }
            };
            let start = component.cast::<u8>().cast_const().add(layout.cached);
            let axes = array(
                start.sub(ComponentLayout::AXES_BEFORE),
                ComponentLayout::AXIS_SIZE,
            )
            .ok_or("AxisBindings: not an array")?;
            let actions = array(
                start.sub(ComponentLayout::ACTIONS_BEFORE),
                ComponentLayout::ACTION_SIZE,
            )
            .ok_or("ActionBindings: not an array")?;
            axes.for_each(&mut add);
            for action in actions {
                let binding = action.cast::<*const u8>().read();
                if !memory::is_readable(binding, ComponentLayout::NAME + size_of::<FName>()) {
                    return Err("ActionBindings: not bindings".into());
                }
                add(binding);
            }
        }
        Ok(found)
    }

    /// What gets `input`'s keys: its input components as of the last frame, the one getting them
    /// first last. Some may be null.
    ///
    /// # Safety
    /// As for [`Self::chords`].
    pub unsafe fn stack(&self, input: *mut UObjectBase) -> Result<Vec<*mut UObjectBase>, String> {
        let offset = *self.stack.as_ref().map_err(Clone::clone)?;
        // SAFETY: per the contract; a reflected array of object pointers.
        unsafe {
            let stack = &*input
                .cast::<u8>()
                .add(offset)
                .cast::<TArray<*mut UObjectBase>>();
            if stack.num <= 0 || stack.data.is_null() {
                return Ok(Vec::new());
            }
            Ok(core::slice::from_raw_parts(stack.data, stack.num as usize).to_vec())
        }
    }

    /// Every key bound to an action or an axis in `input`. The names of axes may be anything: only
    /// use those that are input table rows' (see [`Self::axes`]).
    ///
    /// # Safety
    /// As for [`Self::chords`].
    pub unsafe fn bindings(&self, input: *mut UObjectBase) -> Vec<Binding> {
        let mut found = Vec::new();
        // SAFETY: per the contract, as in `chords`.
        unsafe {
            let bindings = &*input.cast::<u8>().add(self.bindings).cast::<TArray<u8>>();
            if !bindings.data.is_null() {
                for index in 0..bindings.num.max(0) as usize {
                    let binding = bindings.data.add(index * BINDING_SIZE).cast_const();
                    found.push(Binding {
                        name: binding
                            .add(self.binding.action)
                            .cast::<FName>()
                            .read_unaligned(),
                        chord: self.binding.chord(binding),
                        scale: None,
                    });
                }
            }
            self.axes(input, &mut found);
        }
        found
    }

    /// Adds every key bound to an axis in `input` to `found`: a `TArray<FInputAxisKeyMapping>` right
    /// after the actions' bindings (`UPlayerInput::AxisMappings`, declared after `ActionMappings`),
    /// not reflected and not seen read by code, so checked to look like one.
    ///
    /// # Safety
    /// As for [`Self::chords`].
    unsafe fn axes(&self, input: *mut UObjectBase, found: &mut Vec<Binding>) {
        let Ok(layout) = &self.axis else { return };
        // SAFETY: per the contract; the array's fields lie within the input, and its elements are
        // only read if that memory can be.
        unsafe {
            let address = input
                .cast::<u8>()
                .add(self.bindings + size_of::<TArray<u8>>());
            let Some(axes) = array(address, BINDING_SIZE) else {
                return;
            };
            for axis in axes {
                found.push(Binding {
                    name: axis.add(layout.name).cast::<FName>().read_unaligned(),
                    chord: Chord {
                        key: axis.add(layout.key_name).cast::<FName>().read_unaligned(),
                        shift: false,
                        ctrl: false,
                        alt: false,
                        cmd: false,
                    },
                    scale: Some(axis.add(layout.scale).cast::<f32>().read_unaligned()),
                });
            }
        }
    }

    /// Calls `each` with every key bound to `action` in `input`.
    ///
    /// # Safety
    /// `input` must be a live `UBrickPlayerInput` (see [`Self::local`]). Game thread only.
    pub unsafe fn chords(
        &self,
        input: *mut UObjectBase,
        action: FName,
        mut each: impl FnMut(Chord),
    ) {
        // SAFETY: per the contract; the bindings are a TArray of `FInputActionKeyMapping`s at the
        // offset `UBrickPlayerInput` reads them from, laid out as reflected.
        unsafe {
            let bindings = &*input.cast::<u8>().add(self.bindings).cast::<TArray<u8>>();
            let Ok(count) = usize::try_from(bindings.num) else {
                return;
            };
            if bindings.data.is_null() {
                return;
            }
            let layout = &self.binding;
            for index in 0..count {
                let binding = bindings.data.add(index * BINDING_SIZE).cast_const();
                let name = binding.add(layout.action).cast::<FName>().read_unaligned();
                if name.comparison_index != action.comparison_index || name.number != action.number
                {
                    continue;
                }
                each(layout.chord(binding));
            }
        }
    }
}
