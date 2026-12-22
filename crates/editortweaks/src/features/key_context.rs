//! What gets the player's keys now, and which of the mod's keys do something: for `key_combos`,
//! which lets combinations cover keys alone, and `live_keys`, which tells `et.py keys`. Not a
//! feature itself.

use std::sync::OnceLock;

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::fname::FName;

use super::keybinds::{self, Keybind};
use super::{brick_resize, drag_select, editor_modes, gun_preview, ortho_view, slider_drag};
use crate::game::editor_actions::ActionTest;
use crate::game::editor_mode::{self, EditorModes, Moving};
use crate::game::input_help;
use crate::game::player_input::{self, PlayerInputs, ViewTargets};
use crate::game::reflection;
use crate::game::weak_object::WeakObject;

static CONTEXT: OnceLock<Result<KeyContext, String>> = OnceLock::new();
/// The start of `ExecuteAction`, looked up before it's hooked.
static EXECUTE: OnceLock<Result<usize, String>> = OnceLock::new();

pub struct KeyContext {
    pub players: PlayerInputs,
    view_targets: ViewTargets,
    modes: EditorModes,
    pub test: ActionTest,
}

/// Looks up the game's code, as the features load.
pub fn prepare() -> Result<(), String> {
    EXECUTE
        .get_or_init(|| {
            let execute = input_help::EXECUTE_ACTION.resolve()?;
            Ok(execute as usize)
        })
        .as_ref()
        .map(|_| ())
        .map_err(Clone::clone)
}

/// After [`prepare`] and engine init.
pub fn get() -> Result<&'static KeyContext, String> {
    let find = || {
        let execute = EXECUTE.get().ok_or("not loaded")?.clone()?;
        Ok(KeyContext {
            players: player_input::find()?,
            view_targets: player_input::view_targets()?,
            modes: editor_mode::find()?,
            test: ActionTest::find(execute as *const u8)?,
        })
    };
    CONTEXT.get_or_init(find).as_ref().map_err(Clone::clone)
}

/// The editor the player is in.
pub struct Editor {
    /// Its input component.
    input: *mut UObjectBase,
    pub now: Now,
}

impl KeyContext {
    /// The input components getting `input`'s keys, the first to get them first, down to one that
    /// keeps them from the rest. Those on their way out are left out (an actor destroyed since the
    /// last frame), and so are those that aren't the game's own (which have no actions).
    ///
    /// # Safety
    /// `input` must be the local player's input. Game thread only, outside of its input handling.
    pub unsafe fn stack(&self, input: *mut UObjectBase) -> Result<Vec<*mut UObjectBase>, String> {
        let base = reflection::find_class("BaseInputComponent")
            .ok_or("class BaseInputComponent not found")?;
        // SAFETY: per the contract; only live components are looked into.
        unsafe {
            let mut stack = self.players.stack(input)?;
            stack.reverse();
            let mut blocked = false;
            stack.retain(|&component| {
                if blocked || component.is_null() || WeakObject::new(component).get_live().is_none()
                {
                    return false;
                }
                blocked = self.players.blocks(component);
                reflection::is_a(component, base.cast())
            });
            Ok(stack)
        }
    }

    /// The editor, if the player is in it, with the components getting their keys.
    ///
    /// # Safety
    /// As for [`Self::stack`], `stack` being what it gave.
    pub unsafe fn editor(
        &self,
        input: *mut UObjectBase,
        stack: &[*mut UObjectBase],
    ) -> Option<Editor> {
        // SAFETY: per the contract.
        unsafe {
            let (component, editor) = stack
                .iter()
                .find_map(|&component| Some((component, self.modes.editor_of(component)?)))
                .filter(|_| self.view_targets.in_editor(input))?;
            Some(Editor {
                input: component,
                now: Now {
                    moving: self.modes.moving(editor),
                },
            })
        }
    }

    /// Whether `keybind` does something in `editor` now.
    ///
    /// # Safety
    /// `editor` must be what [`Self::editor`] gave just now. Game thread only.
    pub unsafe fn does_something(&self, keybind: &Keybind, editor: &Editor) -> bool {
        if keybind.is_button() {
            // SAFETY: per the contract; the name is our row's.
            return keybind
                .action()
                .is_some_and(|action| unsafe { self.is_enabled(editor.input, action) });
        }
        condition(keybind).is_none_or(|condition| (condition.holds)(&editor.now))
    }

    /// Whether `component` would do something if its action or axis `name` was used now.
    ///
    /// # Safety
    /// `component` must be a live input component of the game's. Game thread only.
    pub unsafe fn is_enabled(&self, component: *mut UObjectBase, name: FName) -> bool {
        // SAFETY: per the contract.
        unsafe { self.test.state(component, name).0 }
    }
}

/// What the editor is doing, looked up once for every key of the mod.
pub struct Now {
    pub moving: Option<Moving>,
}

impl Now {
    pub fn gizmo(&self) -> bool {
        matches!(self.moving, Some(Moving::ByGizmo | Moving::Precisely))
    }
}

/// When a key of the mod does something in the editor, if not always.
pub struct Condition {
    keybind: &'static Keybind,
    /// For people: "while fast editing".
    pub when: &'static str,
    holds: fn(&Now) -> bool,
}

/// Those of the keys that don't do something all the time. Buttons of the editor's aren't here: the
/// game asks whether they do (`editor_menu`), so does this.
static CONDITIONS: &[Condition] = &[
    Condition {
        keybind: &keybinds::FAST_EDIT_MODE,
        when: "in the editor, not moving bricks (a tap)",
        holds: |now| now.moving.is_none(),
    },
    Condition {
        keybind: &keybinds::GAME_SNAPPING,
        when: "in Fast Edit",
        holds: |_| brick_resize::is_fast_editing(),
    },
    Condition {
        keybind: &keybinds::NEXT_WAY,
        when: "in Fast Edit",
        holds: |_| brick_resize::is_fast_editing(),
    },
    Condition {
        keybind: &keybinds::PREVIOUS_WAY,
        when: "in Fast Edit",
        holds: |_| brick_resize::is_fast_editing(),
    },
    Condition {
        keybind: &keybinds::ARRAY_MORE,
        when: "while laying copies out in Fast Edit's Copy",
        holds: |_| brick_resize::takes_array_wheel(),
    },
    Condition {
        keybind: &keybinds::ARRAY_FEWER,
        when: "while laying copies out in Fast Edit's Copy",
        holds: |_| brick_resize::takes_array_wheel(),
    },
    Condition {
        keybind: &keybinds::BOTH_WAYS,
        when: "while resizing or laying copies out in Fast Edit",
        holds: |_| brick_resize::is_fast_editing() && brick_resize::is_dragging(),
    },
    Condition {
        keybind: &keybinds::NEXT_ORIENTATION,
        when: "while fast editing moved bricks, or in the Bridge submode",
        holds: |now| {
            brick_resize::is_fast_editing()
                && (now.moving.is_some()
                    || editor_modes::submode() == editor_modes::Submode::Bridge)
        },
    },
    Condition {
        keybind: &keybinds::POINT_KIND,
        when: "in Fast Edit's Constraints submode",
        holds: |now| {
            brick_resize::is_fast_editing()
                && now.moving.is_none()
                && editor_modes::submode() == editor_modes::Submode::Constraints
        },
    },
    Condition {
        keybind: &keybinds::USE_CONSTRAINTS,
        when: "in Fast Edit",
        holds: |_| brick_resize::is_fast_editing(),
    },
    Condition {
        keybind: &keybinds::NEXT_SPINNER_VARIANT,
        when: "while fast editing, over a spinner",
        holds: |now| {
            brick_resize::is_fast_editing()
                && now.moving.is_none()
                && editor_modes::submode() == editor_modes::Submode::Resize
        },
    },
    Condition {
        keybind: &keybinds::NEXT_SPINNER_SHAPE,
        when: "while fast editing, over a spinner",
        holds: |now| brick_resize::is_fast_editing() && now.moving.is_none(),
    },
    Condition {
        keybind: &keybinds::LINE_POINT,
        when: "while fast editing moved bricks with the gizmo showing",
        holds: |now| brick_resize::is_fast_editing() && now.gizmo(),
    },
    Condition {
        keybind: &keybinds::SLIDE_ALONG_LINE,
        when: "while fast editing moved bricks with the gizmo showing",
        holds: |now| brick_resize::is_fast_editing() && now.gizmo(),
    },
    Condition {
        keybind: &keybinds::CLEAR_LINE,
        when: "while moving bricks",
        holds: |now| now.moving.is_some(),
    },
    Condition {
        keybind: &keybinds::TYPE_LENGTH,
        when: "over a face while fast editing, with a line placed, with copies laid out, or while making a constraint",
        holds: |_| brick_resize::takes_typed_keys(),
    },
    Condition {
        keybind: &keybinds::COPY_LOOKS,
        when: "while fast editing, not moving bricks",
        holds: |now| brick_resize::is_fast_editing() && now.moving.is_none(),
    },
    Condition {
        keybind: &keybinds::COPY_PROPERTIES,
        when: "while fast editing, not moving bricks",
        holds: |now| brick_resize::is_fast_editing() && now.moving.is_none(),
    },
    Condition {
        keybind: &keybinds::DRAG_SELECT,
        when: "in the modes about bricks, not moving any",
        holds: |now| editor_modes::is_about_bricks() && now.moving.is_none(),
    },
    Condition {
        keybind: &keybinds::ADD_TO_DRAG_SELECTION,
        when: "while drawing a selection box",
        holds: |_| drag_select::dragging(),
    },
    Condition {
        keybind: &keybinds::SLOW_MOVES,
        when: "while moving bricks",
        holds: |now| now.moving.is_some(),
    },
    Condition {
        keybind: &keybinds::SLOW_GIZMO_MOVES,
        when: "while moving bricks by the gizmo",
        holds: Now::gizmo,
    },
    Condition {
        keybind: &keybinds::PAN_VIEW,
        when: "in the orthographic view",
        holds: |_| ortho_view::pivot_depth().is_some(),
    },
    Condition {
        keybind: &keybinds::KEEP_DRAGGING_SLIDERS,
        when: "while dragging a slider",
        holds: |_| slider_drag::is_dragging(),
    },
    Condition {
        keybind: &keybinds::EXTENDED_TOOLTIP,
        when: "while a shot preview's tooltip shows",
        holds: |_| gun_preview::tooltip_shows(),
    },
];

/// When `keybind` does something, if not always (a button of the editor's isn't told either).
pub fn condition(keybind: &Keybind) -> Option<&'static Condition> {
    CONDITIONS
        .iter()
        .find(|condition| core::ptr::eq(condition.keybind, keybind))
}
