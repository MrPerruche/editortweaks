//! Boxes of ours over the editor's 3D view that look like the game's own: `UBrickBorder`s, which the
//! game draws its panels and buttons with, on the view's canvas (`game::view_canvas`). Used by the
//! axis gizmo (`features/axis_gizmo.rs`).
//!
//! A `UBrickBorder` (a `UBorder`) takes its brush from the UI style the player picked
//! (`UBrickUIStyle::BrushStyles`) by its brush style and state, read each time it's drawn (BRMK
//! 1.11.6 `GetBorderBrush` 0x3B8780), through the reflected `SetBrushStyle(EBrickUIBrushStyle)` and
//! `SetBrushState(EBrickUIBrushState)`: `Background` is the panels' see-through dark box, `Button`
//! the buttons' one with its black edge, `Focused` how a button looks under the mouse. Its color is
//! the style's for its `EBrickUIColorStyle`, or its own `BrushColor` for `Custom` (`GetBorderColor`,
//! 0x3B87E0), so a button can have any color. A letter in one is a `UBrickTextBlock`, with the
//! game's font (`SetTextStyle`, `SetColorStyle`). All through reflection.
//!
//! A border's padding is its UI style's too, for its `EBrickUIPaddingStyle` (`GetBorderPadding`,
//! 0x3B8850): 6 to 9.5 units a side by default, which leaves a small button less height than a line
//! of text, and a text that doesn't fit is put at the top of its room, so too low. Ours use `Custom`,
//! the border's own padding ([`letter_padding`]).

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::uclass::{UClass, UStruct};

use crate::game::kismet::{self, Texts};
use crate::game::reflection::{self, Function, Parameters, SingleCall, put, take};
use crate::game::text::Text;
use crate::game::ui_style::SetColorStyle;
use crate::game::view_canvas::{Border, ViewCanvas};

/// What a box looks like.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Look {
    /// The game's panels: a see-through box in the UI style's color.
    Panel,
    /// The game's buttons, in this color (linear, with alpha).
    Button([f32; 4]),
}

/// How far the middle of a button's face is from the button's, left and up: its picture (64x64
/// units) has the face from 1 to 59.5, the rest being its black edge, thicker at the right and bottom.
const FACE_SHIFT: f32 = 1.75;
/// How far a letter is drawn left of its text block's middle: the block has room for the text
/// style's shadow (2 units, see-through) at the right. The same room below makes up for the capitals
/// being lower than the middle of the font's line.
const LETTER_SHIFT: f32 = 1.0;
/// How far a letter's room goes past its button on every side, for the line's height to fit.
const LETTER_ROOM: f32 = 16.0;

/// The padding (left, top, right, bottom) that puts a letter in the middle of a button's face.
fn letter_padding() -> [f32; 4] {
    let across = LETTER_SHIFT - FACE_SHIFT;
    let down = -FACE_SHIFT;
    [
        across - LETTER_ROOM,
        down - LETTER_ROOM,
        -across - LETTER_ROOM,
        -down - LETTER_ROOM,
    ]
}

/// A reflected setter of one byte-sized enum.
struct ByteSetter(SingleCall);

impl ByteSetter {
    fn find(class: *const UClass, name: &'static str) -> Result<Self, String> {
        // `TEnumAsByte` is a byte property, an `enum class` an enum one.
        SingleCall::find_only(class, name, &["EnumProperty", "ByteProperty"], 1).map(Self)
    }
}

/// Makes the game's boxes (after engine init).
pub struct BrickBorders {
    border: *const UClass,
    text_block: *const UClass,
    set_brush_style: ByteSetter,
    panel: u8,
    button: u8,
    set_brush_state: ByteSetter,
    unfocused: u8,
    focused: u8,
    set_color_style: SetColorStyle,
    /// `EBrickUIColorStyle::Custom`: the border's own color.
    custom: u8,
    /// `UBorder::SetHorizontalAlignment`, `SetVerticalAlignment`: where its content goes.
    set_horizontal: ByteSetter,
    set_vertical: ByteSetter,
    middle: [u8; 2],
    set_padding_style: ByteSetter,
    /// `EBrickUIPaddingStyle::Custom`: the border's own padding.
    custom_padding: u8,
    /// `UBorder::SetPadding(FMargin InPadding)`.
    set_padding: SingleCall,
    /// `UContentWidget::SetContent(UWidget* Content)`, which returns the content's slot.
    set_content: Function,
    content: usize,
    content_slot: usize,
    /// The letters: `UTextBlock::SetText(FText InText)`, `UBrickTextBlock::SetTextStyle`,
    /// `SetColorStyle`.
    set_text: Function,
    text: usize,
    texts: Texts,
    set_text_style: ByteSetter,
    bold: u8,
    set_text_color: SetColorStyle,
    foreground: u8,
}

// SAFETY: reflection records living as long as the game; only used on the game thread.
unsafe impl Send for BrickBorders {}
unsafe impl Sync for BrickBorders {}

/// The game class `name`, checked to derive from the engine's `parent`.
fn derived_class(name: &'static str, parent: &'static str) -> Result<*const UClass, String> {
    let class = reflection::find_class(name).ok_or(format!("class {name} not found"))?;
    let base: *const UStruct = reflection::find_class(parent)
        .ok_or(format!("class {parent} not found"))?
        .cast();
    // SAFETY: live, linked classes found through reflection.
    if unsafe { reflection::with_parents(class.cast()).any(|found| found == base) } {
        Ok(class)
    } else {
        Err(format!("{name} isn't a {parent}"))
    }
}

pub fn find() -> Result<BrickBorders, String> {
    let border = derived_class("BrickBorder", "Border")?;
    let text_block = derived_class("BrickTextBlock", "TextBlock")?;
    let byte = |name: &'static str, entry: &str| -> Result<u8, String> {
        let value = reflection::enum_value(name, entry)?;
        u8::try_from(value).map_err(|_| format!("{entry} is {value}"))
    };
    let set_content = Function::find(border, "SetContent")?;
    let set_text = Function::find(text_block, "SetText")?;
    Ok(BrickBorders {
        set_brush_style: ByteSetter::find(border, "SetBrushStyle")?,
        panel: byte("EBrickUIBrushStyle", "EBrickUIBrushStyle::Background")?,
        button: byte("EBrickUIBrushStyle", "EBrickUIBrushStyle::Button")?,
        set_brush_state: ByteSetter::find(border, "SetBrushState")?,
        unfocused: byte("EBrickUIBrushState", "EBrickUIBrushState::Default")?,
        focused: byte("EBrickUIBrushState", "EBrickUIBrushState::Focused")?,
        set_color_style: SetColorStyle::find(border)?,
        custom: byte("EBrickUIColorStyle", "EBrickUIColorStyle::Custom")?,
        set_horizontal: ByteSetter::find(border, "SetHorizontalAlignment")?,
        set_vertical: ByteSetter::find(border, "SetVerticalAlignment")?,
        middle: [
            byte("EHorizontalAlignment", "HAlign_Center")?,
            byte("EVerticalAlignment", "VAlign_Center")?,
        ],
        set_padding_style: ByteSetter::find(border, "SetPaddingStyle")?,
        custom_padding: byte("EBrickUIPaddingStyle", "EBrickUIPaddingStyle::Custom")?,
        set_padding: SingleCall::find(border, "SetPadding", "InPadding", "StructProperty", 16)?,
        content: set_content.parameter("Content", "ObjectProperty", 8)?,
        content_slot: set_content.parameter("ReturnValue", "ObjectProperty", 8)?,
        set_content,
        text: set_text.parameter("InText", "TextProperty", size_of::<Text>() as i32)?,
        set_text,
        texts: kismet::texts()?,
        set_text_style: ByteSetter::find(text_block, "SetTextStyle")?,
        bold: byte("EBrickUITextStyle", "EBrickUITextStyle::Bold")?,
        set_text_color: SetColorStyle::find(text_block)?,
        foreground: byte("EBrickUIColorStyle", "EBrickUIColorStyle::Foreground")?,
        border,
        text_block,
    })
}

impl BrickBorders {
    /// The text style of labels (an `EBrickUITextStyle`, see [`Self::make_label`]).
    pub fn label_style(&self) -> u8 {
        self.bold
    }

    /// A new box looking like `look` on `panel` (from [`ViewCanvas::panel`]), with `letter` (if
    /// any) in its middle, hidden until placed.
    ///
    /// # Safety
    /// `panel` must be a live canvas panel of an editor widget. Game thread only.
    pub unsafe fn add(
        &self,
        canvas: &ViewCanvas,
        panel: *mut UObjectBase,
        look: Look,
        letter: Option<&str>,
    ) -> Option<Border> {
        // SAFETY: per the contract; the new border is live, and each setter was found on its class.
        unsafe {
            let border = canvas.make(panel, self.border)?;
            match look {
                Look::Panel => self.set_brush_style.0.call(border, self.panel),
                Look::Button(color) => {
                    self.set_brush_style.0.call(border, self.button);
                    self.set_color_style.call(border.cast(), self.custom);
                    canvas.set_brush_color(border, color);
                }
            }
            if let Some(letter) = letter {
                self.put_letter(canvas, panel, border, letter)?;
            }
            canvas.add_made_border(panel, border)
        }
    }

    /// Puts a text block reading `letter` in the middle of the button `border`; `None` if it couldn't.
    ///
    /// # Safety
    /// `panel` as for [`Self::add`], `border` a live, empty border made with [`Self::add`], not on
    /// a panel yet. Game thread only.
    unsafe fn put_letter(
        &self,
        canvas: &ViewCanvas,
        panel: *mut UObjectBase,
        border: *mut UObjectBase,
        letter: &str,
    ) -> Option<()> {
        // SAFETY: per the contract; the new text block is live, and each call gets its parameters
        // at their reflected offsets. `SetText` copies the text and ProcessEvent doesn't destroy
        // it, so it's released after.
        unsafe {
            let block = canvas.make(panel, self.text_block)?;
            self.set_text_style.0.call(block, self.bold);
            self.set_text_color.call(block.cast(), self.foreground);
            let mut parameters = Parameters::new();
            put(&mut parameters, self.text, self.texts.text(letter));
            self.set_text.call(block, &mut parameters);
            take::<Text>(&parameters, self.text).release();

            // Before the content comes in: its slot copies them.
            self.set_padding_style.0.call(border, self.custom_padding);
            self.set_padding.call(border, letter_padding());
            self.set_horizontal.0.call(border, self.middle[0]);
            self.set_vertical.0.call(border, self.middle[1]);
            let mut parameters = Parameters::new();
            put(&mut parameters, self.content, block);
            self.set_content.call(border, &mut parameters);
            let slot: *mut UObjectBase = take(&parameters, self.content_slot);
            (!slot.is_null()).then_some(())
        }
    }

    /// A new box like the game's panels holding a text in the game's font, in the UI style's color
    /// `color_style` (an `EBrickUIColorStyle`), `padding` (left, top, right, bottom) around it:
    /// the box and its text block (a `UBrickTextBlock`, a `UTextBlock`), not on `panel` yet (add
    /// the box with [`ViewCanvas::add_widget`]).
    ///
    /// # Safety
    /// `panel` must be a live canvas panel of an editor widget. Game thread only.
    pub unsafe fn make_label(
        &self,
        canvas: &ViewCanvas,
        panel: *mut UObjectBase,
        color_style: u8,
        padding: [f32; 4],
    ) -> Option<(*mut UObjectBase, *mut UObjectBase)> {
        // SAFETY: per the contract; the new border and text block are live, and each setter was
        // found on its class.
        unsafe {
            let block = canvas.make(panel, self.text_block)?;
            self.set_text_style.0.call(block, self.bold);
            self.set_text_color.call(block.cast(), color_style);
            let border = self.make_box(canvas, panel, block, padding)?;
            Some((border, block))
        }
    }

    /// A new box like the game's panels holding the widget `content`, `padding` (left, top, right,
    /// bottom) around it, not on `panel` yet (add it with [`ViewCanvas::add_widget`]).
    ///
    /// # Safety
    /// `panel` must be a live canvas panel of an editor widget, `content` a live widget in nothing
    /// yet. Game thread only.
    pub unsafe fn make_box(
        &self,
        canvas: &ViewCanvas,
        panel: *mut UObjectBase,
        content: *mut UObjectBase,
        padding: [f32; 4],
    ) -> Option<*mut UObjectBase> {
        // SAFETY: per the contract; the new border is live, and each setter was found on its class.
        unsafe {
            let border = canvas.make(panel, self.border)?;
            self.set_brush_style.0.call(border, self.panel);
            // Before the content comes in: its slot copies them.
            self.set_padding_style.0.call(border, self.custom_padding);
            self.set_padding.call(border, padding);
            self.set_horizontal.0.call(border, self.middle[0]);
            self.set_vertical.0.call(border, self.middle[1]);
            let mut parameters = Parameters::new();
            put(&mut parameters, self.content, content);
            self.set_content.call(border, &mut parameters);
            let slot: *mut UObjectBase = take(&parameters, self.content_slot);
            (!slot.is_null()).then_some(border)
        }
    }

    /// Makes `border` (from [`Self::add`]) look like one of the game's buttons under the mouse, or
    /// not.
    ///
    /// # Safety
    /// Game thread only.
    pub unsafe fn set_focused(&self, border: &Border, focused: bool) {
        if let Some(widget) = border.widget() {
            let state = if focused {
                self.focused
            } else {
                self.unfocused
            };
            // SAFETY: per the contract; the widget is a live `UBrickBorder`.
            unsafe { self.set_brush_state.0.call(widget, state) };
        }
    }
}
