//! The mod's keys, rebindable in the game's own input settings (category "Editor tweaks", by
//! [`Section`]): each [`Keybind`] is an input action of the game, so the settings list it,
//! rebind it (also to a key with modifier keys, like Ctrl + R) and reset it with the others, and
//! the game saves its keys with its own (`Input.ini`). Default keys may need modifier keys too
//! (`Ctrl+RightMouseButton`). Keys the mod can't read (gamepad buttons, the mouse wheel) never count
//! as held. With the mouse buttons swapped in the editor (`click_swap`), a key bound to one is held
//! with the other.
//!
//! How: after the game loads its input tables (`UBrickAssetManager::LoadAssetLibraries`, hooked),
//! a table of ours with one row per keybind joins them, in a top category of ours (listed right
//! after the editor's) with a subcategory per section (`game::input_table`). The player's input
//! then binds them like the game's actions, and [`Keybind::is_held`] reads its bindings
//! (`game::player_input`) and the keyboard (`platform::keyboard`: only while the game's window is
//! focused, and keys that type text only if the viewport got them, so not while typing in a text
//! box; see [`key_delivered`]). If any of that isn't found (e.g. after a game update), the keybinds
//! keep their default keys.
//!
//! Some keybinds are also entries of the mod's menu in the editor's top bar ("Editor tweaks", see
//! `editor_menu`): [`Keybind::menu`]. Their rows are clickable, and [`menu_category`] is the menu.
//!
//! Default keys are `FKey` names, which Unreal derives from Windows' virtual keys: the top row's
//! digits (`One`..) are the same physical keys on every layout (on AZERTY, the one typing `&`),
//! letters follow the layout like the game's own (a letter's key is where the layout puts it).
//!
//! The mod is released: to change a keybind's default key, give it a new action name too (e.g.
//! `EditorTweaks_DragSelect2`), so the binding players have saved under the old name doesn't keep
//! the old key. Otherwise never rename an action: players would lose their binding.

use std::sync::{Mutex, Once, OnceLock, PoisonError};

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::fname::FName;

use super::{click_swap, key_combos};
use crate::framework::{hook, timings};
use crate::game::input_table::{self, Action, InputTables, LoadAssetLibrariesFn};
use crate::game::kismet;
use crate::game::own_icon;
use crate::game::player_input::{self, Chord, PlayerInputs};
use crate::game::reflection;
use crate::game::text::Text;
use crate::platform::keyboard;
use crate::prelude::*;

/// Held while dragging over the 3D view in the editor's default mode, draws a box: the bricks in it
/// get selected when it's let go (`drag_select`). On the left or right mouse button, the game's own
/// action on it (selecting, moving the camera) doesn't run while it's held.
pub static DRAG_SELECT: Keybind = Keybind::new(
    "EditorTweaks_DragSelect",
    "Drag select",
    "Hold and drag in the editor to draw a box: the bricks in it get selected when you let go. Which bricks count is a setting (Editor tweaks options, Selection).",
    &["Ctrl+RightMouseButton"],
);

/// Held when a [`DRAG_SELECT`] box is let go, adds its bricks to the selection instead of replacing
/// it (`drag_select`).
pub static ADD_TO_DRAG_SELECTION: Keybind = Keybind::new(
    "EditorTweaks_DragSelectAdd",
    "Add to drag selection",
    "Hold when letting go of a drag select box to add its bricks to the selection instead of replacing it.",
    &["LeftShift", "RightShift"],
);

/// Tapped in the editor, switches to the Fast Edit mode, or back to the mode it came from
/// (`editor_modes`). Only a tap: Alt held for Alt + Tab or Alt + a drag doesn't switch. Replaces
/// `EditorTweaks_ResizeBricks` (held for fast editing from the other modes, until 1.0).
pub static FAST_EDIT_MODE: Keybind = Keybind::new(
    "EditorTweaks_FastEditMode",
    "Fast Edit mode",
    "Tap to switch to the Fast Edit mode, and again to go back to the mode you were in.",
    &["LeftAlt", "RightAlt"],
);

/// In Fast Edit, tapped, turns snapping to other bricks on or off; held, flips it while held
/// (`brick_resize`). The game doesn't get the key meanwhile (its own snapping, and the camera pivot on
/// Space). Also a button of the editor's bottom bar there. Replaces `EditorTweaks_SnapResize` (Ctrl
/// held, until 1.0).
pub static SNAP: Keybind = Keybind::bar_keys(
    "EditorTweaks_Snap",
    "Snap",
    "In Fast Edit, tap to turn snapping to other bricks on or off (corners, middles, intersections, edges and faces; moved bricks also turn to match faces and edges), or hold to snap only while held.",
    &["SpaceBar"],
    Icon::Game("/Game/BrickRigs/UI/Textures/Icons/T_Snapping.T_Snapping"),
);

/// In Fast Edit, toggles the game's own snapping (its grid and angle steps when moving bricks), as
/// its own key does in the other modes (`brick_resize`). Also a button of the editor's bottom bar
/// there.
pub static GAME_SNAPPING: Keybind = Keybind::bar_keys(
    "EditorTweaks_GameSnapping",
    "Grid snapping",
    "In Fast Edit, turn the game's own snapping on or off, as Space does in the other modes: while on, dragged sizes, distances and angles go by its grid and angle steps (the side panel has them); off, they take any value.",
    &["Ctrl+SpaceBar"],
    Icon::Game("/Game/BrickRigs/UI/Textures/Icons/T_Snapping.T_Snapping"),
);

/// In Fast Edit, tapped, bricks' models replace their boxes (or not); held, flips that while held:
/// what the mouse points at, drags and snaps to are the faces, edges and vertices of the models
/// (`brick_resize`). Also a button of the editor's bottom bar there. Replaces
/// `EditorTweaks_ModelEditing` (held, on the middle and thumb mouse buttons, until 1.0).
pub static USE_MODELS: Keybind = Keybind::bar_keys(
    "EditorTweaks_UseModels",
    "Use models",
    "In Fast Edit, tap to use the faces, edges and vertices of bricks' models instead of their boxes (for spinners, their model's facets instead of their own corners, lines and sides), or hold to use them only while held.",
    &["Tab"],
    Icon::Game("/Game/BrickRigs/UI/Textures/Icons/T_Show.T_Show"),
);

/// In Fast Edit, tapped, has the constraints count or not; held, flips that while held
/// (`brick_resize::constraints`). Also a button of the editor's bottom bar there.
pub static USE_CONSTRAINTS: Keybind = Keybind::bar_keys(
    "EditorTweaks_UseConstraints",
    "Use constraints",
    "In Fast Edit, tap to have moving, resizing and copying go by the constraints or not, or hold to flip that only while held (to drag a brick past them, say).",
    &["Ctrl+Tab"],
    Icon::Game("/Game/BrickRigs/UI/Textures/Icons/T_Lock.T_Lock"),
);

/// In Fast Edit's Constraints, switches points of constraints between relative to a brick and global
/// (`brick_resize::constraint_tool`).
pub static POINT_KIND: Keybind = Keybind::new(
    "EditorTweaks_PointKind",
    "Relative or global point",
    "Press in Fast Edit's Constraints to switch the chosen points (or the one under the mouse, or just placed) between relative (a cross: they follow the nearest brick) and global (a circle: they stay where they are).",
    &["R"],
);

/// In Fast Edit, over a piece of a brick, switches how dragging that kind of piece acts to the next
/// way, e.g. a box's edge resizes or swings (`brick_resize`). On the mouse wheel, which the mod reads
/// as it's turned.
pub static NEXT_WAY: Keybind = Keybind::new(
    "EditorTweaks_NextWay",
    "Next way",
    "In Fast Edit, over a piece of a brick: the next way dragging that kind of piece works (for a box's edge: resize, swing).",
    &["Ctrl+MouseScrollUp"],
);

/// While laying copies out in Fast Edit's Copy: a wider gap between them (rows, grids), or
/// more of them (spreads, rings). The game doesn't zoom with it meanwhile.
pub static ARRAY_MORE: Keybind = Keybind::new(
    "EditorTweaks_ArrayMore",
    "Array: more",
    "While dragging copies out in Fast Edit's Copy: a wider gap between them (rows and grids), or one more (spreads and rings). While dragging the gap's handle: one more.",
    &["MouseScrollUp"],
);

/// Like [`ARRAY_MORE`], the other way round.
pub static ARRAY_FEWER: Keybind = Keybind::new(
    "EditorTweaks_ArrayFewer",
    "Array: less",
    "While dragging copies out in Fast Edit's Copy: a narrower gap between them (rows and grids, down to overlapping), or one fewer (spreads and rings).",
    &["MouseScrollDown"],
);

/// Like [`NEXT_WAY`], the other way round.
pub static PREVIOUS_WAY: Keybind = Keybind::new(
    "EditorTweaks_PreviousWay",
    "Previous way",
    "In Fast Edit, over a piece of a brick: the previous way dragging that kind of piece works.",
    &["Ctrl+MouseScrollDown"],
);

/// Held while resizing in Fast Edit, the opposite side moves too, the other way: the brick keeps its
/// middle (`brick_resize`).
pub static BOTH_WAYS: Keybind = Keybind::new(
    "EditorTweaks_BothWays",
    "Both ways",
    "Hold while resizing in Fast Edit to move the opposite side too: the brick keeps its middle.",
    &["LeftShift", "RightShift"],
);

/// Each press while a moved brick snaps and turns to match the target turns it the next way that
/// matches (`brick_resize`).
pub static NEXT_ORIENTATION: Keybind = Keybind::new(
    "EditorTweaks_NextOrientation",
    "Next orientation",
    "Press while moving bricks with fast editing snapping to turn them the next way that matches the face or edge they snap to.",
    &["R"],
);

/// Pressed in Fast Edit over a spinner, switches its cross-section to
/// the next variant of its shape: inward, outward, upward (`brick_resize`). R also turns snapped
/// moves ([`NEXT_ORIENTATION`]), which only exist while moving bricks.
pub static NEXT_SPINNER_VARIANT: Keybind = Keybind::new(
    "EditorTweaks_NextSpinnerVariant",
    "Next spinner variant",
    "Press while fast editing over a spinner to switch its cross-section to the next variant of its shape (inward, outward, upward). One step to undo; its mirror mode counterpart changes too.",
    &["R"],
);

/// Like [`NEXT_SPINNER_VARIANT`], but switches to the next shape: rectangle, triangle, isosceles
/// triangle, circle, half circle, quarter circle, diamond (`brick_resize`). Takes the press when
/// both keys are held, its key including [`NEXT_SPINNER_VARIANT`]'s.
pub static NEXT_SPINNER_SHAPE: Keybind = Keybind::new(
    "EditorTweaks_NextSpinnerShape",
    "Next spinner shape",
    "Press while fast editing over a spinner to switch its cross-section to the next shape (rectangle, triangle, isosceles triangle, circle, half circle, quarter circle, diamond), keeping its variant where the shape has it. One step to undo; its mirror mode counterpart changes too.",
    &["Ctrl+R"],
);

/// Clicked while fast editing moved bricks, places a point of the line they turn about or slide
/// along: two make it, one over no brick clears it. Dragged from one of them with a line placed,
/// slides them along it. On the right mouse button, a drag from elsewhere moves the camera
/// (`brick_resize`).
pub static LINE_POINT: Keybind = Keybind::new(
    "EditorTweaks_LinePoint",
    "Line point",
    "Click while fast editing moved bricks to place a point of a line: two points make it. Dragging their box then turns them around the line, and dragging it with this key slides them along the line. Click over no brick to clear it. On the right mouse button, a drag that doesn't start on a moved brick moves the camera.",
    &["RightMouseButton"],
);

/// While held, dragging moved bricks with a line placed slides them along it instead of turning
/// them about it, like a drag of [`LINE_POINT`] (`brick_resize`). No key by default: Shift was,
/// but Alt + Shift switches Windows' keyboard layout.
pub static SLIDE_ALONG_LINE: Keybind = Keybind::new(
    "EditorTweaks_SlideAlongLine",
    "Slide along line",
    "Hold while fast editing moved bricks with a line placed to slide them along the line instead of turning them around it (like dragging with the line point key).",
    &[],
);

/// Pressed, clears the line placed for moving bricks about, and a first point (`brick_resize`).
/// No key by default.
pub static CLEAR_LINE: Keybind = Keybind::new(
    "EditorTweaks_ClearLine",
    "Clear line",
    "Press to clear the line placed for fast editing moved bricks.",
    &[],
);

/// Pressed, opens a box to type an exact length (`brick_resize`): the size of a brick's face hovered
/// while fast editing or just dragged, or while moving bricks the line's length (the moved bricks
/// slide along it). Enter commits, Escape cancels.
pub static TYPE_LENGTH: Keybind = Keybind::new(
    "EditorTweaks_TypeLength",
    "Type length",
    "Press to type an exact length, then Enter (Escape cancels; math like the sliders', x is the length now; start with + or - to add or take away): the size of the brick's face under the mouse while fast editing, or of the face just resized (for a few seconds); while fast editing moved bricks, the length of the line placed when one of its points is on the moved bricks (they slide along it), or right after turning them about the line, the angle they turned (in degrees); in Fast Edit's Copy, the value of the handle under the mouse, or elsewhere it makes the copies laid out.",
    &["Enter"],
);

/// Pressed in Fast Edit over a brick, selects it as Select's click does (Shift: adds it): for a
/// key other than the left click, which selects there with a double click (`brick_resize`). No key
/// by default.
pub static FAST_EDIT_SELECT: Keybind = Keybind::new(
    "EditorTweaks_FastEditSelect",
    "Select (Fast Edit)",
    "Press in Fast Edit over a brick to select it (with Shift: add it to the selection). A double click selects too.",
    &[],
);

/// Clicked in Fast Edit on a brick, gives its looks (color, material,
/// pattern and the pattern's scale, rotation and offset) to the selected bricks and the bricks made
/// next (`copy_properties`).
pub static COPY_LOOKS: Keybind = Keybind::new(
    "EditorTweaks_CopyLooks",
    "Copy brick looks",
    "Click while fast editing to copy the color, material, pattern and pattern scale, rotation and offset of the brick under the mouse onto the selected bricks (one step to undo); new bricks get them too. Not when the left or right mouse button is pressed before letting go of it (a drag), the mouse moves, or it is held longer than a moment.",
    &["MiddleMouseButton"],
);

/// Like [`COPY_LOOKS`], but gives every brick property it can, each to the selected bricks having
/// it (`copy_properties`). Takes the click when both keys are held.
pub static COPY_PROPERTIES: Keybind = Keybind::new(
    "EditorTweaks_CopyProperties",
    "Copy brick properties",
    "Click while fast editing to copy every property of the brick under the mouse that the selected bricks have (looks, size, wheel and axle settings, input channels...) onto them (one step to undo); not names. New bricks get its looks too. Not when the left or right mouse button is pressed before letting go of it (a drag), the mouse moves, or it is held longer than a moment.",
    &["Ctrl+MiddleMouseButton"],
);

/// Slows down mouse moves of bricks while held, not the camera's (`move_slowdown`).
pub static SLOW_MOVES: Keybind = Keybind::new(
    "EditorTweaks_SlowMoves",
    "Slow",
    "Hold to move and rotate bricks slower with the mouse",
    &["LeftControl", "RightControl"],
);

/// Slows down moves by a gizmo handle a lot while held (`move_slowdown`).
pub static SLOW_GIZMO_MOVES: Keybind = Keybind::new(
    "EditorTweaks_SlowGizmoMoves",
    "Super slow",
    "Hold to move and rotate bricks by a gizmo handle much slower. Tip: combine slow & super slow for ultra slow!",
    &["LeftShift", "RightShift"],
);

/// Switches the editor's view between perspective and orthographic, sized by the zoom
/// (`ortho_view`).
pub static ORTHO_VIEW: Keybind = Keybind::new(
    "EditorTweaks_OrthoView",
    "Orthographic view",
    "Press in the editor to switch between the normal view and an orthographic one (no perspective, like a field of view of 0). The zoom sets how wide it is.",
    &["One"],
);

/// Held while the editor's camera is moved (its right or middle mouse button held), the mouse pans
/// the view rather than turning it, in the orthographic view only (`ortho_view`).
pub static PAN_VIEW: Keybind = Keybind::new(
    "EditorTweaks_PanView",
    "Pan view",
    "Hold while moving the camera in the orthographic view (right mouse button) to pan the view: the mouse moves the camera sideways and up or down instead of turning it.",
    &["Shift+RightMouseButton"],
);

/// Shows or hides the map around the vehicle in the editor: sets the "Show map" row of the editor's
/// panel (`map_in_editor`) to None and back.
pub static SHOW_MAP: Keybind = Keybind::new(
    "EditorTweaks_ShowMap",
    "Show map",
    "Press in the editor to show the map around the vehicle, placed as it will be when the vehicle is spawned at the garage last chosen in the editor's panel (Show map, with nothing selected); if none was, the garage the editor was opened from, else the first. Press again to hide it.",
    &["Zero"],
);

/// Shows or hides every reference image and model in the editor, like the "Show references" row of
/// the editor's panel (`references`).
pub static SHOW_REFERENCES: Keybind = Keybind::new(
    "EditorTweaks_ShowReferences",
    "Show references",
    "Press in the editor to hide every reference image and model, and again to show them. Hidden this way, they come back as they were (unlike opacity 0).",
    &["Two"],
);

/// Flips the "Disable lighting in the editor" setting (`editor_lighting`).
pub static LIGHTING: Keybind = Keybind::new(
    "EditorTweaks_Lighting",
    "Toggle lighting",
    "Press in the editor to turn the editor's lighting off (everything fully bright, no shadows), and again to turn it back on (the same as the Disable lighting in the editor setting).",
    &["Three"],
);

/// Keeps a dragged slider's value changing while held (`slider_drag`).
pub static KEEP_DRAGGING_SLIDERS: Keybind = Keybind::new(
    "EditorTweaks_KeepDraggingSliders",
    "Value scrubbing",
    "When held, slider values change continuously instead of going to mouse position.",
    &["LeftAlt", "RightAlt"],
);

/// Shows more in the shot preview's tooltips while held (`gun_preview`).
pub static EXTENDED_TOOLTIP: Keybind = Keybind::new(
    "EditorTweaks_ExtendedTooltip",
    "Extended tooltip information",
    "Hold to show everything the shot preview's tooltips can tell, instead of the essentials.",
    &["LeftShift", "RightShift"],
);

/// Opens the dialog writing the vehicle open in the editor as a 3D model (`model_export`). An entry
/// of the editor's "Editor tweaks" menu; no key by default.
pub static EXPORT_MODEL: Keybind = Keybind::menu(
    "EditorTweaks_ExportModel",
    "Export 3D model",
    "Press in the editor (or pick it in the editor's Editor tweaks menu) to save the vehicle as a 3D model (.glb, .obj or .stl) with its colors and materials, in the Exports folder next to the game's saved vehicles. Opens a dialog to choose the bricks, the detail, collision instead and the file format.",
    &[],
    "/Game/BrickRigs/UI/Textures/Icons/T_SaveFileAs.T_SaveFileAs",
);

/// Opens the coop page (`coop::ui`).
pub static COOP_MENU: Keybind = Keybind::menu(
    "EditorTweaks_Coop",
    "Coop...",
    "Press in the editor (or pick it in the editor's Editor tweaks menu) to open the coop page: host this vehicle, join a friend hosting, answer who asks to join, leave.",
    &[],
    "/Game/BrickRigs/UI/Textures/Icons/T_Dummy.T_Dummy",
);

/// Puts the editor's camera where the selected camera brick sees from (`camera_view`). An entry of
/// the editor's "Editor tweaks" menu, and of its bottom bar while a camera brick is selected; no key
/// by default.
pub static CAMERA_VIEW: Keybind = Keybind::menu(
    "EditorTweaks_CameraView",
    "Go to camera view",
    "Press in the editor with a camera brick selected (or click it in the editor's bottom bar) to see from that camera: its place, angle and zoom. Only your view changes.",
    &[],
    "/Game/BrickRigs/UI/Textures/Icons/T_Camera.T_Camera",
);

/// Saves the vehicle, then puts its `.brv` file on the clipboard (`brv_files`). An entry of the
/// editor's File menu; no key by default.
pub static SAVE_AND_COPY: Keybind = Keybind::file_menu(
    "EditorTweaks_SaveAndCopyBrv",
    "Save and copy .brv",
    "Save the vehicle and copy the vehicle file (.brv) to your clipboard.",
    &[],
    "/Game/BrickRigs/UI/Textures/Icons/T_CopyFile.T_CopyFile",
);

/// Picks a `.brv` file anywhere and adds its bricks to the open vehicle (`brv_files`). An entry of
/// the editor's File menu; no key by default.
pub static QUICK_IMPORT: Keybind = Keybind::file_menu(
    "EditorTweaks_QuickImportBrv",
    "Import .brv file",
    "Import a vehicle file (.brv).",
    &[],
    "/Game/BrickRigs/UI/Textures/Icons/T_ImportFile.T_ImportFile",
);

/// Goes to the editor mode where bricks are selected and edited, the game's own (`editor_modes`). A
/// button of the modes' row in the editor's bars, like the ones below; no key by default.
pub static MODE_SELECT: Keybind = Keybind::bar(
    "EditorTweaks_ModeSelect",
    "Select",
    "Select and edit bricks, as the game's editor does.",
    Icon::Game("/Game/BrickRigs/UI/Textures/Icons/T_Select.T_Select"),
);

/// Moves the selected bricks with the game's move mode, starting with its gizmo (`editor_modes`). No
/// key by default: the game's own, G, starts with the mouse.
pub static MODE_MOVE: Keybind = Keybind::bar(
    "EditorTweaks_ModeMove",
    "Move",
    "Move the selected bricks, starting with the gizmo.",
    Icon::Game("/Game/BrickRigs/UI/Textures/Icons/T_MoveSelection.T_MoveSelection"),
);

/// While moving bricks: they follow the mouse. No key by default: G switches between both.
pub static MOVE_MOUSE: Keybind = Keybind::bar(
    "EditorTweaks_MoveMouse",
    "Mouse",
    "Move the bricks with the mouse.",
    Icon::Game("/Game/BrickRigs/UI/Textures/Icons/T_MouseX.T_MouseX"),
);

/// While moving bricks: the gizmo moves them. No key by default, as for [`MOVE_MOUSE`].
pub static MOVE_GIZMO: Keybind = Keybind::bar(
    "EditorTweaks_MoveGizmo",
    "Gizmo",
    "Move or turn the bricks with the gizmo's handles.",
    Icon::Game("/Game/BrickRigs/UI/Textures/Icons/T_WorldSpace.T_WorldSpace"),
);

/// Goes to the Fast Edit mode (`brick_resize`). No key by default: [`FAST_EDIT_MODE`] toggles it.
pub static MODE_FAST_EDITING: Keybind = Keybind::bar(
    "EditorTweaks_ModeFastEditing",
    "Fast Edit",
    "Resize, move and shape bricks by dragging their faces, edges and corners.",
    Icon::Own,
);

/// In Fast Edit: dragging a brick's faces, edges and corners resizes it, a spinner's changes its
/// shape (`brick_resize`). A button of the modes' row, no key by default, like the next ones.
pub static SUBMODE_RESIZE: Keybind = Keybind::bar(
    "EditorTweaks_SubmodeResize",
    "Resize",
    "Drag a brick's faces, edges and corners to resize it (a spinner's to shape it).",
    Icon::Game("/Game/BrickRigs/UI/Textures/Icons/T_Edit.T_Edit"),
);

/// In Fast Edit: dragging a brick moves it with the selection, snapping and turning to match
/// (`brick_resize`).
pub static SUBMODE_MOVE: Keybind = Keybind::bar(
    "EditorTweaks_SubmodeMove",
    "Move",
    "Drag a brick to move it with the selected bricks: it snaps to other bricks and turns to match their faces and edges.",
    Icon::Game("/Game/BrickRigs/UI/Textures/Icons/T_MoveSelection.T_MoveSelection"),
);

/// In Fast Edit: a click on a piece of a brick, then on another, makes a brick spanning them
/// (`brick_resize::bridge_tool`).
pub static SUBMODE_BRIDGE: Keybind = Keybind::bar(
    "EditorTweaks_SubmodeBridge",
    "Bridge",
    "Click a corner, edge or face of a brick, then one of another: a new brick spans them (R: the next way).",
    Icon::Game("/Game/BrickRigs/UI/Textures/Icons/T_Add.T_Add"),
);

/// In Fast Edit: dragging a piece of a brick lays copies of it (or of the selection) out from it,
/// in a row, a grid or a ring (`brick_resize::array_tool`).
pub static SUBMODE_ARRAY: Keybind = Keybind::bar(
    "EditorTweaks_SubmodeArray",
    "Copy",
    "Drag a face of a brick for a row of copies, an edge for a grid, a corner for a grid facing you (Ctrl + wheel over a piece: spread, ring). The wheel during the drag: the gap or the count. Copies the selection if the brick is selected.",
    Icon::Game("/Game/BrickRigs/UI/Textures/Icons/T_Copy.T_Copy"),
);

/// In Fast Edit: makes and edits constraints, points and the lines and planes they make, which the
/// other tools keep what they drag on or turn it about (`brick_resize::constraint_tool`).
pub static SUBMODE_CONSTRAINTS: Keybind = Keybind::bar(
    "EditorTweaks_SubmodeConstraints",
    "Constraints",
    "Click points one after another, then press Enter: two make a line, more a plane, one a point to turn about. Ctrl + wheel over an edge or a face has a click make its whole line or plane. Click and drag points, or a constraint's icon, to move them; Delete deletes them, or drops the one you're making. Moving, resizing and copies go by them.",
    Icon::Game("/Game/BrickRigs/UI/Textures/Icons/T_Lock.T_Lock"),
);

/// Goes to the editor mode for how the vehicle works, which has nothing of its own yet
/// (`editor_modes`). No key by default.
pub static MODE_ENGINEERING: Keybind = Keybind::bar(
    "EditorTweaks_ModeEngineering",
    "Engineering",
    "Coming later: works like Select for now.",
    Icon::Game("/Game/BrickRigs/UI/Textures/Icons/T_Gear.T_Gear"),
);

/// The Tools section's keybinds (with coop's).
const TOOLS: &[&Keybind] = &[
    &EXPORT_MODEL,
    &SAVE_AND_COPY,
    &QUICK_IMPORT,
    &CAMERA_VIEW,
    &COOP_MENU,
];

/// Every keybind, by section, in the order the settings list them. The sections are the
/// changelog's headers (those having keys).
static SECTIONS: [Section; 7] = [
    Section {
        name: "IC_EditorTweaks_Modes",
        title: "Editor modes",
        keybinds: &[
            &MODE_FAST_EDITING,
            &MODE_SELECT,
            &MODE_MOVE,
            &MODE_ENGINEERING,
            &MOVE_MOUSE,
            &MOVE_GIZMO,
            &SUBMODE_RESIZE,
            &SUBMODE_MOVE,
            &SUBMODE_BRIDGE,
            &SUBMODE_ARRAY,
            &SUBMODE_CONSTRAINTS,
        ],
    },
    Section {
        name: "IC_EditorTweaks_FastEditing",
        title: "Fast editing",
        keybinds: &[
            &FAST_EDIT_MODE,
            &SNAP,
            &GAME_SNAPPING,
            &USE_MODELS,
            &USE_CONSTRAINTS,
            &POINT_KIND,
            &NEXT_WAY,
            &PREVIOUS_WAY,
            &ARRAY_MORE,
            &ARRAY_FEWER,
            &BOTH_WAYS,
            &LINE_POINT,
            &NEXT_ORIENTATION,
            &NEXT_SPINNER_VARIANT,
            &NEXT_SPINNER_SHAPE,
            &SLIDE_ALONG_LINE,
            &CLEAR_LINE,
            &TYPE_LENGTH,
            // `FAST_EDIT_SELECT` comes back with `brick_resize::DOUBLE_CLICK_SELECTS`.
            &COPY_LOOKS,
            &COPY_PROPERTIES,
        ],
    },
    Section {
        name: "IC_EditorTweaks_UserInterface",
        title: "User interface",
        keybinds: &[&KEEP_DRAGGING_SLIDERS, &EXTENDED_TOOLTIP],
    },
    Section {
        name: "IC_EditorTweaks_Building",
        title: "Classic building & movement",
        keybinds: &[&SLOW_MOVES, &SLOW_GIZMO_MOVES, &ORTHO_VIEW, &PAN_VIEW],
    },
    Section {
        name: "IC_EditorTweaks_Selection",
        title: "Selection",
        keybinds: &[&DRAG_SELECT, &ADD_TO_DRAG_SELECTION],
    },
    Section {
        name: "IC_EditorTweaks_References",
        title: "References",
        keybinds: &[&SHOW_MAP, &SHOW_REFERENCES, &LIGHTING],
    },
    Section {
        name: "IC_EditorTweaks_Tools",
        title: "Tools",
        keybinds: TOOLS,
    },
];

/// Keybinds shown together in the input settings, under `title`: a subcategory of ours.
struct Section {
    /// Its object's name.
    name: &'static str,
    title: &'static str,
    keybinds: &'static [&'static Keybind],
}

/// The keybinds of the editor menu, in its order.
pub fn menu_keybinds() -> impl Iterator<Item = &'static Keybind> {
    all().filter(|keybind| matches!(keybind.button, Some((Place::Menu, _))))
}

/// The keybinds added to the game's File menu, in their order there.
pub fn file_menu_keybinds() -> impl Iterator<Item = &'static Keybind> {
    all().filter(|keybind| matches!(keybind.button, Some((Place::FileMenu, _))))
}

/// The editor menu's category, once made (see [`menu_keybinds`]).
pub fn menu_category() -> Option<*mut UObjectBase> {
    match *OURS.lock().unwrap_or_else(PoisonError::into_inner) {
        Ours::Made { menu, .. } => Some(menu),
        _ => None,
    }
}

/// The game's input tables, ours among them, and the asset manager holding them, once ours is in.
/// Game thread only.
pub fn input_tables() -> Option<(&'static InputTables, *mut UObjectBase)> {
    let tables = TABLES.get()?;
    match *OURS.lock().unwrap_or_else(PoisonError::into_inner) {
        // SAFETY: our table is kept for the whole game, made inside the asset manager.
        Ours::Made { table, .. } => Some((tables, unsafe { (*table).outer_private }.cast_mut())),
        _ => None,
    }
}

/// Every keybind.
pub fn all() -> impl Iterator<Item = &'static Keybind> {
    SECTIONS
        .iter()
        .flat_map(|section| section.keybinds.iter().copied())
}

/// The game's category ours is listed after (the editor's bindings).
const EDITOR_CATEGORY: &str = "IC_BrickEditor";
/// Our category's name in the settings, and its object's.
const CATEGORY_LABEL: &str = "Editor tweaks (mod)";
const CATEGORY_NAME: &str = "IC_EditorTweaks";
const TABLE_NAME: &str = "EditorTweaksInputTable";
/// The editor menu's category: its name in the top bar and its object's (its icon is the mod's).
/// Not one of the settings' categories.
const MENU_LABEL: &str = crate::MENU_TITLE;
const MENU_NAME: &str = "IC_EditorTweaks_Menu";

/// Where a keybind's button is in the editor.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The mod's menu in the top bar.
    Menu,
    /// The game's File menu there.
    FileMenu,
    /// Only the bars, where a feature puts it (`editor_menu::set_mode_row`).
    Bar,
}

/// A button's icon.
#[derive(Clone, Copy)]
enum Icon {
    /// The texture at this path.
    Game(&'static str),
    /// The mod's (`game::own_icon`).
    Own,
}

impl Icon {
    /// Its texture's path. Game thread only, from the game's loading of its assets on.
    fn path(self) -> Result<FName, String> {
        match self {
            Self::Game(path) => kismet::string_to_name(path),
            Self::Own => own_icon::path(),
        }
    }
}

/// A key of the mod, which players can rebind in the game's input settings.
pub struct Keybind {
    /// The action's name: its row's in the input tables, which the game saves bindings under
    /// (`Input.ini`). Never rename: rebound keys would be lost.
    name: &'static str,
    /// What the input settings call it, and its description there.
    label: &'static str,
    description: &'static str,
    /// Its default keys: `FKey` names, after the modifier keys each needs (see [`DefaultKey`]).
    keys: &'static [&'static str],
    /// For one that's also a button of the editor's: where, and its icon.
    button: Option<(Place, Icon)>,
    /// The action's name, once in the game's input tables.
    action: OnceLock<FName>,
}

impl Keybind {
    const fn new(
        name: &'static str,
        label: &'static str,
        description: &'static str,
        keys: &'static [&'static str],
    ) -> Self {
        Self {
            name,
            label,
            description,
            keys,
            button: None,
            action: OnceLock::new(),
        }
    }

    /// A keybind that's also an entry of the editor menu, shown there with the texture at the path
    /// `icon`.
    const fn menu(
        name: &'static str,
        label: &'static str,
        description: &'static str,
        keys: &'static [&'static str],
        icon: &'static str,
    ) -> Self {
        Self {
            name,
            label,
            description,
            keys,
            button: Some((Place::Menu, Icon::Game(icon))),
            action: OnceLock::new(),
        }
    }

    /// A keybind that's also an entry of the game's File menu in the editor's top bar, shown there
    /// with the texture at the path `icon` (`editor_menu` adds it).
    const fn file_menu(
        name: &'static str,
        label: &'static str,
        description: &'static str,
        keys: &'static [&'static str],
        icon: &'static str,
    ) -> Self {
        Self {
            name,
            label,
            description,
            keys,
            button: Some((Place::FileMenu, Icon::Game(icon))),
            action: OnceLock::new(),
        }
    }

    /// An action made for a button of the editor's bars (`editor_menu::set_mode_row`), shown there
    /// with `icon`. No key by default.
    const fn bar(
        name: &'static str,
        label: &'static str,
        description: &'static str,
        icon: Icon,
    ) -> Self {
        Self {
            name,
            label,
            description,
            keys: &[],
            button: Some((Place::Bar, icon)),
            action: OnceLock::new(),
        }
    }

    /// [`Self::bar`] with default keys: a key that's also a button of the editor's bottom bar
    /// (`editor_menu::toggle_when`).
    const fn bar_keys(
        name: &'static str,
        label: &'static str,
        description: &'static str,
        keys: &'static [&'static str],
        icon: Icon,
    ) -> Self {
        Self {
            name,
            label,
            description,
            keys,
            button: Some((Place::Bar, icon)),
            action: OnceLock::new(),
        }
    }

    /// Whether it's also a button of the editor's, which `editor_menu` runs.
    pub fn is_button(&self) -> bool {
        self.button.is_some()
    }

    /// Its action's name in the game's input tables, once it's there.
    pub fn action(&self) -> Option<FName> {
        self.action.get().copied()
    }

    /// Whether it's held right now: one of the keys it's bound to in the game's input settings,
    /// with the modifier keys that binding needs (others may be held too). Its default keys if the
    /// bindings can't be read. Game thread only (ticks, input handlers, timers).
    pub fn is_held(&self) -> bool {
        match self.bound_held() {
            Some(held) => held,
            None => self
                .keys
                .iter()
                .map(|key| DefaultKey::parse(key))
                .any(|key| modifiers_held(&key.modifiers) && key_held(key.key)),
        }
    }

    /// Whether a press of the key Unreal calls `name`, with the modifier keys held now, is a press
    /// of it (others may be held too). By its default keys if the bindings can't be read. Game
    /// thread only.
    pub fn is_pressed_by(&self, name: &str) -> bool {
        let pressed_by = |key: &str, modifiers: &Modifiers| {
            click_swap::pressed_for(key) == name && modifiers_held(modifiers)
        };
        let bound = (|| {
            let action = *self.action.get()?;
            let players = PLAYERS.get()?;
            // SAFETY: on the game thread, per the contract; the input is the local player's.
            unsafe {
                let input = players.local()?;
                let mut pressed = false;
                players.chords(input, action, |chord| {
                    let modifiers = Modifiers {
                        shift: chord.shift,
                        ctrl: chord.ctrl,
                        alt: chord.alt,
                        cmd: chord.cmd,
                    };
                    let key = chord.key.to_string();
                    pressed |= pressed_by(&key, &modifiers)
                        && !key_combos::is_covered(&key, key_combos::needs(&chord));
                });
                Some(pressed)
            }
        })();
        bound.unwrap_or_else(|| {
            self.keys
                .iter()
                .map(|key| DefaultKey::parse(key))
                .any(|key| pressed_by(key.key, &key.modifiers))
        })
    }

    /// The key it's bound to, for people: its first binding, e.g. "Shift" or "Ctrl+Q" (its first
    /// default key if the bindings can't be read). Game thread only.
    pub fn key_label(&self) -> String {
        self.first_bound().unwrap_or_else(|| {
            let key = DefaultKey::parse(self.keys.first().copied().unwrap_or_default());
            chord_label(key.key, &key.modifiers)
        })
    }

    /// [`Self::key_label`] of its first binding, if the bindings can be read.
    fn first_bound(&self) -> Option<String> {
        let action = *self.action.get()?;
        let players = PLAYERS.get()?;
        // SAFETY: on the game thread, per `key_label`'s contract; the input is the local player's.
        unsafe {
            let input = players.local()?;
            let mut first = None;
            players.chords(input, action, |chord| {
                if first.is_none() {
                    let modifiers = Modifiers {
                        shift: chord.shift,
                        ctrl: chord.ctrl,
                        alt: chord.alt,
                        cmd: chord.cmd,
                    };
                    first = Some(chord_label(&chord.key.to_string(), &modifiers));
                }
            });
            first
        }
    }

    /// Whether a key it's bound to is held, if the bindings can be read.
    fn bound_held(&self) -> Option<bool> {
        let action = *self.action.get()?;
        let players = PLAYERS.get()?;
        // SAFETY: on the game thread, per `is_held`'s contract; the input is the local player's.
        unsafe {
            let input = players.local()?;
            let mut held = false;
            players.chords(input, action, |chord| held |= is_chord_held(&chord));
            Some(held)
        }
    }
}

/// Tells the keyboard state that the game's viewport got `event` for `key`, a key of the player's
/// input (called by the hooked `UPlayerInput::InputKey`): keys a focused text box takes never get
/// here, so they don't count as held (see `platform::keyboard`).
///
/// # Safety
/// `key` must be a valid name (of the live name pool).
pub unsafe fn key_delivered(key: &FName, event: i32) {
    let down = match event {
        player_input::PRESSED | player_input::REPEAT | player_input::DOUBLE_CLICK => true,
        player_input::RELEASED => false,
        // Axes (the mouse's movement, ...): no key.
        _ => return,
    };
    // SAFETY: per the contract.
    let name = unsafe { reflection::name_text(key) };
    if let Some(key) = keyboard::virtual_key(&name) {
        keyboard::key_delivered(key, down);
    }
}

/// Whether `chord`'s key and the modifier keys it needs are held, the key not for a combination
/// covering it (`key_combos`).
fn is_chord_held(chord: &Chord) -> bool {
    let modifiers = Modifiers {
        shift: chord.shift,
        ctrl: chord.ctrl,
        alt: chord.alt,
        cmd: chord.cmd,
    };
    let key = chord.key.to_string();
    modifiers_held(&modifiers)
        && key_held(&key)
        && !key_combos::is_covered(&key, key_combos::needs(chord))
}

/// A key Unreal calls `key` with the modifier keys `modifiers`, for people: "Ctrl+Left Mouse
/// Button", "Shift" (either side's).
fn chord_label(key: &str, modifiers: &Modifiers) -> String {
    let mut label = String::new();
    for (needed, name) in [
        (modifiers.ctrl, "Ctrl"),
        (modifiers.alt, "Alt"),
        (modifiers.shift, "Shift"),
        (modifiers.cmd, "Win"),
    ] {
        if needed {
            label += name;
            label.push('+');
        }
    }
    let side = key
        .strip_prefix("Left")
        .or_else(|| key.strip_prefix("Right"));
    let name = match side.unwrap_or(key) {
        "Shift" => "Shift",
        "Control" => "Ctrl",
        "Alt" => "Alt",
        "Command" => "Win",
        "SpaceBar" => "Space",
        _ => "",
    };
    if name.is_empty() {
        // Words apart: "RightMouseButton" is "Right Mouse Button".
        for (index, letter) in key.chars().enumerate() {
            if index > 0 && letter.is_uppercase() && !label.ends_with(' ') {
                label.push(' ');
            }
            label.push(letter);
        }
    } else {
        label += name;
    }
    label
}

/// Whether the modifier keys `needed` are held (others may be too).
fn modifiers_held(needed: &Modifiers) -> bool {
    (!needed.shift || keyboard::is_shift_down())
        && (!needed.ctrl || keyboard::is_control_down())
        && (!needed.alt || keyboard::is_alt_down())
        && (!needed.cmd || keyboard::is_command_down())
}

/// Whether the key Unreal calls `name` is held: with the mouse buttons swapped, a mouse button is the
/// other one.
fn key_held(name: &str) -> bool {
    let key = click_swap::pressed_for(name);
    keyboard::is_key_down(key).unwrap_or_else(|| {
        LOG_UNREADABLE_KEY.call_once(|| {
            log!("can't tell whether {key} is held: not a key of the keyboard or mouse")
        });
        false
    })
}

/// Modifier keys a key needs.
#[derive(Default)]
struct Modifiers {
    shift: bool,
    ctrl: bool,
    alt: bool,
    /// The Windows key.
    cmd: bool,
}

/// A default key as [`Keybind::new`] takes it: an `FKey` name after the modifier keys it needs,
/// e.g. `Ctrl+RightMouseButton` (`Shift+`, `Ctrl+`, `Alt+`, `Cmd+`).
struct DefaultKey<'a> {
    key: &'a str,
    modifiers: Modifiers,
}

impl<'a> DefaultKey<'a> {
    fn parse(text: &'a str) -> Self {
        let mut parsed = Self {
            key: text,
            modifiers: Modifiers::default(),
        };
        while let Some((modifier, rest)) = parsed.key.split_once('+') {
            let flag = match modifier {
                "Shift" => &mut parsed.modifiers.shift,
                "Ctrl" => &mut parsed.modifiers.ctrl,
                "Alt" => &mut parsed.modifiers.alt,
                "Cmd" => &mut parsed.modifiers.cmd,
                _ => break,
            };
            *flag = true;
            parsed.key = rest;
        }
        parsed
    }

    /// As the input tables take it (after engine init: names are made).
    fn chord(&self) -> Result<Chord, String> {
        Ok(Chord {
            key: kismet::string_to_name(self.key)?,
            shift: self.modifiers.shift,
            ctrl: self.modifiers.ctrl,
            alt: self.modifiers.alt,
            cmd: self.modifiers.cmd,
        })
    }
}

pub struct Keybinds;

static ORIGINAL_LOAD: OnceLock<LoadAssetLibrariesFn> = OnceLock::new();
/// Found at the first table load (reflection works from there on).
static TABLES: OnceLock<InputTables> = OnceLock::new();
/// Where the bindings are read from (after engine init).
static PLAYERS: OnceLock<PlayerInputs> = OnceLock::new();
static OURS: Mutex<Ours> = Mutex::new(Ours::NotYet);
static LOG_UNREADABLE_KEY: Once = Once::new();

/// Our table and categories, made once (the game keeps loaded tables).
#[derive(Clone, Copy)]
enum Ours {
    NotYet,
    Made {
        table: *mut UObjectBase,
        /// Our top category, which the game's list of them needs (subcategories aren't listed).
        category: *mut UObjectBase,
        /// The editor menu's category.
        menu: *mut UObjectBase,
    },
    /// Making them failed halfway: not tried again, the objects' names are taken.
    Failed,
}

// SAFETY: objects kept for the whole game (rooted); only used on the game thread.
unsafe impl Send for Ours {}

impl Feature for Keybinds {
    fn id(&self) -> &'static str {
        "keybinds"
    }

    fn on_load(&self) -> LoadResult {
        let target = input_table::LOAD_ASSET_LIBRARIES.resolve()?;
        // SAFETY: `target` is the start of LoadAssetLibraries, which `load_asset_libraries`
        // matches.
        unsafe {
            hook::install_typed(
                input_table::LOAD_ASSET_LIBRARIES.name,
                target,
                load_asset_libraries as LoadAssetLibrariesFn,
                &ORIGINAL_LOAD,
            )
        }
    }

    fn on_engine_init(&self) {
        match player_input::find() {
            Ok(players) => {
                let _ = PLAYERS.set(players);
            }
            Err(reason) => log!("rebound keys can't be read, the default keys apply: {reason}"),
        }
        let listed = all().all(|keybind| keybind.action.get().is_some());
        log!(
            "active{}",
            if listed {
                ""
            } else {
                " (not in the input settings yet)"
            }
        );
    }
}

unsafe extern "C" fn load_asset_libraries(manager: *mut UObjectBase, mode: u8) {
    let _span = timings::span("keybinds::load_asset_libraries");
    let Some(original) = ORIGINAL_LOAD.get() else {
        return;
    };
    // SAFETY: forwards the caller's arguments.
    unsafe {
        timings::game(input_table::LOAD_ASSET_LIBRARIES.name, || {
            original(manager, mode)
        })
    };
    // SAFETY: the asset manager the game just filled, on the game thread.
    if let Err(reason) = unsafe { add_ours(manager) } {
        log!("keybinds not in the input settings: {reason}");
    }
}

/// Adds our table and category to the lists the game just loaded, making them the first time.
///
/// # Safety
/// `manager` must be the live asset manager, its lists just loaded. Game thread only.
unsafe fn add_ours(manager: *mut UObjectBase) -> Result<(), String> {
    let tables = match TABLES.get() {
        Some(tables) => tables,
        None => {
            let found = InputTables::find()?;
            TABLES.get_or_init(|| found)
        }
    };
    // SAFETY: per the contract.
    unsafe {
        if tables.tables(manager).num <= 0 {
            // Unloaded (at shutdown).
            return Ok(());
        }
        let mut ours = OURS.lock().unwrap_or_else(PoisonError::into_inner);
        if let Ours::NotYet = *ours {
            *ours = match make(tables, manager) {
                Ok(made) => made,
                Err(MakeError::Retry(reason)) => return Err(reason),
                Err(MakeError::Final(reason)) => {
                    *ours = Ours::Failed;
                    return Err(reason);
                }
            };
        }
        if let Ours::Made {
            table, category, ..
        } = *ours
        {
            input_table::add_once(tables.tables(manager), table, None);
            let categories = tables.categories(manager);
            let editor = input_table::find_named(categories, EDITOR_CATEGORY);
            input_table::add_once(categories, category, editor);
        }
    }
    Ok(())
}

enum MakeError {
    /// Nothing made yet: try again at the next load.
    Retry(String),
    /// Objects made, but not finished.
    Final(String),
}

/// Our table, our categories and the rows.
///
/// # Safety
/// As for [`add_ours`].
unsafe fn make(tables: &InputTables, manager: *mut UObjectBase) -> Result<Ours, MakeError> {
    // Everything that can fail without leaving anything behind first.
    let prepared = prepare().map_err(MakeError::Retry)?;
    // SAFETY: per the contract; the names are new (made once), each subcategory's parent is our
    // live top category.
    unsafe {
        let category = tables
            .new_category(
                manager,
                prepared.category.name,
                &prepared.category.label,
                None,
                core::ptr::null_mut(),
                0,
            )
            .map_err(MakeError::Retry)?;
        let menu = tables
            .new_category(
                manager,
                prepared.menu.name,
                &prepared.menu.label,
                Some(prepared.menu_icon),
                core::ptr::null_mut(),
                0,
            )
            .map_err(MakeError::Final)?;
        let table = tables
            .new_table(manager, prepared.table_name)
            .map_err(MakeError::Final)?;
        for (place, (section, prepared)) in SECTIONS.iter().zip(&prepared.sections).enumerate() {
            let subcategory = tables
                .new_category(
                    manager,
                    prepared.category.name,
                    &prepared.category.label,
                    None,
                    category,
                    place as i32,
                )
                .map_err(|reason| MakeError::Final(format!("{}: {reason}", section.name)))?;
            for (order, (keybind, action)) in
                section.keybinds.iter().zip(&prepared.actions).enumerate()
            {
                let row = Action {
                    name: action.name,
                    label: &action.label,
                    description: &action.description,
                    keys: &action.keys,
                    order: order as i32,
                    menu_icon: action.menu_icon,
                };
                tables
                    .add_row(table, &row, subcategory)
                    .map_err(|reason| MakeError::Final(format!("{}: {reason}", keybind.name)))?;
                let _ = keybind.action.set(action.name);
            }
        }
        log!(
            "{} keybinds added to the input settings (category {CATEGORY_LABEL}, {} sections)",
            all().count(),
            SECTIONS.len()
        );
        Ok(Ours::Made {
            table,
            category,
            menu,
        })
    }
}

/// The names and texts our objects and rows need.
struct Prepared {
    table_name: FName,
    category: PreparedCategory,
    menu: PreparedCategory,
    menu_icon: FName,
    sections: Vec<PreparedSection>,
}

struct PreparedCategory {
    name: FName,
    label: Text,
}

struct PreparedSection {
    category: PreparedCategory,
    actions: Vec<PreparedAction>,
}

struct PreparedAction {
    name: FName,
    label: Text,
    description: Text,
    keys: Vec<Chord>,
    menu_icon: Option<FName>,
}

fn prepare() -> Result<Prepared, String> {
    let sections = SECTIONS
        .iter()
        .map(|section| {
            Ok(PreparedSection {
                category: prepare_category(section.name, section.title)?,
                actions: section
                    .keybinds
                    .iter()
                    .map(|keybind| prepare_action(keybind))
                    .collect::<Result<_, String>>()?,
            })
        })
        .collect::<Result<_, String>>()?;
    Ok(Prepared {
        table_name: kismet::string_to_name(TABLE_NAME)?,
        category: prepare_category(CATEGORY_NAME, CATEGORY_LABEL)?,
        menu: prepare_category(MENU_NAME, MENU_LABEL)?,
        menu_icon: own_icon::path()?,
        sections,
    })
}

fn prepare_category(name: &str, label: &str) -> Result<PreparedCategory, String> {
    Ok(PreparedCategory {
        name: kismet::string_to_name(name)?,
        label: kismet::string_to_text(label)?,
    })
}

fn prepare_action(keybind: &Keybind) -> Result<PreparedAction, String> {
    Ok(PreparedAction {
        name: kismet::string_to_name(keybind.name)?,
        label: kismet::string_to_text(keybind.label)?,
        description: kismet::string_to_text(keybind.description)?,
        keys: keybind
            .keys
            .iter()
            .map(|key| DefaultKey::parse(key).chord())
            .collect::<Result<_, String>>()?,
        menu_icon: keybind.button.map(|(_, icon)| icon.path()).transpose()?,
    })
}
