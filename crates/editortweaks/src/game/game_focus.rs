//! Giving the keyboard back to the game's 3D view: `UWidgetBlueprintLibrary::SetFocusToGameViewport()`
//! (UMG, static), which moves every user's keyboard focus to the game's viewport widget, through
//! reflection.
//!
//! A widget with the keyboard focus gets keys before the game: the game's buttons keep it once
//! clicked, and then Enter and Space press that button again
//! (`UButtonWidgetBase::NativeOnKeyDown`, BRMK 0x43F030) instead of reaching the game (and the
//! mod's keys) until something else takes it. [`ViewKeyboard`] gives it back once the mouse is over
//! the view again.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use brickrust::ue::coreuobject::{EObjectFlags, GObjects, UObjectBase};
use brickrust::ue::uclass::{UClass, UStruct};

use crate::framework::timings;
use crate::game::reflection::{self, BoolFunction, Function, Parameters};
use crate::game::weak_object::WeakObject;
use crate::game::widget_hit::WidgetHits;
use crate::platform::cursor;
use crate::prelude::*;

/// What [`give_to_view`] calls.
struct GameFocus {
    function: Function,
    /// `WidgetBlueprintLibrary`'s default object, to call the static function on.
    library: *mut UObjectBase,
}

// SAFETY: a reflection record and a default object living as long as the game; only used on the
// game thread.
unsafe impl Send for GameFocus {}
unsafe impl Sync for GameFocus {}

static FOCUS: OnceLock<Option<GameFocus>> = OnceLock::new();

fn find() -> Result<GameFocus, String> {
    let library_class = reflection::find_class("WidgetBlueprintLibrary")
        .ok_or("class WidgetBlueprintLibrary not found")?;
    Ok(GameFocus {
        function: Function::find(library_class, "SetFocusToGameViewport")?,
        library: reflection::find_object(
            "Default__WidgetBlueprintLibrary",
            "WidgetBlueprintLibrary",
        )
        .ok_or("WidgetBlueprintLibrary's default object not found")?,
    })
}

/// Gives the keyboard focus to the game's 3D view, taking it from any widget (looked for the first
/// time; if the game doesn't offer it, that's logged once and nothing happens).
///
/// # Safety
/// After engine init. Game thread only.
pub unsafe fn give_to_view() {
    let focus = FOCUS.get_or_init(|| {
        find()
            .map_err(|reason| log!("the keyboard can't be given back to the 3D view: {reason}"))
            .ok()
    });
    if let Some(focus) = focus {
        // SAFETY: per the contract; a static function without parameters, on its class's default
        // object.
        unsafe { focus.function.call(focus.library, &mut Parameters::new()) };
    }
}

/// Unreal's text boxes: the typed text is in one of these, whatever widget of the game's it's in.
const TEXT_BOXES: [&str; 4] = [
    "EditableText",
    "EditableTextBox",
    "MultiLineEditableText",
    "MultiLineEditableTextBox",
];

/// How soon the text boxes may be gone through again (it looks at every object).
const LOOK_AGAIN: Duration = Duration::from_millis(500);

/// What [`ViewKeyboard`] asks.
struct Widgets {
    /// `bool UWidget::HasKeyboardFocus() const` and `HasFocusedDescendants() const`.
    has_focus: BoolFunction,
    has_focus_inside: BoolFunction,
    hits: WidgetHits,
    text_boxes: Vec<*const UClass>,
}

// SAFETY: reflection records and native classes living as long as the game; only used on the game
// thread.
unsafe impl Send for Widgets {}
unsafe impl Sync for Widgets {}

static WIDGETS: OnceLock<Option<Widgets>> = OnceLock::new();

fn find_widgets() -> Result<Widgets, String> {
    let widget = reflection::find_class("Widget").ok_or("class Widget not found")?;
    let text_boxes = TEXT_BOXES
        .into_iter()
        .map(|name| reflection::find_class(name).ok_or(format!("class {name} not found")))
        .collect::<Result<_, _>>()?;
    Ok(Widgets {
        has_focus: BoolFunction::find(widget, "HasKeyboardFocus")?,
        has_focus_inside: BoolFunction::find(widget, "HasFocusedDescendants")?,
        hits: WidgetHits::find()?,
        text_boxes,
    })
}

impl Widgets {
    /// Whether the keyboard goes to `widget` or something in it.
    ///
    /// # Safety
    /// `widget` must be a live widget. Game thread only.
    unsafe fn is_typed_into(&self, widget: *mut UObjectBase) -> bool {
        // SAFETY: per the contract.
        unsafe { self.has_focus.call(widget) || self.has_focus_inside.call(widget) }
    }

    /// The text box the keyboard goes to, if any. Looks through every object.
    ///
    /// # Safety
    /// Game thread only.
    unsafe fn typed_into(&self) -> Option<*mut UObjectBase> {
        let _span = timings::span("game_focus::typed_into");
        let templates = EObjectFlags::RF_ClassDefaultObject.union(EObjectFlags::RF_ArchetypeObject);
        // Objects of a class mostly come in runs: each class's parents are looked at once a run.
        let mut last: (*const UStruct, bool) = (core::ptr::null(), false);
        // SAFETY: on the game thread, GObjects slots hold live objects or null; candidates are
        // live widgets.
        unsafe {
            GObjects().iter().find(|&object| {
                if object.is_null() {
                    return false;
                }
                let class = reflection::class_of(object.cast());
                if class != last.0 {
                    let is_text_box = reflection::with_parents(class).any(|parent| {
                        self.text_boxes
                            .iter()
                            .any(|&text_box| core::ptr::eq(text_box.cast(), parent))
                    });
                    last = (class, is_text_box);
                }
                last.1
                    && !(*object).object_flags.intersects(templates)
                    && self.is_typed_into(object)
            })
        }
    }
}

/// Keeps the keyboard with the 3D view while the mouse is over it: a button of the editor's
/// clicked before doesn't get the view's keys. A text box being typed into keeps it.
pub struct ViewKeyboard {
    /// The text box last found typed into.
    typed_into: Option<WeakObject>,
    /// When the text boxes were last gone through.
    looked: Option<Instant>,
}

// SAFETY: a weak pointer to a game object, only used on the game thread.
unsafe impl Send for ViewKeyboard {}

impl ViewKeyboard {
    pub const fn new() -> Self {
        Self {
            typed_into: None,
            looked: None,
        }
    }

    /// Gives the keyboard back to the view if the mouse is over `view` (the canvas over it) while a
    /// widget of `editor_widget` (the editor's, which `view` is in) other than a text box has it.
    /// Every frame, while no mouse button is down.
    ///
    /// # Safety
    /// Both must be live widgets. Game thread only.
    pub unsafe fn keep(&mut self, editor_widget: *mut UObjectBase, view: *mut UObjectBase) {
        let widgets = WIDGETS.get_or_init(|| {
            find_widgets()
                .map_err(|reason| log!("a clicked button keeps Enter and Space: {reason}"))
                .ok()
        });
        let Some(widgets) = widgets else { return };
        // SAFETY: per the contract; the text box is live.
        unsafe {
            if !widgets.has_focus_inside.call(editor_widget) {
                self.typed_into = None;
                return;
            }
            if !cursor::position().is_some_and(|mouse| widgets.hits.contains(view, mouse)) {
                return;
            }
            let known = self.typed_into.as_ref().and_then(WeakObject::get_live);
            if known.is_some_and(|text_box| widgets.is_typed_into(text_box)) {
                return;
            }
            if self
                .looked
                .is_some_and(|looked| looked.elapsed() < LOOK_AGAIN)
            {
                return;
            }
            self.looked = Some(Instant::now());
            match widgets.typed_into() {
                Some(text_box) => self.typed_into = Some(WeakObject::new(text_box)),
                None => {
                    self.typed_into = None;
                    give_to_view();
                }
            }
        }
    }
}
