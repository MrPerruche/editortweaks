//! Finding classes, their fields and their functions by name through Unreal's reflection data.
//! Names survive game updates and offsets are read from the running game, so layout changes don't
//! matter. Only usable after engine init (see `Feature::on_engine_init`).

use core::cell::RefCell;
use core::ffi::c_void;
use core::marker::PhantomData;
use std::collections::HashMap;

use brickrust::ue::coreuobject::{
    EObjectFlags, FStaticConstructObjectParameters, GObjects, StaticConstructObject_Internal,
    UObjectBase, UObjectVTable,
};
use brickrust::ue::fframe::FFrame;
use brickrust::ue::fname::FName;
use brickrust::ue::fproperty::FProperty;
use brickrust::ue::tarray::TArray;
use brickrust::ue::uclass::{UClass, UFunction, UStruct};

use crate::framework::{sig, timings};
use crate::game::weak_object::WeakObject;

/// `FProperty::PropertyFlags` bit of a function's return value (`CPF_ReturnParm`).
pub const RETURN_PARAMETER: u64 = 0x400;

/// Whether `name` is `text`, ignoring ASCII case like Unreal's name comparisons. The engine stores
/// each name once, in the case it was first made with: the game's parameters `InString` are named
/// "inString", which some other code made first.
///
/// # Safety
/// `name` must be a valid name (of the live name pool).
pub unsafe fn name_is(name: &FName, text: &str) -> bool {
    // SAFETY: per the contract; an entry holds `len` characters, of one or two bytes.
    unsafe {
        let (chars, len, wide) = name.as_sptr2();
        let len = usize::from(len);
        if len != text.len() {
            return false;
        }
        if wide {
            core::slice::from_raw_parts(chars.cast::<u16>(), len)
                .iter()
                .zip(text.bytes())
                .all(|(&char, byte)| {
                    u8::try_from(char).is_ok_and(|c| c.eq_ignore_ascii_case(&byte))
                })
        } else {
            core::slice::from_raw_parts(chars, len).eq_ignore_ascii_case(text.as_bytes())
        }
    }
}

/// The text of `name`, without its number (`_1`, ...).
///
/// # Safety
/// `name` must be a valid name (of the live name pool).
pub unsafe fn name_text(name: &FName) -> String {
    // SAFETY: per the contract; an entry holds `len` characters, of one or two bytes.
    unsafe {
        let (chars, len, wide) = name.as_sptr2();
        let len = usize::from(len);
        if wide {
            String::from_utf16_lossy(core::slice::from_raw_parts(chars.cast::<u16>(), len))
        } else {
            // Narrow names are Latin-1.
            core::slice::from_raw_parts(chars, len)
                .iter()
                .map(|&byte| char::from(byte))
                .collect()
        }
    }
}

/// The native class called `name`, without its `U`/`A` prefix (e.g. `"BrickSliderWidget"`).
/// See [`find_object`].
pub fn find_class(name: &'static str) -> Option<*const UClass> {
    find_object(name, "Class").map(|object| object as *const UClass)
}

thread_local! {
    /// What [`find_object`] found, by name and class (not what it didn't: it may load later).
    static FOUND: RefCell<HashMap<(&'static str, &'static str), WeakObject>> =
        RefCell::new(HashMap::new());
}

/// The first live object called `name` whose class is called `class` (e.g. an enum: `"Enum"`; a
/// class's default object: `"Default__KismetStringLibrary"`, `"KismetStringLibrary"`). The first
/// call walks every live object (milliseconds with a big vehicle in the editor); later ones find
/// the same object again at once while it lives, so features may look things up when needed.
pub fn find_object(name: &'static str, class: &'static str) -> Option<*mut UObjectBase> {
    let _span = timings::span("reflection::find_object");
    // SAFETY: runs on the game thread after engine init; GObjects slots hold live objects or null,
    // and every object has a valid class pointer.
    unsafe {
        // Walks the name pool, the first time for each name.
        let wanted = {
            let _span = timings::span("brickrust::FName::search_str");
            FName::search_str(name)
        };
        if wanted.is_none() {
            return None;
        }
        let is_wanted = |object: *mut UObjectBase| {
            !object.is_null()
                && (*object).name_private.comparison_index == wanted.comparison_index
                && (*object).name_private.number == wanted.number
                && !(*object).class_private.is_null()
                && name_is(
                    &(*(*object).class_private)
                        .ustruct
                        .ufield
                        .uobject
                        .name_private,
                    class,
                )
        };
        let found =
            FOUND.with_borrow(|found| found.get(&(name, class)).and_then(WeakObject::get_live));
        // Checked again: a new object may have taken the slot and the address of a destroyed one.
        if let Some(object) = found
            && is_wanted(object)
        {
            return Some(object);
        }
        let object = GObjects()
            .iter()
            .find(|&object| is_wanted(object.cast()))?
            .cast();
        FOUND.with_borrow_mut(|found| found.insert((name, class), WeakObject::new(object)));
        Some(object)
    }
}

/// The reflected field `field` of `class` (including inherited ones), checking that its property
/// type is `kind` (e.g. `"FloatProperty"`) and that it's `size` bytes (e.g. 12 for an `FVector`).
pub fn field(
    class: *const UClass,
    field: &'static str,
    kind: &'static str,
    size: i32,
) -> Result<*const FProperty, String> {
    // SAFETY: `class` comes from `find_class`.
    struct_field(unsafe { &(*class).ustruct }, field, kind, size)
}

/// Byte offset of the reflected field `field` in instances of `class`; see [`field`].
pub fn field_offset(
    class: *const UClass,
    name: &'static str,
    kind: &'static str,
    size: i32,
) -> Result<usize, String> {
    // SAFETY: `field` only returns live property records.
    field(class, name, kind, size).map(|property| unsafe { (*property).offset_internal as usize })
}

/// [`field`] for a struct (or class) found through reflection, e.g. a `StructProperty`'s
/// [`struct_type`].
pub fn struct_field(
    ustruct: *const UStruct,
    field: &'static str,
    kind: &'static str,
    size: i32,
) -> Result<*const FProperty, String> {
    // SAFETY: `ustruct` comes from reflection; property records live as long as their struct.
    unsafe {
        let property = find_property(ustruct, field);
        if property.is_null() {
            return Err(format!("field '{field}' not found"));
        }
        if !is_kind(property, kind) {
            return Err(format!("field '{field}' isn't a {kind}"));
        }
        if (*property).element_size != size {
            return Err(format!(
                "field '{field}' is {} bytes, expected {size}",
                (*property).element_size
            ));
        }
        Ok(property)
    }
}

/// Byte offset of the reflected field `field` in `ustruct`; see [`struct_field`].
pub fn struct_field_offset(
    ustruct: *const UStruct,
    name: &'static str,
    kind: &'static str,
    size: i32,
) -> Result<usize, String> {
    // SAFETY: `struct_field` only returns live property records.
    struct_field(ustruct, name, kind, size)
        .map(|property| unsafe { (*property).offset_internal as usize })
}

/// The property called `name` in `ustruct` or its parents, or null.
///
/// # Safety
/// `ustruct` must be a live, linked class or struct.
pub unsafe fn find_property(ustruct: *const UStruct, name: &'static str) -> *const FProperty {
    // SAFETY: per the contract.
    unsafe { properties(ustruct) }
        // SAFETY: `properties` only yields live property records.
        .find(|&property| unsafe { name_is(&(*property).field.name_private, name) })
        .unwrap_or(core::ptr::null())
}

/// Every property of `ustruct` and its parents; for a function, its parameters in order.
///
/// # Safety
/// `ustruct` must be a live, linked class, struct or function, and stay alive while iterating.
pub unsafe fn properties(ustruct: *const UStruct) -> impl Iterator<Item = *const FProperty> {
    // SAFETY: per the contract; `property_link` chains every property of the struct and its
    // parents.
    let first = unsafe { (*ustruct).property_link };
    core::iter::successors((!first.is_null()).then_some(first), |&property| {
        // SAFETY: as above.
        let next = unsafe { (*property).property_link_next }.cast_const();
        (!next.is_null()).then_some(next)
    })
}

/// Whether the property's type is `kind` (e.g. `"FloatProperty"`).
///
/// # Safety
/// `property` must be a live property record.
pub unsafe fn is_kind(property: *const FProperty, kind: &'static str) -> bool {
    // SAFETY: per the contract; a property's class record lives as long as the program.
    unsafe {
        let class = (*property).field.class_private;
        !class.is_null() && name_is(&(*class).name, kind)
    }
}

/// The struct a `StructProperty` holds (e.g. `Vector`), or null for other property types.
///
/// # Safety
/// `property` must be a live property record.
pub unsafe fn struct_type(property: *const FProperty) -> *const UStruct {
    // UE 4.27: `FStructProperty` adds `UScriptStruct* Struct` right after the `FProperty` fields.
    const _: () = assert!(size_of::<FProperty>() == 0x78);
    // SAFETY: per the contract; a StructProperty record has the struct pointer at that place.
    unsafe {
        if !is_kind(property, "StructProperty") {
            return core::ptr::null();
        }
        *property.add(1).cast::<*const UStruct>()
    }
}

/// The property of an `ArrayProperty`'s elements, or null for other property types.
///
/// # Safety
/// `property` must be a live property record.
pub unsafe fn array_inner(property: *const FProperty) -> *const FProperty {
    // SAFETY: per the contract; UE 4.27's `FArrayProperty` adds `FProperty* Inner` right after the
    // `FProperty` fields, like `FStructProperty` its struct (see `struct_type`).
    unsafe {
        if !is_kind(property, "ArrayProperty") {
            return core::ptr::null();
        }
        *property.add(1).cast::<*const FProperty>()
    }
}

/// The size of one `ustruct` (as `UStruct::GetStructureSize`): its properties' size rounded up to
/// its alignment, also the distance between array elements.
///
/// # Safety
/// `ustruct` must be a live, linked struct.
pub unsafe fn struct_size(ustruct: *const UStruct) -> usize {
    // SAFETY: per the contract.
    let (size, alignment) = unsafe { ((*ustruct).properties_size, (*ustruct).min_alignment) };
    (size as usize).next_multiple_of(usize::try_from(alignment).unwrap_or(1).max(1))
}

/// A reflected `bool` field (`BoolProperty`): a C++ `bool`, or one bit of a bitfield like
/// `uint8 bShift : 1`.
#[derive(Clone, Copy, Debug)]
pub struct BoolField {
    /// Offset of the byte holding it.
    offset: usize,
    /// The bits set for `true` (`ByteMask`).
    set: u8,
    /// The bits it covers (`FieldMask`).
    covered: u8,
}

/// The `BoolProperty` `name` of `ustruct`; see [`struct_field`].
pub fn bool_field(ustruct: *const UStruct, name: &'static str) -> Result<BoolField, String> {
    let property = struct_field(ustruct, name, "BoolProperty", 1)?;
    // SAFETY: a live property record.
    unsafe { BoolField::of(property) }
        .ok_or_else(|| format!("field '{name}': unexpected bool layout"))
}

impl BoolField {
    /// The field `property` describes, if it's a `BoolProperty` of the expected layout.
    ///
    /// # Safety
    /// `property` must be a live property record.
    pub unsafe fn of(property: *const FProperty) -> Option<Self> {
        // SAFETY: per the contract, and a BoolProperty record: UE 4.27's `FBoolProperty` adds
        // `FieldSize`, `ByteOffset`, `ByteMask` and `FieldMask` (a byte each) right after the
        // `FProperty` fields.
        let ([_, byte_offset, set, covered], offset) = unsafe {
            if !is_kind(property, "BoolProperty") {
                return None;
            }
            (
                property.add(1).cast::<[u8; 4]>().read(),
                (*property).offset_internal,
            )
        };
        (set != 0 && covered != 0).then(|| BoolField {
            offset: offset as usize + usize::from(byte_offset),
            set,
            covered,
        })
    }

    /// The same field in a struct `by` bytes into another (where the struct is a field).
    pub fn shifted(self, by: usize) -> Self {
        Self {
            offset: self.offset + by,
            ..self
        }
    }

    /// The field's value in the struct at `base`.
    ///
    /// # Safety
    /// `base` must point to a live instance of the field's struct.
    pub unsafe fn get(&self, base: *const u8) -> bool {
        // SAFETY: per the contract; the byte lies within the struct.
        unsafe { base.add(self.offset).read() & self.covered != 0 }
    }

    /// Sets the field in the struct at `base`, keeping the bitfield's other bits, like
    /// `FBoolProperty::SetPropertyValue`.
    ///
    /// # Safety
    /// `base` must point to a live instance of the field's struct.
    pub unsafe fn set(&self, base: *mut u8, value: bool) {
        // SAFETY: per the contract; the byte lies within the struct.
        unsafe {
            let byte = base.add(self.offset);
            let bits = if value { self.set } else { 0 };
            byte.write((byte.read() & !self.covered) | bits);
        }
    }
}

/// One entry of `UEnum::Names` (`TPair<FName, int64>`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct EnumEntry {
    pub name: FName,
    pub value: i64,
}

/// Offset of `UEnum::Names` (a `TArray<TPair<FName, int64>>`) in UE 4.27 shipping builds: after
/// `UField` (0x30 bytes) and `CppType` (an `FString`). The game's `CycleViewMode` (0xCD48B0) reads
/// it there.
pub const ENUM_NAMES: usize = 0x40;

/// The value of the entry `entry` (its full name, e.g. `"EInputRowType::PressReleaseAction"`) of
/// the reflected enum `name`.
pub fn enum_value(name: &'static str, entry: &str) -> Result<i64, String> {
    let found = find_object(name, "Enum").ok_or(format!("enum {name} not found"))?;
    // SAFETY: a live UEnum (checked by class name), whose entries are live names; read only.
    unsafe {
        let names = &*found
            .cast::<u8>()
            .add(ENUM_NAMES)
            .cast::<TArray<EnumEntry>>();
        let count = usize::try_from(names.num)
            .ok()
            .filter(|&count| count <= 1024 && (count == 0 || !names.data.is_null()))
            .ok_or(format!("{name}: unexpected entries"))?;
        core::slice::from_raw_parts(names.data, count)
            .iter()
            .find(|found| name_is(&found.name, entry))
            .map(|found| found.value)
            .ok_or(format!("{name}: no entry {entry}"))
    }
}

/// A new object of `class` called `name` inside `outer` (`StaticConstructObject_Internal`, what
/// `NewObject` calls), with `flags` (`EObjectFlags`); null if the engine made none.
///
/// # Safety
/// `class` must be a live class that can be instantiated, `outer` a live object, and `name` unused
/// inside `outer`. Game thread only.
pub unsafe fn new_object(
    class: *const UClass,
    outer: *mut UObjectBase,
    name: FName,
    flags: EObjectFlags,
) -> *mut UObjectBase {
    let mut parameters = FStaticConstructObjectParameters {
        class,
        outer,
        name,
        set_flags: flags,
        internal_flags: 0,
        copy_transients: false,
        archetype: false,
        template: core::ptr::null(),
        instance_graph: core::ptr::null(),
        external_package: core::ptr::null(),
    };
    // SAFETY: per the contract; the loader resolved the lookup at start (brickrust's own hooks
    // depend on it), and it's read by value, without a reference to the `static mut`.
    unsafe {
        let construct = StaticConstructObject_Internal.typed;
        construct(&mut parameters)
    }
}

/// The class or struct that declares `property`, or null if the property is part of another field
/// (e.g. the elements of an array).
///
/// # Safety
/// `property` must be a live property record.
pub unsafe fn declaring_struct(property: *const FProperty) -> *const UStruct {
    // SAFETY: per the contract. A property declared by a class or struct is owned by that object.
    unsafe { (*property).field.owner.as_uobject().cast::<UStruct>() }
}

/// Whether `ustruct` is a class (its instances are objects) rather than a plain struct.
///
/// # Safety
/// `ustruct` must be a live class or struct.
pub unsafe fn is_class(ustruct: *const UStruct) -> bool {
    // SAFETY: per the contract; every object has a class, here `Class`, `ScriptStruct` or one of
    // their subclasses (e.g. `BlueprintGeneratedClass`).
    unsafe {
        let meta = (*ustruct).ufield.uobject.class_private;
        !meta.is_null() && (*meta).ustruct.InheritsFrom_str("Class")
    }
}

/// `EClassFlags::CLASS_Native`: a C++ class.
const CLASS_NATIVE: u32 = 0x80;

/// Whether `ustruct` is a C++ class, not one a Blueprint made (nor a plain struct).
///
/// # Safety
/// `ustruct` must be a live class or struct.
pub unsafe fn is_native_class(ustruct: *const UStruct) -> bool {
    // SAFETY: per the contract; a class record starts with its `UStruct`.
    unsafe { is_class(ustruct) && (*ustruct.cast::<UClass>()).ClassFlags & CLASS_NATIVE != 0 }
}

/// The class of a live object.
///
/// # Safety
/// `object` must be a live object.
pub unsafe fn class_of(object: *const c_void) -> *const UStruct {
    // SAFETY: per the contract.
    unsafe {
        (*object.cast::<UObjectBase>())
            .class_private
            .cast::<UStruct>()
    }
}

/// Whether the live object `object` is of `class` or a subclass of it.
///
/// # Safety
/// `object` must be a live object.
pub unsafe fn is_a(object: *const UObjectBase, class: *const UStruct) -> bool {
    // SAFETY: per the contract.
    unsafe { with_parents(class_of(object.cast())) }.any(|parent| parent == class)
}

/// The default object of `class` (its CDO), if it has one of its own.
///
/// # Safety
/// `class` must be a live class.
pub unsafe fn default_object(class: *const UClass) -> Option<*mut UObjectBase> {
    // SAFETY: per the contract; the default object is null or a live object.
    unsafe {
        let defaults = (*class).ClassDefaultObject;
        (!defaults.is_null() && class_of(defaults.cast()) == class.cast()).then_some(defaults)
    }
}

/// The name of a class or struct, e.g. `ScalableBrick`.
///
/// # Safety
/// `ustruct` must be a live class or struct.
pub unsafe fn struct_name<'a>(ustruct: *const UStruct) -> &'a FName {
    // SAFETY: per the contract.
    unsafe { &(*ustruct).ufield.uobject.name_private }
}

/// `ustruct` followed by its parents.
///
/// # Safety
/// `ustruct` must be null or a live class or struct, and stay alive while iterating.
pub unsafe fn with_parents(ustruct: *const UStruct) -> impl Iterator<Item = *const UStruct> {
    let first = (!ustruct.is_null()).then_some(ustruct);
    core::iter::successors(first, |&current| {
        // SAFETY: per the contract; a parent is live as long as its children.
        let parent = unsafe { (*current).super_struct };
        (!parent.is_null()).then_some(parent)
    })
}

/// `FImplementedInterface`: an interface a class implements, and where its objects keep the
/// interface's vtable pointer.
#[repr(C)]
struct ImplementedInterface {
    class: *const UStruct,
    pointer_offset: i32,
    implemented_by_k2: bool,
}

/// Offset of `UClass::Interfaces` (a `TArray<FImplementedInterface>`) in UE 4.27 shipping builds:
/// after the class default object (0x118, see brickrust's `UClass`), the sparse class data, the
/// function maps (`FuncMap`, `SuperFuncMap`, 0x50 bytes each) and their lock.
const CLASS_INTERFACES: usize = 0x1D8;

/// The most interfaces a class plausibly lists itself, to tell a misplaced array.
const MAX_INTERFACES: usize = 64;

/// Where objects of `class` keep the C++ interface `interface` (e.g. `"BrickPropertyInterface"`):
/// its offset in them, as `UObject::GetInterfaceAddress` finds it (each class lists the interfaces
/// it adds; parents are searched too).
///
/// # Safety
/// `class` must be a live class.
pub unsafe fn interface_offset(class: *const UStruct, interface: &str) -> Option<usize> {
    // SAFETY: per the contract; the arrays are checked to look like `TArray`s of interfaces
    // before their entries are read, and each entry's class is a live class.
    unsafe {
        // The class's fields up to its default object are where brickrust expects them, so the
        // ones after them (the interfaces) are where this expects them.
        default_object(class.cast())?;
        // An interface's vtable pointer lies within the object.
        let object_size = usize::try_from((*class).properties_size).ok()?;
        for class in with_parents(class) {
            let array = &*class
                .cast::<u8>()
                .add(CLASS_INTERFACES)
                .cast::<TArray<ImplementedInterface>>();
            let count = usize::try_from(array.num).ok()?;
            if count > MAX_INTERFACES || array.num > array.max {
                return None;
            }
            if count == 0 {
                continue;
            }
            if array.data.is_null() || !array.data.is_aligned() {
                return None;
            }
            for entry in core::slice::from_raw_parts(array.data, count) {
                if entry.class.is_null() || !is_class(entry.class) {
                    return None;
                }
                if name_is(struct_name(entry.class), interface) {
                    return usize::try_from(entry.pointer_offset)
                        .ok()
                        .filter(|offset| offset + size_of::<usize>() <= object_size);
                }
            }
        }
        None
    }
}

/// The reflected function (`UFUNCTION`) `name` of `class` or its parents.
pub fn find_function(class: *const UClass, name: &'static str) -> Result<*const UFunction, String> {
    // SAFETY: `class` comes from `find_class`; the lookup only reads the class's function map.
    let function = unsafe { (*class).FindFunctionByName(name, true) };
    if function.is_null() {
        return Err(format!("function '{name}' not found"));
    }
    Ok(function)
}

/// The names of every reflected function of `class` and its parents (one overridden comes more than
/// once).
///
/// # Safety
/// `class` must be a live, linked class, and stay alive while iterating.
pub unsafe fn function_names(class: *const UStruct) -> impl Iterator<Item = FName> {
    // SAFETY: per the contract; a class's `children` chain its functions, live as long as it is.
    unsafe { with_parents(class) }.flat_map(|class| {
        // SAFETY: as above.
        let first = unsafe { (*class).children };
        core::iter::successors((!first.is_null()).then_some(first), |&function| {
            // SAFETY: as above.
            let next = unsafe { (*function).next };
            (!next.is_null()).then_some(next)
        })
        // SAFETY: as above.
        .map(|function| unsafe { (*function).uobject.name_private })
    })
}

/// What the engine calls for a reflected C++ function (its "exec" thunk): reads the parameters from
/// `stack` and calls the C++ function. `result` receives the return value, if any.
pub type NativeThunk =
    unsafe extern "C" fn(context: *mut c_void, stack: *mut c_void, result: *mut c_void);

/// `UFunction` fields brickrust doesn't declare: their offsets in UE 4.27 shipping builds, right
/// after `UStruct` (0xB0 bytes). Editor builds (BRMK) differ.
const FUNCTION_FLAGS: usize = 0xB0;
/// `ParmsSize` (`uint16`): the bytes of its parameters, which `ProcessEvent` copies in and out. A
/// Blueprint function's `PropertiesSize` also counts its local variables.
const FUNCTION_PARMS_SIZE: usize = 0xB6;
const FUNCTION_THUNK: usize = 0xD8;
/// `EFunctionFlags::FUNC_Native`: implemented in C++.
const FUNC_NATIVE: u32 = 0x400;

/// The exec thunk of a reflected C++ function, checked to be the start of a game function. Hooking
/// it intercepts every call made through reflection: Blueprints, dynamic delegates (e.g. bound
/// widget events) and `ProcessEvent`.
pub fn native_thunk(function: *const UFunction) -> Result<*const u8, String> {
    let thunk = native_code(function)?;
    if !sig::is_function_start(thunk) {
        return Err(format!("its code pointer {thunk:p} isn't a game function"));
    }
    Ok(thunk)
}

/// The exec thunk of a reflected C++ function, checked to be game code but maybe a leaf function
/// (no stack frame, so no unwind entry): small thunks only finish reading the parameters and jump
/// to the C++ function. Check it with a [`sig::CodeShape`] before reading it.
fn native_code(function: *const UFunction) -> Result<*const u8, String> {
    // SAFETY: `function` comes from `find_function`; both fields lie within a UFunction.
    let (flags, thunk) = unsafe {
        let base = function.cast::<u8>();
        (
            base.add(FUNCTION_FLAGS).cast::<u32>().read(),
            base.add(FUNCTION_THUNK).cast::<*const u8>().read(),
        )
    };
    if flags & FUNC_NATIVE == 0 {
        return Err("not a C++ function".into());
    }
    if !sig::is_code(thunk) {
        return Err(format!("its code pointer {thunk:p} isn't game code"));
    }
    Ok(thunk)
}

/// The exec thunk of a reflected C++ function without parameters: it finishes reading them (steps
/// past the script's end marker), then jumps to the C++ function. E.g.
/// `UMenuButtonWidget::execOnClicked` (game 0xFE6430, to 0xEE7120).
const PARAMETERLESS_THUNK: sig::CodeShape = sig::CodeShape {
    name: "exec thunk without parameters",
    shape: "48 8b 42 20 45 33 c0 48 85 c0 41 0f 95 c0 4c 03 c0 4c 89 42 20 e9 ?? ?? ?? ??",
};
/// Where the `jmp` (E9, then its distance) starts in [`PARAMETERLESS_THUNK`].
const PARAMETERLESS_JUMP: usize = 0x15;

/// The same for a `BlueprintNativeEvent` (C++ that Blueprints may override): the thunk jumps
/// through the object's virtual table to `<name>_Implementation`, whose slot's offset is the last
/// 4 bytes. E.g. `UMenuSettingsPageWidget::execAddProperties` (game 0xFCD790, slot +0x488).
const PARAMETERLESS_VIRTUAL_THUNK: sig::CodeShape = sig::CodeShape {
    name: "exec thunk without parameters of a virtual function",
    shape: "48 8b 42 20 45 33 c0 48 85 c0 41 0f 95 c0 4c 03 c0 4c 89 42 20 48 8b 01 48 ff a0 ?? ?? ?? ??",
};
/// Where the slot's offset is in [`PARAMETERLESS_VIRTUAL_THUNK`].
const PARAMETERLESS_VIRTUAL_SLOT: usize = 0x1B;

/// The C++ function behind `function`, a reflected function without parameters (see
/// [`PARAMETERLESS_THUNK`]). Hooking it intercepts the reflected calls and the C++ ones.
pub fn parameterless_native(function: *const UFunction) -> Result<*const u8, String> {
    let thunk = native_code(function)?;
    if !PARAMETERLESS_THUNK.matches(thunk) {
        return Err(format!("its thunk isn't an {}", PARAMETERLESS_THUNK.name));
    }
    // SAFETY: the shape checked covers the jump's 5 bytes.
    let (opcode, distance) = unsafe {
        (
            thunk.add(PARAMETERLESS_JUMP).read(),
            thunk
                .add(PARAMETERLESS_JUMP + 1)
                .cast::<i32>()
                .read_unaligned(),
        )
    };
    if opcode != 0xE9 {
        return Err(format!("its thunk has no jump at +{PARAMETERLESS_JUMP:#X}"));
    }
    // The distance counts from the jump's end.
    let target = thunk
        .wrapping_add(PARAMETERLESS_JUMP + 5)
        .wrapping_offset(distance as isize);
    if !sig::is_function_start(target) {
        return Err(format!("its thunk jumps to {target:p}, not a function"));
    }
    Ok(target)
}

/// The C++ implementation of `function`, a `BlueprintNativeEvent` without parameters of `class` (see
/// [`PARAMETERLESS_VIRTUAL_THUNK`]), as `class`'s own objects have it: the slot of its default
/// object's virtual table. Blueprint classes keep their C++ parent's table.
pub fn parameterless_virtual(
    class: *const UClass,
    function: *const UFunction,
) -> Result<*const u8, String> {
    let thunk = native_code(function)?;
    if !PARAMETERLESS_VIRTUAL_THUNK.matches(thunk) {
        return Err(format!(
            "its thunk isn't an {}",
            PARAMETERLESS_VIRTUAL_THUNK.name
        ));
    }
    // SAFETY: the shape checked covers the slot's offset; a default object's first field is its
    // table, which has that slot (the thunk calls it on every object of the class).
    unsafe {
        let offset = thunk
            .add(PARAMETERLESS_VIRTUAL_SLOT)
            .cast::<u32>()
            .read_unaligned() as usize;
        let defaults = default_object(class).ok_or("its class has no default object")?;
        let table = (*defaults).vtable.cast::<*const u8>();
        let implementation = table.add(offset / size_of::<*const u8>()).read();
        if !sig::is_function_start(implementation) {
            return Err(format!(
                "its implementation at {implementation:p} isn't a function"
            ));
        }
        Ok(implementation)
    }
}

/// The offset of the parameter `name` of `function` (called `function_name` in errors), checked to
/// be a `kind` property of `size` bytes; see [`struct_field`].
pub fn parameter_offset(
    function: *const UFunction,
    function_name: &str,
    name: &'static str,
    kind: &'static str,
    size: i32,
) -> Result<usize, String> {
    struct_field_offset(function.cast(), name, kind, size)
        .map_err(|reason| format!("{function_name}: {reason}"))
}

/// A buffer for the parameters of a reflected call (see [`call`]), zeroed and aligned for vectors.
#[repr(C, align(16))]
pub struct Parameters([u8; Parameters::SIZE]);

impl Parameters {
    /// Room for an `FHitResult` (0x88 bytes) and the rest of a box trace's parameters (about 0x110
    /// bytes in all).
    pub const SIZE: usize = 0x180;

    pub fn new() -> Self {
        Self([0; Self::SIZE])
    }

    /// Whether the parameters of `function` fit.
    ///
    /// # Safety
    /// `function` must be a live function record.
    pub unsafe fn fit(function: *const UFunction) -> bool {
        // SAFETY: per the contract.
        unsafe { parameters_size(function) <= Self::SIZE }
    }

    pub fn as_mut_ptr(&mut self) -> *mut u8 {
        self.0.as_mut_ptr()
    }
}

/// The bytes of `function`'s parameters (see [`FUNCTION_PARMS_SIZE`]).
///
/// # Safety
/// `function` must be a live function record.
unsafe fn parameters_size(function: *const UFunction) -> usize {
    // SAFETY: per the contract; the field lies within a UFunction.
    usize::from(unsafe {
        function
            .cast::<u8>()
            .add(FUNCTION_PARMS_SIZE)
            .cast::<u16>()
            .read()
    })
}

/// Calls the reflected function `function` on `object` through `ProcessEvent`, as Blueprints do.
/// `params` holds the function's parameters at their reflected offsets (see [`properties`]); the
/// return value is written there too.
///
/// # Safety
/// `object` must be a live object whose class has `function`, and `params` must point to at least
/// `properties_size` writable bytes of the function, laid out as its parameters. Game thread only.
pub unsafe fn call(object: *mut UObjectBase, function: *const UFunction, params: *mut u8) {
    // SAFETY: per the contract; every object's vtable starts with UObject's.
    unsafe {
        let vtable = &*(*object).vtable.cast::<UObjectVTable>();
        (vtable.ProcessEvent)(object, function.cast_mut(), params.cast());
    }
}

/// Where the parameters of an exec thunk's call are, if it was called through `ProcessEvent` (e.g.
/// by a dynamic delegate): at their reflected offsets in the frame's locals. `None` for calls from
/// Blueprint bytecode, whose parameters the thunk reads from the script instead.
///
/// # Safety
/// `stack` must be the frame an exec thunk was called with.
pub unsafe fn native_call_parameters(stack: *const c_void) -> Option<*const u8> {
    // SAFETY: per the contract; brickrust declares `FFrame`'s layout up to `Locals`.
    let frame = unsafe { &*stack.cast::<FFrame>() };
    (frame.code.is_null() && !frame.locals.is_null()).then_some(frame.locals.cast_const())
}

/// `EPropertyFlags::CPF_OutParm`: an out parameter, or a `const&` one (UHT flags both alike).
const OUT_PARAMETER: u64 = 0x100;

/// Where an exec thunk called through `ProcessEvent` reads its parameter `parameter` from, like
/// `FFrame::StepExplicitProperty`: an out or `const&` parameter from the caller's own variable
/// (listed in the frame's `OutParms`), any other from its copy in the frame's locals (see
/// [`native_call_parameters`]). `None` for calls from Blueprint bytecode.
///
/// # Safety
/// `stack` must be the frame an exec thunk was called with, and `parameter` one of its function's
/// parameters.
pub unsafe fn native_call_parameter(
    stack: *const c_void,
    parameter: *const FProperty,
) -> Option<*mut u8> {
    // UE 4.27's `FFrame::OutParms` (vendored brickrust patch 8).
    const _: () = assert!(core::mem::offset_of!(FFrame, out_params) == 0x78);
    // SAFETY: per the contract; the out parameter records live as long as the call.
    unsafe {
        let locals = native_call_parameters(stack)?;
        if (*parameter).property_flags & OUT_PARAMETER == 0 {
            let offset = (*parameter).offset_internal as usize;
            return Some(locals.add(offset).cast_mut());
        }
        let mut record = (*stack.cast::<FFrame>()).out_params;
        while !record.is_null() {
            if (*record).prop.cast_const() == parameter {
                return Some((*record).addr.cast());
            }
            record = (*record).next;
        }
        None
    }
}

/// A reflected function without parameters returning a `T`: an object pointer (`"ObjectProperty"`),
/// or a small struct read as plain data, e.g. an `FVector` as `[f32; 3]` (`"StructProperty"`).
pub struct Getter<T> {
    function: *const UFunction,
    /// Offset of the return value in the parameters.
    result: usize,
    returns: PhantomData<T>,
}

impl<T: Copy> Getter<T> {
    /// The function `name` of `class`, checked to return a `kind` property of `T`'s size.
    pub fn find(
        class: *const UClass,
        name: &'static str,
        kind: &'static str,
    ) -> Result<Self, String> {
        let function = find_function(class, name)?;
        // SAFETY: a live function record; its only parameter must be the return value.
        unsafe {
            let mut parameters = properties(function.cast());
            match (parameters.next(), parameters.next()) {
                (Some(result), None)
                    if (*result).property_flags & RETURN_PARAMETER != 0
                        && is_kind(result, kind)
                        && (*result).element_size as usize == size_of::<T>()
                        && Parameters::fit(function) =>
                {
                    Ok(Self {
                        function,
                        result: (*result).offset_internal as usize,
                        returns: PhantomData,
                    })
                }
                _ => Err(format!("{name}: unexpected parameters")),
            }
        }
    }

    /// # Safety
    /// `object` must be a live object whose class has this function (any object of the class for a
    /// static function, e.g. its default object), and every value the function returns must be a
    /// valid `T`. Game thread only.
    pub unsafe fn call(&self, object: *mut UObjectBase) -> T {
        let mut parameters = Parameters::new();
        // SAFETY: per the contract; the result lies within the checked parameter size.
        unsafe {
            let base = parameters.as_mut_ptr();
            call(object, self.function, base);
            base.add(self.result).cast::<T>().read_unaligned()
        }
    }
}

/// A reflected function without parameters that returns a `bool` (e.g. `IsTyping`).
pub struct BoolFunction {
    function: *const UFunction,
    /// Offset of the return value in the parameters.
    result: usize,
}

// SAFETY: reflection records live as long as the game; calls only happen on the game thread.
unsafe impl Send for BoolFunction {}
unsafe impl Sync for BoolFunction {}

impl BoolFunction {
    pub fn find(class: *const UClass, name: &'static str) -> Result<Self, String> {
        let function = find_function(class, name)?;
        // SAFETY: a live function record; its only parameter must be the returned bool.
        unsafe {
            let parameters = function.cast::<UStruct>();
            match properties(parameters).next() {
                Some(result)
                    if (*parameters).properties_size == 1 && is_kind(result, "BoolProperty") =>
                {
                    Ok(Self {
                        function,
                        result: (*result).offset_internal as usize,
                    })
                }
                _ => Err(format!("{name}: unexpected parameters")),
            }
        }
    }

    /// # Safety
    /// `object` must be a live object whose class has this function. Game thread only.
    pub unsafe fn call(&self, object: *mut UObjectBase) -> bool {
        let mut params = [0u64; 1];
        // SAFETY: per the contract; the one-byte return value fits in `params`.
        unsafe {
            let base = params.as_mut_ptr().cast::<u8>();
            call(object, self.function, base);
            base.add(self.result).read() != 0
        }
    }
}

/// A reflected function with parameters, called through `ProcessEvent` (see [`call`]): find it,
/// look up where each parameter goes ([`Function::parameter`]), then fill a [`Parameters`] buffer
/// with [`put`] and call it.
pub struct Function {
    function: *const UFunction,
    name: &'static str,
}

// SAFETY: a reflection record living as long as the game; only called on the game thread.
unsafe impl Send for Function {}
unsafe impl Sync for Function {}

impl Function {
    /// The function `name` of `class` or its parents, checked to fit in [`Parameters`].
    pub fn find(class: *const UClass, name: &'static str) -> Result<Self, String> {
        let function = find_function(class, name)?;
        // SAFETY: a live function record.
        if !unsafe { Parameters::fit(function) } {
            return Err(format!("{name}: too many parameters"));
        }
        Ok(Self { function, name })
    }

    /// The offset of the parameter (or return value, `"ReturnValue"`) `parameter`, checked to be a
    /// `kind` property of `size` bytes.
    pub fn parameter(
        &self,
        parameter: &'static str,
        kind: &'static str,
        size: i32,
    ) -> Result<usize, String> {
        parameter_offset(self.function, self.name, parameter, kind, size)
    }

    /// The offset of the function's one parameter, whatever it is called, checked to be a property
    /// of one of `kinds` and `size` bytes. For a function whose parameter name is unknown.
    pub fn only_parameter(&self, kinds: &[&'static str], size: i32) -> Result<usize, String> {
        // SAFETY: a live function record; its property records live as long as it.
        unsafe {
            let mut parameters = properties(self.function.cast());
            match (parameters.next(), parameters.next()) {
                (Some(parameter), None)
                    if kinds.iter().any(|kind| is_kind(parameter, kind))
                        && (*parameter).element_size == size =>
                {
                    Ok((*parameter).offset_internal as usize)
                }
                _ => {
                    let found: Vec<String> = properties(self.function.cast())
                        .map(|property| name_text(&(*property).field.name_private))
                        .collect();
                    Err(format!(
                        "{}: expected one parameter of {kinds:?}, it has [{}]",
                        self.name,
                        found.join(", ")
                    ))
                }
            }
        }
    }

    /// Checks that the function's parameters are, in order, properties of `kinds` (e.g. before
    /// calling it with all of them zero).
    #[cfg_attr(not(feature = "vehicle-menu"), allow(dead_code))]
    pub fn parameter_kinds(&self, kinds: &[&'static str]) -> Result<(), String> {
        // SAFETY: a live function record; its property records live as long as it.
        unsafe {
            let found: Vec<*const FProperty> = properties(self.function.cast()).collect();
            let fits = found.len() == kinds.len()
                && found
                    .iter()
                    .zip(kinds)
                    .all(|(&parameter, kind)| is_kind(parameter, kind));
            if fits {
                return Ok(());
            }
            let names: Vec<String> = found
                .iter()
                .map(|&parameter| name_text(&(*parameter).field.name_private))
                .collect();
            Err(format!(
                "{}: expected parameters of {kinds:?}, it has [{}]",
                self.name,
                names.join(", ")
            ))
        }
    }

    /// The kind of the function's return value (e.g. `"BoolProperty"`), if it has one: `Err` if
    /// it isn't one of `plain`, kinds that zeroed memory makes valid and that need no freeing.
    pub fn return_kind(&self, plain: &[&'static str]) -> Result<Option<&'static str>, String> {
        // SAFETY: a live function record; its property records live as long as it.
        unsafe {
            let Some(returned) = properties(self.function.cast())
                .find(|&property| name_is(&(*property).field.name_private, "ReturnValue"))
            else {
                return Ok(None);
            };
            if let Some(kind) = plain.iter().find(|kind| is_kind(returned, kind)) {
                return Ok(Some(kind));
            }
            let class = (*returned).field.class_private;
            let kind = if class.is_null() {
                "?".to_owned()
            } else {
                name_text(&(*class).name)
            };
            Err(format!("{}: returns a {kind}", self.name))
        }
    }

    /// The offsets of the function's parameters, checked to be, in order, properties of `kinds`.
    /// For a function whose parameter names are unknown.
    #[cfg_attr(not(feature = "vehicle-menu"), allow(dead_code))]
    pub fn parameter_offsets(&self, kinds: &[&'static str]) -> Result<Vec<usize>, String> {
        self.parameter_kinds(kinds)?;
        // SAFETY: a live function record; its property records live as long as it.
        Ok(unsafe {
            properties(self.function.cast())
                .map(|parameter| (*parameter).offset_internal as usize)
                .collect()
        })
    }

    /// Calls the function on `object` with `parameters`, which receives the return value and out
    /// parameters.
    ///
    /// # Safety
    /// `object` must be a live object whose class has the function, and `parameters` must hold
    /// valid values for every parameter the function reads (zero is valid for most: null pointers,
    /// empty arrays, `NAME_None`, false). Game thread only.
    pub unsafe fn call(&self, object: *mut UObjectBase, parameters: &mut Parameters) {
        // SAFETY: per the contract; the parameters fit (checked in `find`).
        unsafe { call(object, self.function, parameters.as_mut_ptr()) }
    }

    /// Calls the event on `object` as the game's C++ does (`FindFunctionChecked`, then
    /// `ProcessEvent`): the version of `object`'s class, its Blueprint's if that implements it. The
    /// one found on a C++ class is only the event's declaration: called, it runs nothing.
    ///
    /// # Safety
    /// As for [`Function::call`].
    pub unsafe fn call_event(
        &self,
        object: *mut UObjectBase,
        parameters: &mut Parameters,
    ) -> Result<(), String> {
        // SAFETY: per the contract; an override has the declaration's parameters (checked by size).
        unsafe {
            let class = class_of(object.cast()).cast::<UClass>();
            let function = find_function(class, self.name)?;
            if parameters_size(function) != parameters_size(self.function) {
                return Err(format!("{}: its override's parameters differ", self.name));
            }
            call(object, function, parameters.as_mut_ptr());
        }
        Ok(())
    }
}

/// A reflected function taking one parameter, e.g. `SetVisibility(ESlateVisibility)`.
pub struct SingleCall {
    function: Function,
    value: usize,
}

impl SingleCall {
    /// The function `name` of `class`, its one parameter `parameter` checked to be a `kind`
    /// property of `size` bytes.
    pub fn find(
        class: *const UClass,
        name: &'static str,
        parameter: &'static str,
        kind: &'static str,
        size: i32,
    ) -> Result<Self, String> {
        let function = Function::find(class, name)?;
        Ok(Self {
            value: function.parameter(parameter, kind, size)?,
            function,
        })
    }

    /// Like [`SingleCall::find`] for a function whose parameter's name isn't known: its one
    /// parameter, a property of one of `kinds` of `size` bytes.
    pub fn find_only(
        class: *const UClass,
        name: &'static str,
        kinds: &[&'static str],
        size: i32,
    ) -> Result<Self, String> {
        let function = Function::find(class, name)?;
        Ok(Self {
            value: function.only_parameter(kinds, size)?,
            function,
        })
    }

    /// Calls it on `object` with `value`.
    ///
    /// # Safety
    /// `object` must be a live object whose class has the function, and `T` the parameter's type.
    /// Game thread only.
    pub unsafe fn call<T>(&self, object: *mut UObjectBase, value: T) {
        let mut parameters = Parameters::new();
        // SAFETY: per the contract.
        unsafe {
            put(&mut parameters, self.value, value);
            self.function.call(object, &mut parameters);
        }
    }
}

/// Writes `value` at `offset` in `parameters` (a parameter's offset from [`Function::parameter`]).
///
/// # Safety
/// `offset` must be the offset of a parameter of type `T` of the function `parameters` is for.
pub unsafe fn put<T>(parameters: &mut Parameters, offset: usize, value: T) {
    debug_assert!(offset + size_of::<T>() <= Parameters::SIZE);
    // SAFETY: per the contract; the parameter lies within the buffer.
    unsafe {
        parameters
            .as_mut_ptr()
            .add(offset)
            .cast::<T>()
            .write_unaligned(value)
    };
}

/// Reads the `T` at `offset` in `parameters`, e.g. the return value after a call.
///
/// # Safety
/// `offset` must be the offset of a parameter of type `T`, holding a valid `T`.
pub unsafe fn take<T>(parameters: &Parameters, offset: usize) -> T {
    debug_assert!(offset + size_of::<T>() <= Parameters::SIZE);
    // SAFETY: per the contract; the parameter lies within the buffer.
    unsafe {
        parameters
            .0
            .as_ptr()
            .add(offset)
            .cast::<T>()
            .read_unaligned()
    }
}
