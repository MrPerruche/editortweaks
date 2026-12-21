//! Answering for the vehicle editor's default mode (`UBrickEditorDefaultMode`: editing, see
//! `game::editor_mode`) in the game's place, so that the editor itself behaves as a mode of the
//! mod's. See `docs/re/editor-modes.md`.
//!
//! What a mode does is all in its virtual functions: which keys it has, what the side panel shows,
//! whether bricks light up under the mouse, what a click does. [`take_over`] copies the default
//! mode's table of them, with the functions below in place of five of the game's, and
//! [`DefaultMode::attach`] points an editor's mode object at the copy. Each function asks the mod's
//! [`Answers`], and calls the game's own for everything those leave to it.
//!
//! No function of the game is hooked, its own table isn't changed, and the object stays the game's
//! default mode: every check of the game's for that class holds (about 35 actions ask), and it's
//! the object the editor comes back to after a move or a pick, still answered for.

use std::sync::{Once, OnceLock};

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::fmalloc;
use brickrust::ue::fname::FName;
use brickrust::ue::tarray::TArray;
use brickrust::ue::uclass::UClass;
use editor_modes::{Element, NameSet};

use crate::framework::sig::{self, CodeShape, FunctionSig};
use crate::framework::timings;
use crate::game::editor_mode;
use crate::game::reflection;
use crate::prelude::log;

/// What the mod answers for the default mode. Asked on the game thread, at any moment of the
/// editor's frame.
pub trait Answers: Sync {
    /// The actions (names of the input tables' rows) whose keys the mode doesn't have. Asked when
    /// keys are bound: as the mode changes.
    fn left_out(&self) -> &[FName];

    /// Whether the mode is about bricks: they light up under the mouse, and the side panel shows
    /// the selected ones' properties.
    fn is_about_bricks(&self) -> bool;

    /// Whether the side panel shows the selected bricks' properties (else the editor's settings,
    /// which a mode may replace with rows of its own): by default when the mode is about bricks.
    fn shows_selection(&self) -> bool {
        self.is_about_bricks()
    }

    /// The left button went down in the view of `editor` (`add`: with Shift). Whether it's taken:
    /// else the game handles it.
    ///
    /// # Safety
    /// `editor` must be the live editor. Game thread only.
    unsafe fn press(&self, editor: *mut UObjectBase, add: bool) -> bool;

    /// The same for the button's release.
    ///
    /// # Safety
    /// As for [`Self::press`].
    unsafe fn release(&self, editor: *mut UObjectBase, add: bool) -> bool;
}

/// `bool ABrickEditor::EnterDefaultEditorMode(bool bCancel)` (BRMK 0x9DBA0, game RVA 0xCD9150), its
/// end: the new mode becomes the current one and begins, then the editor's virtual
/// `OnEditorModeChanged()` (game +0x648) tells the input (which binds the mode's keys), the side
/// panel and the bars.
///
/// ```text
/// this->CurrentEditorMode = Mode;
/// if (Mode) { Mode->BeginMode(); this->OnEditorModeChanged(); }
/// ```
pub const MODE_CHANGE: FunctionSig = FunctionSig {
    name: "ABrickEditor::EnterDefaultEditorMode",
    // `CurrentEditorMode`'s offset at +3, the virtual call's at +26.
    pattern: "48 89 be ?? ?? 00 00 48 85 ff 74 ?? 48 8b cf e8 ?? ?? ?? ?? 48 8b 06 48 8b ce ff 90 ?? ?? 00 00 48 8b df",
};

/// `virtual void UBrickEditorMoveMode::GetBindInputActionsParams(FBrBindInputActionsParams&) const`
/// (BRMK 0xA6830, game RVA 0xCDE710): the move mode's context tag, and, unless bricks move freely,
/// `MovePerpendicular` among the actions to leave out, a `TSet<FName>` of the parameters.
/// `UBaseInputComponent::SetupInputComponent` (BRMK 0x25CF30) binds each action whose tags match,
/// but for those.
pub const LEAVES_OUT: FunctionSig = FunctionSig {
    name: "UBrickEditorMoveMode::GetBindInputActionsParams",
    // `if (GizmoAxis.Type != FreeMove)`, the name made, then the set's address (its offset at +32).
    pattern: "80 7b ?? 01 74 ?? 41 b8 01 00 00 00 48 8d 15 ?? ?? ?? ?? 48 8d 4c 24 ?? e8 ?? ?? ?? ?? 48 8d 4f ??",
};

/// `void ABrickEditor::SetHoveredObject(UBrickEditorObject*)` (game RVA 0xD07540): the brick under
/// the mouse, lit up; null for none.
pub const SET_HOVERED: FunctionSig = FunctionSig {
    name: "ABrickEditor::SetHoveredObject",
    // Compares the object with the weak pointer it has, and takes the light off that one.
    pattern: "48 8b da 48 8b f1 48 8d 91 ?? ?? 00 00 48 8b cb e8 ?? ?? ?? ?? 84 c0 74 ?? 48 8d 8e ?? ?? 00 00 e8 ?? ?? ?? ?? 84 c0 74",
};

type SetHoveredFn = unsafe extern "C" fn(editor: *mut UObjectBase, object: *mut UObjectBase);

const FALSE: CodeShape = CodeShape {
    name: "a virtual function returning false",
    shape: "32 c0 c3",
};
const TRUE: CodeShape = CodeShape {
    name: "a virtual function returning true",
    shape: "b0 01 c3",
};
/// `virtual void UBrickEditorMode::PressObjectAtScreenPosition(const FVector2D&, bool)` (game RVA
/// 0xCF4500): `Editor->SetIsHoveredObjectPressed(true);`.
const PRESS: CodeShape = CodeShape {
    name: "UBrickEditorMode::PressObjectAtScreenPosition",
    shape: "48 8b 49 ?? b2 01 e9 ?? ?? ?? ??",
};
/// `virtual TOptional<FTransform> UBrickEditorMode::GetGizmoTransform() const` (game RVA 0xCE45D0):
/// none.
const NO_GIZMO: CodeShape = CodeShape {
    name: "UBrickEditorMode::GetGizmoTransform",
    shape: "c6 42 ?? 00 48 8b c2 c3",
};

// The virtual functions answered for, by how many entries of the table they come after
// `SelectObjects` (whose place the game's own call tells, `editor_mode::SELECT_OBJECTS_CALL`).
const BIND: isize = -16;
const SHOWS_SELECTION: isize = -7;
const PRESSES: isize = -2;
const RELEASES: isize = -1;
const HOVERS: isize = 2;

/// What the default mode's functions around `SelectObjects` look like: if the game adds or removes
/// one, they no longer match, and nothing is taken over.
const AROUND: [(isize, &CodeShape); 10] = [
    (-15, &FALSE), // ShouldCaptureMouse
    (-13, &TRUE),  // CanBeginMode
    (-9, &TRUE),   // CanPlaceObjects
    (-8, &TRUE),   // ShouldShowEditorVisualization
    (SHOWS_SELECTION, &TRUE),
    (-4, &TRUE), // CanDeleteSelection
    (PRESSES, &PRESS),
    (1, &FALSE), // ShouldObjectBeHidden
    (HOVERS, &TRUE),
    (3, &NO_GIZMO),
];

/// The most entries copied from the game's table: it has 98, and the mode's tables for its
/// interfaces follow it.
const MAX_ENTRIES: usize = 256;

type BindFn = unsafe extern "C" fn(mode: *const UObjectBase, params: *mut u8);
type TellsFn = unsafe extern "C" fn(mode: *const UObjectBase) -> bool;
type ClickFn = unsafe extern "C" fn(mode: *mut UObjectBase, at: *const [f32; 2], add: bool);
type ModeChangedFn = unsafe extern "C" fn(editor: *mut UObjectBase);

/// The game's functions, and who answers in their place.
struct Taken {
    answers: &'static dyn Answers,
    bind: BindFn,
    shows_selection: TellsFn,
    press: ClickFn,
    release: ClickFn,
    hovers: TellsFn,
    /// Offset of the actions to leave out (a [`NameSet`]) in `FBrBindInputActionsParams`.
    left_out: usize,
}

static TAKEN: OnceLock<Taken> = OnceLock::new();

/// The default mode, answered for (see [`take_over`]).
pub struct DefaultMode {
    class: *const UClass,
    /// The game's table, and ours.
    game_table: *const usize,
    our_table: *const usize,
    /// Offset of `ABrickEditor::EditorModes` (`TArray<UBrickEditorMode*>`): an object for each
    /// class of mode used so far.
    modes: usize,
    /// Offset of `OnEditorModeChanged` in an editor's table.
    mode_changed: usize,
    set_hovered: SetHoveredFn,
}

// SAFETY: tables, reflection records and code living as long as the game; only used on the game
// thread.
unsafe impl Send for DefaultMode {}
unsafe impl Sync for DefaultMode {}

/// Whether an editor's default mode asks the mod (see [`DefaultMode::attach`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Attached {
    /// From this call on.
    Now,
    /// Since an earlier call.
    Already,
    /// The editor has no default mode yet.
    NotYet,
}

/// Has `answers` asked for the default mode of every editor [attached](DefaultMode::attach) from now
/// on. Once, after engine init. Nothing of the game changes if it fails.
pub fn take_over(answers: &'static dyn Answers) -> Result<DefaultMode, String> {
    let class = |name| reflection::find_class(name).ok_or(format!("class {name} not found"));
    let editor = class("BrickEditor")?;
    let default_mode = class("BrickEditorDefaultMode")?;
    let move_mode = class("BrickEditorMoveMode")?;

    let select = editor_mode::selector()?.slot() / 8;
    let release = editor_mode::SELECT_OBJECTS_CALL.locate()?.function;
    let leaves_out = LEAVES_OUT.locate()?;
    let mode_change = MODE_CHANGE.locate()?;
    // SAFETY: `SetHoveredObject` takes the editor and an object.
    let set_hovered =
        unsafe { core::mem::transmute::<*const u8, SetHoveredFn>(SET_HOVERED.resolve()?) };
    // SAFETY: displacement bytes inside the matched patterns.
    let (left_out, current, mode_changed) = unsafe {
        (
            usize::from(leaves_out.address.add(32).read()),
            mode_change.address.add(3).cast::<u32>().read_unaligned() as usize,
            mode_change
                .address
                .add(26 + 2)
                .cast::<u32>()
                .read_unaligned() as usize,
        )
    };
    let reflected = reflection::field_offset(editor, "CurrentEditorMode", "ObjectProperty", 8)?;
    if current != reflected || !mode_changed.is_multiple_of(8) {
        return Err(format!(
            "{}: unexpected offsets {current:#x} (CurrentEditorMode is at {reflected:#x}), \
             {mode_changed:#x}",
            MODE_CHANGE.name
        ));
    }

    // SAFETY: live classes.
    let (table, move_table) = unsafe { (table_of(default_mode)?, table_of(move_mode)?) };
    let place = |from_select: isize| select.wrapping_add_signed(from_select);
    // SAFETY: the table of a live object: its functions up to the first entry that isn't code.
    let mut entries: Vec<usize> = (0..MAX_ENTRIES)
        .map(|index| unsafe { table.add(index).read() })
        .take_while(|&entry| sig::is_code(entry as *const u8))
        .collect();
    let entry = |from_select: isize| {
        entries
            .get(place(from_select))
            .map(|&entry| entry as *const u8)
            .ok_or_else(|| format!("the default mode has only {} functions", entries.len()))
    };
    for (from_select, shape) in AROUND {
        if !shape.matches(entry(from_select)?) {
            return Err(format!(
                "the default mode's function {} isn't {}",
                place(from_select),
                shape.name
            ));
        }
    }
    if entry(RELEASES)? != release {
        return Err(format!("the default mode has another {}", {
            editor_mode::SELECT_OBJECTS_CALL.name
        }));
    }
    // SAFETY: the move mode's table has every function its base class has, as the default mode's.
    if unsafe { move_table.add(place(BIND)).read() } != leaves_out.function as usize {
        return Err(format!(
            "{} isn't the move mode's function {}",
            LEAVES_OUT.name,
            place(BIND)
        ));
    }

    // SAFETY: each function's signature, as the class declares it (see the types' names in
    // `docs/re/editor-modes.md`), its place in the table checked above.
    let taken = unsafe {
        Taken {
            answers,
            bind: core::mem::transmute::<*const u8, BindFn>(entry(BIND)?),
            shows_selection: core::mem::transmute::<*const u8, TellsFn>(entry(SHOWS_SELECTION)?),
            press: core::mem::transmute::<*const u8, ClickFn>(entry(PRESSES)?),
            release: core::mem::transmute::<*const u8, ClickFn>(entry(RELEASES)?),
            hovers: core::mem::transmute::<*const u8, TellsFn>(entry(HOVERS)?),
            left_out,
        }
    };
    TAKEN
        .set(taken)
        .map_err(|_| "the default mode is taken over already".to_owned())?;
    for (from_select, ours) in [
        (BIND, bind as BindFn as usize),
        (SHOWS_SELECTION, shows_selection as TellsFn as usize),
        (PRESSES, press as ClickFn as usize),
        (RELEASES, release_click as ClickFn as usize),
        (HOVERS, hovers as TellsFn as usize),
    ] {
        entries[place(from_select)] = ours;
    }
    Ok(DefaultMode {
        class: default_mode,
        game_table: table,
        // Kept for the whole game: mode objects point to it.
        our_table: entries.leak().as_ptr(),
        modes: reflection::field_offset(editor, "EditorModes", "ArrayProperty", 16)?,
        mode_changed,
        set_hovered,
    })
}

/// The virtual function table of `class`'s objects.
///
/// # Safety
/// `class` must be a live class.
unsafe fn table_of(class: *const UClass) -> Result<*const usize, String> {
    // SAFETY: per the contract; the default object is of exactly that class.
    unsafe {
        let defaults = reflection::default_object(class).ok_or("a mode has no default object")?;
        Ok((*defaults).vtable.cast_const())
    }
}

impl DefaultMode {
    /// Has the default mode of `editor` ask the mod from now on (again for each new editor, which
    /// makes a mode of its own).
    ///
    /// # Safety
    /// `editor` must be the live editor. Game thread only, not from one of the mode's functions.
    pub unsafe fn attach(&self, editor: *mut UObjectBase) -> Result<Attached, String> {
        // SAFETY: per the contract; the field is an array of the editor's live modes. The object is
        // of exactly the class whose table was copied, so ours has everything the game may call.
        unsafe {
            let modes = &*editor
                .cast::<u8>()
                .add(self.modes)
                .cast::<TArray<*mut UObjectBase>>();
            if modes.data.is_null() || modes.num <= 0 {
                return Ok(Attached::NotYet);
            }
            let mode = core::slice::from_raw_parts(modes.data, modes.num as usize)
                .iter()
                .copied()
                .find(|&mode| !mode.is_null() && (*mode).class_private == self.class);
            let Some(mode) = mode else {
                return Ok(Attached::NotYet);
            };
            let table = (*mode).vtable.cast_const();
            if table == self.our_table {
                return Ok(Attached::Already);
            }
            if table != self.game_table {
                return Err("the editor's default mode has another table than its class's".into());
            }
            (*mode).vtable = self.our_table.cast_mut();
            Ok(Attached::Now)
        }
    }

    /// Has the editor do what it does when its mode changes, the answers being different now: the
    /// mode's keys are bound again, and the side panel lists its rows again. (The bottom bar only
    /// follows another mode object.)
    ///
    /// # Safety
    /// `editor` must be the live editor. Game thread only, not from one of the mode's functions,
    /// holding no lock the answers or the panel's rows need.
    pub unsafe fn refresh(&self, editor: *mut UObjectBase) {
        // SAFETY: per the contract; the editor's virtual function at the place the game's own call
        // uses, which takes only the editor.
        unsafe {
            let function = (*editor)
                .vtable
                .cast::<u8>()
                .add(self.mode_changed)
                .cast::<*const u8>()
                .read();
            if !sig::is_code(function) {
                return;
            }
            let mode_changed: ModeChangedFn = core::mem::transmute(function);
            timings::game("ABrickEditor::OnEditorModeChanged", || mode_changed(editor));
        }
    }

    /// Has no brick lit up under the mouse: the game leaves the last one lit when the mode isn't
    /// about bricks.
    ///
    /// # Safety
    /// `editor` must be the live editor. Game thread only.
    pub unsafe fn unhover(&self, editor: *mut UObjectBase) {
        // SAFETY: per the contract; the game calls it with null too, for no brick.
        unsafe { (self.set_hovered)(editor, core::ptr::null_mut()) };
    }
}

/// The game's functions: only modes attached after [`TAKEN`] was set call ours.
fn taken() -> &'static Taken {
    TAKEN
        .get()
        .expect("taken over before any mode was attached")
}

/// Which keys the mode has: the game's, less the actions left out.
unsafe extern "C" fn bind(mode: *const UObjectBase, params: *mut u8) {
    let _span = timings::span("game::default_mode::bind");
    let taken = taken();
    // SAFETY: forwards the caller's arguments.
    unsafe {
        timings::game("UBrickEditorDefaultMode::GetBindInputActionsParams", || {
            (taken.bind)(mode, params)
        })
    };
    let names: Vec<[u32; 2]> = taken
        .answers
        .left_out()
        .iter()
        .map(|name| [name.comparison_index, name.number])
        .collect();
    if names.is_empty() {
        return;
    }
    // SAFETY: the caller's parameters, whose set the game's own code has at that offset. The memory
    // is the game's allocator's, which the set frees itself with.
    let filled = unsafe {
        let set = &mut *params.add(taken.left_out).cast::<NameSet>();
        set.fill(&names, |count| {
            fmalloc::malloc(count * size_of::<Element>()).cast::<Element>()
        })
    };
    if !filled {
        static NOT_FILLED: Once = Once::new();
        NOT_FILLED.call_once(|| log!("a mode keeps the keys it should leave out: the set is used"));
    }
}

/// `ShouldShowSelectionProperties`: whether the side panel shows the selected bricks' properties.
unsafe extern "C" fn shows_selection(mode: *const UObjectBase) -> bool {
    let taken = taken();
    // SAFETY: forwards the caller's argument.
    taken.answers.shows_selection() && unsafe { (taken.shows_selection)(mode) }
}

/// `ShouldUpdateHoveredObject`: whether the brick under the mouse is looked for, each frame.
unsafe extern "C" fn hovers(mode: *const UObjectBase) -> bool {
    let taken = taken();
    // SAFETY: forwards the caller's argument.
    taken.answers.is_about_bricks() && unsafe { (taken.hovers)(mode) }
}

/// The left button goes down in the view.
unsafe extern "C" fn press(mode: *mut UObjectBase, at: *const [f32; 2], add: bool) {
    let _span = timings::span("game::default_mode::press");
    let taken = taken();
    // SAFETY: the caller's live mode, whose outer is its editor, on the game thread; else forwards
    // the caller's arguments.
    unsafe {
        if !taken.answers.press((*mode).outer_private.cast_mut(), add) {
            (taken.press)(mode, at, add);
        }
    }
}

/// The left button comes up in the view.
unsafe extern "C" fn release_click(mode: *mut UObjectBase, at: *const [f32; 2], add: bool) {
    let _span = timings::span("game::default_mode::release_click");
    let taken = taken();
    // SAFETY: as for `press`.
    unsafe {
        if !taken.answers.release((*mode).outer_private.cast_mut(), add) {
            (taken.release)(mode, at, add);
        }
    }
}
