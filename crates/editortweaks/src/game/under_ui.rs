//! A canvas over the whole 3D view and under all of the game's UI there: what's on it shows through
//! the editor's see-through panels, as the view itself does. The editor's own canvas
//! (`game::view_canvas`) lies between its panels: what's drawn there past its edges would cover
//! the panels, or has to be cut at them.
//!
//! The editor's widget is a child of a full-size canvas (`WBP_HUDContainer`'s `CanvasPanel_35`,
//! which its `AddHUDWidget` puts it on at the draw order 0; BRMK 1.11.6), found here by going up from
//! the editor's canvas: ours goes there too, drawn first. So it fades and goes away with the rest of
//! the game's UI. That canvas isn't scaled by the UI's scale, which is a scale box in the editor's
//! widget: ours is in a scale box set the same way (`UserSpecified`, filled), so both canvases' units
//! are the same size. It outlives the editor's widget (the container then shows another one), so it's
//! hidden when the editor goes ([`hide`]).
//!
//! All through reflection; see `docs/re/selection.md`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::uclass::{UClass, UStruct};

use crate::game::reflection::{self, Function, Getter, Parameters, SingleCall, put, take};
use crate::game::view_canvas::{self, ViewCanvas};
use crate::game::weak_object::WeakObject;
use crate::prelude::*;

/// Draw order of ours among the container's children (the editor's widget at 0).
const Z_ORDER: i32 = -1000;
/// How many widgets up the container's canvas is looked for (it's about 7 up).
const MOST_UP: usize = 32;
/// Scales nearer than this are the same.
const SAME_SCALE: f32 = 1e-3;
const BYTE_KINDS: &[&str] = &["ByteProperty", "EnumProperty"];

/// What it needs from the game.
struct Kit {
    view: ViewCanvas,
    /// `UPanelWidget* UWidget::GetParent()`.
    get_parent: Getter<*mut UObjectBase>,
    user_widget: *const UStruct,
    canvas: *const UClass,
    scale_box: *const UClass,
    /// `UPanelSlot* UPanelWidget::AddChild(UWidget* Content)`.
    add_child: Function,
    add_content: usize,
    add_result: usize,
    /// `UCanvasPanelSlot::SetAnchors(FAnchors InAnchors)`.
    set_anchors: SingleCall,
    /// `UScaleBox::SetStretch(EStretch::Type InStretch)`, `EStretch::UserSpecified`, and
    /// `SetUserSpecifiedScale(float InUserSpecifiedScale)`.
    set_stretch: SingleCall,
    user_specified: u8,
    set_scale: SingleCall,
    /// `UScaleBoxSlot::SetHorizontalAlignment(EHorizontalAlignment InHorizontalAlignment)` and
    /// `SetVerticalAlignment(EVerticalAlignment InVerticalAlignment)`, and their `Fill`s.
    set_horizontal: SingleCall,
    fill_across: u8,
    set_vertical: SingleCall,
    fill_down: u8,
}

// SAFETY: reflection records living as long as the game; only used on the game thread.
unsafe impl Send for Kit {}
unsafe impl Sync for Kit {}

/// Our canvas in a container.
struct Under {
    /// The editor's canvas it was last asked for, and the container's canvas it's on.
    editor_canvas: WeakObject,
    container: WeakObject,
    scale_box: WeakObject,
    slot: WeakObject,
    canvas: WeakObject,
    scale: f32,
    shown: bool,
}

// SAFETY: weak pointers to game objects, only used on the game thread.
unsafe impl Send for Under {}

static KIT: OnceLock<Option<Kit>> = OnceLock::new();
static UNDER: Mutex<Option<Under>> = Mutex::new(None);
/// Making it failed (logged): no more tries.
static FAILED: AtomicBool = AtomicBool::new(false);

fn find() -> Result<Kit, String> {
    let class = |name| reflection::find_class(name).ok_or(format!("class {name} not found"));
    let byte = |name: &'static str, entry: &str| -> Result<u8, String> {
        let value = reflection::enum_value(name, entry)?;
        u8::try_from(value).map_err(|_| format!("{entry} is {value}"))
    };
    let scale_box = class("ScaleBox")?;
    let box_slot = class("ScaleBoxSlot")?;
    let add_child = Function::find(class("PanelWidget")?, "AddChild")?;
    let byte_call = |class, name| SingleCall::find_only(class, name, BYTE_KINDS, 1);
    Ok(Kit {
        view: view_canvas::find()?,
        get_parent: Getter::find(class("Widget")?, "GetParent", "ObjectProperty")?,
        user_widget: class("UserWidget")?.cast(),
        canvas: class("CanvasPanel")?,
        add_content: add_child.parameter("Content", "ObjectProperty", 8)?,
        add_result: add_child.parameter("ReturnValue", "ObjectProperty", 8)?,
        add_child,
        set_anchors: SingleCall::find(
            class("CanvasPanelSlot")?,
            "SetAnchors",
            "InAnchors",
            "StructProperty",
            16,
        )?,
        set_stretch: byte_call(scale_box, "SetStretch")?,
        user_specified: byte("EStretch", "EStretch::UserSpecified")?,
        set_scale: SingleCall::find(
            scale_box,
            "SetUserSpecifiedScale",
            "InUserSpecifiedScale",
            "FloatProperty",
            4,
        )?,
        set_horizontal: byte_call(box_slot, "SetHorizontalAlignment")?,
        fill_across: byte("EHorizontalAlignment", "HAlign_Fill")?,
        set_vertical: byte_call(box_slot, "SetVerticalAlignment")?,
        fill_down: byte("EVerticalAlignment", "VAlign_Fill")?,
        scale_box,
    })
}

/// What it needs, looked for once (after engine init).
fn kit() -> Option<&'static Kit> {
    KIT.get_or_init(|| {
        find()
            .map_err(|reason| log!("what's drawn over the view stops at the panels: {reason}"))
            .ok()
    })
    .as_ref()
}

/// The canvas under the game's UI for `editor_canvas` (from [`ViewCanvas::panel`]), its units as big
/// as that one's; made the first time. `None` if it can't be: draw on `editor_canvas`.
///
/// # Safety
/// `editor_canvas` must be a live canvas panel of an editor widget on screen, `controller` its live
/// player controller. Game thread only.
pub unsafe fn canvas(
    editor_canvas: *mut UObjectBase,
    controller: *mut UObjectBase,
) -> Option<*mut UObjectBase> {
    if FAILED.load(Ordering::Relaxed) {
        return None;
    }
    let kit = kit()?;
    let mut kept = UNDER.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: per the contract; the widgets are live (`WeakObject::get`, or just made).
    unsafe {
        let known = kept.as_mut().filter(|under| {
            under.editor_canvas.is(editor_canvas)
                && under.editor_canvas.get().is_some()
                && under.is_alive()
        });
        if known.is_none() {
            let failed = |why: &str| {
                log!("what's drawn over the view stops at the panels: {why}");
                FAILED.store(true, Ordering::Relaxed);
            };
            let Some(container) = kit.container(editor_canvas) else {
                failed("the editor's widget is on no canvas");
                return None;
            };
            // The same container for a new editor widget: ours is still there.
            let on_it = kept.as_mut().filter(|under| {
                under.container.is(container) && under.container.get().is_some() && under.is_alive()
            });
            if let Some(under) = on_it {
                under.editor_canvas = WeakObject::new(editor_canvas);
            } else {
                if let Some(old) = kept.take().and_then(|under| under.scale_box.get()) {
                    kit.view.remove_widget(old);
                }
                *kept = kit.make(container, editor_canvas);
                if kept.is_none() {
                    failed("no canvas could be made");
                    return None;
                }
                log!("drawing over the view goes under the game's UI");
            }
        }
        let under = kept.as_mut()?;
        under.follow(kit, editor_canvas, controller);
        under.canvas.get()
    }
}

/// Hides the canvas: the editor is gone, or what it was asked for.
pub fn hide() {
    let mut kept = UNDER.lock().unwrap_or_else(PoisonError::into_inner);
    let (Some(under), Some(Some(kit))) = (kept.as_mut(), KIT.get()) else {
        return;
    };
    if core::mem::take(&mut under.shown)
        && let Some(scale_box) = under.scale_box.get()
    {
        // SAFETY: called on the game thread; the widget is live (`WeakObject::get`).
        unsafe { kit.view.hide_widget(scale_box) };
    }
}

impl Under {
    fn is_alive(&self) -> bool {
        [&self.scale_box, &self.slot, &self.canvas]
            .iter()
            .all(|widget| widget.get().is_some())
    }

    /// Shows it, its units as big as `editor_canvas`'s.
    ///
    /// # Safety
    /// As for [`canvas`]. Game thread only.
    unsafe fn follow(
        &mut self,
        kit: &Kit,
        editor_canvas: *mut UObjectBase,
        controller: *mut UObjectBase,
    ) {
        let (Some(scale_box), Some(slot), Some(container)) =
            (self.scale_box.get(), self.slot.get(), self.container.get())
        else {
            return;
        };
        // SAFETY: per the contract; the widgets are live (`WeakObject::get`).
        unsafe {
            let spaces = kit
                .view
                .space(editor_canvas, controller)
                .zip(kit.view.space(container, controller));
            if let Some((editor, container)) = spaces {
                let scale = editor.pixels_per_unit() / container.pixels_per_unit();
                if (scale - self.scale).abs() > SAME_SCALE {
                    self.scale = scale;
                    kit.set_scale.call(scale_box, scale);
                }
            }
            if !self.shown {
                self.shown = true;
                kit.view.show_widget(scale_box, slot, [0.0; 2]);
            }
        }
    }
}

impl Kit {
    /// The canvas the user widget holding `widget` is on, or one further up.
    ///
    /// # Safety
    /// `widget` must be a live widget in a user widget's tree. Game thread only.
    unsafe fn container(&self, widget: *mut UObjectBase) -> Option<*mut UObjectBase> {
        let mut widget = widget;
        for _ in 0..MOST_UP {
            // SAFETY: per the contract; parents and outers of live widgets are live.
            unsafe {
                let parent = self.get_parent.call(widget);
                if !parent.is_null() {
                    if reflection::is_a(parent, self.canvas.cast()) {
                        return Some(parent);
                    }
                    widget = parent;
                    continue;
                }
                // The top of its tree: on to the user widget the tree is in.
                let tree = (*widget).outer_private;
                if tree.is_null() {
                    break;
                }
                let owner: *mut UObjectBase = (*tree).outer_private.cast_mut().cast();
                if owner.is_null() || !reflection::is_a(owner, self.user_widget) {
                    break;
                }
                widget = owner;
            }
        }
        None
    }

    /// Makes ours on `container`, for `editor_canvas`; hidden.
    ///
    /// # Safety
    /// Both must be live canvas panels. Game thread only.
    unsafe fn make(
        &self,
        container: *mut UObjectBase,
        editor_canvas: *mut UObjectBase,
    ) -> Option<Under> {
        // SAFETY: per the contract; the widgets are live, just made in the container's tree, and
        // every call gets its parameters at their reflected offsets.
        unsafe {
            let scale_box = self.view.make(container, self.scale_box)?;
            let canvas = self.view.make(container, self.canvas)?;
            self.set_stretch.call(scale_box, self.user_specified);
            self.set_scale.call(scale_box, 1.0f32);
            let mut parameters = Parameters::new();
            put(&mut parameters, self.add_content, canvas);
            self.add_child.call(scale_box, &mut parameters);
            let inner: *mut UObjectBase = take(&parameters, self.add_result);
            if inner.is_null() {
                return None;
            }
            self.set_horizontal.call(inner, self.fill_across);
            self.set_vertical.call(inner, self.fill_down);
            let slot = self.view.add_widget(container, scale_box, Z_ORDER)?;
            // All of the container: from its top left to its bottom right, no margin.
            self.set_anchors.call(slot, [0.0f32, 0.0, 1.0, 1.0]);
            self.view.set_slot_size(slot, [0.0; 2]);
            Some(Under {
                editor_canvas: WeakObject::new(editor_canvas),
                container: WeakObject::new(container),
                scale_box: WeakObject::new(scale_box),
                slot: WeakObject::new(slot),
                canvas: WeakObject::new(canvas),
                scale: 1.0,
                shown: false,
            })
        }
    }
}
