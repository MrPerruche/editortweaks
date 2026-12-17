//! Moving the editor's bottom bar up, right under the top one.
//!
//! `WBP_BrickEditor` has both bars and the 3D view between them in one vertical box (`docs/re/
//! editor-menu.md`, "Where the bars are"): `TopDashboard`, `ViewportCanvasPanel` (which fills),
//! `BottomDashboard`. UMG only adds to the end of a box, so the view is taken out and added again:
//! it comes last, and the bars are together. The box spaces its children itself.
//!
//! Taken out, the view's Slate widgets are freed, with those of what's on it (the chat, the input
//! help, the mod's own boxes), and made again when it's added: what the game does to the chat and
//! the input help whenever it moves them from the game's screen to the editor's. The `UWidget`s stay
//! the same, kept by the editor's widget tree.

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::uclass::UClass;

use crate::game::reflection::{self, Function, Getter, Parameters, SingleCall};

/// What moving the bar needs (after engine init).
pub struct Bars {
    /// `UPanelWidget* UWidget::GetParent()`.
    parent: Getter<*mut UObjectBase>,
    /// Offset of `UWidget::Slot`.
    slot: usize,
    /// `VerticalBox`, `VerticalBoxSlot` and `CanvasPanel`.
    vertical_box: *const UClass,
    vertical_slot: *const UClass,
    canvas: *const UClass,
    /// `int32 UPanelWidget::GetChildrenCount()` and `UWidget* GetChildAt(int32 Index)`.
    count: Getter<i32>,
    child_at: Function,
    child_index: usize,
    child_result: usize,
    /// `bool UPanelWidget::RemoveChild(UWidget* Content)`.
    remove: Function,
    remove_content: usize,
    /// `UVerticalBoxSlot* UVerticalBox::AddChildToVerticalBox(UWidget* Content)`.
    add: Function,
    add_content: usize,
    add_result: usize,
    /// Offset of `UVerticalBoxSlot::Size` (`FSlateChildSize`: a share of what's left, and whether
    /// it fills or is as high as it needs), and `SetSize(InSize)`.
    size: usize,
    set_size: SingleCall,
}

// SAFETY: reflection records living as long as the game; only used on the game thread.
unsafe impl Send for Bars {}
unsafe impl Sync for Bars {}

/// `FSlateChildSize`'s size.
const CHILD_SIZE: i32 = 8;

pub fn find() -> Result<Bars, String> {
    let class = |name| reflection::find_class(name).ok_or(format!("class {name} not found"));
    let widget = class("Widget")?;
    let panel = class("PanelWidget")?;
    let vertical_box = class("VerticalBox")?;
    let vertical_slot = class("VerticalBoxSlot")?;
    let child_at = Function::find(panel, "GetChildAt")?;
    let remove = Function::find(panel, "RemoveChild")?;
    let add = Function::find(vertical_box, "AddChildToVerticalBox")?;
    Ok(Bars {
        parent: Getter::find(widget, "GetParent", "ObjectProperty")?,
        slot: reflection::field_offset(widget, "Slot", "ObjectProperty", 8)?,
        vertical_box,
        vertical_slot,
        canvas: class("CanvasPanel")?,
        count: Getter::find(panel, "GetChildrenCount", "IntProperty")?,
        child_index: child_at.parameter("Index", "IntProperty", 4)?,
        child_result: child_at.parameter("ReturnValue", "ObjectProperty", 8)?,
        child_at,
        remove_content: remove.parameter("Content", "ObjectProperty", 8)?,
        remove,
        add_content: add.parameter("Content", "ObjectProperty", 8)?,
        add_result: add.parameter("ReturnValue", "ObjectProperty", 8)?,
        add,
        size: reflection::field_offset(vertical_slot, "Size", "StructProperty", CHILD_SIZE)?,
        set_size: SingleCall::find(
            vertical_slot,
            "SetSize",
            "InSize",
            "StructProperty",
            CHILD_SIZE,
        )?,
    })
}

/// Where the bottom bar is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    /// Moved up by this call.
    Moved,
    /// Not in the box yet: try again later.
    NotYet,
}

impl Bars {
    /// Moves `bar` (the editor's bottom bar) above the 3D view. Nothing changes if the box isn't as
    /// the game makes it, with the view just before the bar, which comes last.
    ///
    /// # Safety
    /// `bar` must be a live widget, with no widget being made or listing its own (e.g. from the
    /// editor's tick). Game thread only.
    pub unsafe fn move_up(&self, bar: *mut UObjectBase) -> Result<Place, String> {
        // SAFETY: per the contract; each object is checked to be of the class whose functions and
        // fields are used. The view stays alive out of the box: the editor's widget tree has it.
        unsafe {
            let parent = self.parent.call(bar);
            if parent.is_null() {
                return Ok(Place::NotYet);
            }
            if !reflection::is_a(parent, self.vertical_box.cast()) {
                return Err("the bottom bar isn't in a vertical box".into());
            }
            let count = self.count.call(parent);
            if count < 2 || self.child(parent, count - 1) != bar {
                return Err(format!("the bottom bar isn't the last of its {count} rows"));
            }
            let view = self.child(parent, count - 2);
            if view.is_null() || !reflection::is_a(view, self.canvas.cast()) {
                return Err("the 3D view isn't just above the bottom bar".into());
            }
            let slot = self.slot_of(view).ok_or("the 3D view has no slot")?;
            let size = slot.cast::<u8>().add(self.size).cast::<[u8; 8]>().read();

            let mut parameters = Parameters::new();
            reflection::put(&mut parameters, self.remove_content, view);
            self.remove.call(parent, &mut parameters);
            let mut parameters = Parameters::new();
            reflection::put(&mut parameters, self.add_content, view);
            self.add.call(parent, &mut parameters);
            let slot: *mut UObjectBase = reflection::take(&parameters, self.add_result);
            if slot.is_null() {
                return Err("the 3D view wasn't added again".into());
            }
            self.set_size.call(slot, size);
        }
        Ok(Place::Moved)
    }

    /// The child of `panel` at `index`, or null.
    ///
    /// # Safety
    /// `panel` must be a live panel widget. Game thread only.
    unsafe fn child(&self, panel: *mut UObjectBase, index: i32) -> *mut UObjectBase {
        let mut parameters = Parameters::new();
        // SAFETY: per the contract; parameters at their reflected offsets.
        unsafe {
            reflection::put(&mut parameters, self.child_index, index);
            self.child_at.call(panel, &mut parameters);
            reflection::take(&parameters, self.child_result)
        }
    }

    /// `widget`'s slot, if it's in a vertical box.
    ///
    /// # Safety
    /// `widget` must be a live widget. Game thread only.
    unsafe fn slot_of(&self, widget: *mut UObjectBase) -> Option<*mut UObjectBase> {
        // SAFETY: per the contract; `Slot` is an object pointer of widgets.
        unsafe {
            let slot = widget
                .cast::<u8>()
                .add(self.slot)
                .cast::<*mut UObjectBase>()
                .read();
            (!slot.is_null() && reflection::is_a(slot, self.vertical_slot.cast())).then_some(slot)
        }
    }
}
