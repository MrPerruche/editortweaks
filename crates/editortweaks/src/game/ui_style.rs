//! The game's UI color styles (`EBrickUIColorStyle`): every Brick Rigs widget picks its colors by
//! style, not by color. Entries (BRMK 1.11.6 enum params): Default 0, Selected 1, Foreground 2,
//! Highlight 3, Positive 4, Negative 5, Neutral 6, Custom 7. The game marks warnings in its menus
//! with `Highlight` (see `docs/re/property-panel.md`).
//!
//! Buttons (`UButtonWidgetBase`, which sliders derive from) keep theirs in the reflected
//! `ColorStyle` (+0x278 in game 1.11.7, +0x410 in BRMK) and restyle themselves through the
//! reflected `SetColorStyle(EBrickUIColorStyle)` (BRMK 0x44EEB0: stores it, then
//! `UpdateButtonStyleInternal`). A slider passes it on to its fill (`FillBorder`) and text box.
//!
//! The colors themselves come from the UI style the player picked (Options > Interface): a
//! Blueprint class of `UBrickUIStyle` (`BP_UIStyle_Default`, `_Blue`, `_Orange`, ...) named by the
//! reflected `UBrickUserSettings::UIStyle` (BRMK +0x260, read by `GetUIStyle`, 0xB6A10), whose
//! default object holds them in the reflected `ColorStyles` (an `FLinearColor` per style, by
//! `EBrickUIColorStyle`). The default style's (BRMK content): Default (0.065, 0.068, 0.082),
//! Selected 0.3 gray, Foreground 0.847 gray, Highlight (0.791, 0.258, 0.03) orange, Positive green,
//! Negative red, Neutral 0.847 gray.

use core::ffi::c_void;

use brickrust::ue::coreuobject::UObjectBase;
use brickrust::ue::uclass::{UClass, UFunction, UStruct};

use crate::game::reflection::{self, Getter, Parameters};

/// The default style's `Highlight` color, for when no style is found (linear, with alpha).
pub const DEFAULT_HIGHLIGHT: [f32; 4] = [0.791, 0.258, 0.03, 1.0];

/// Styles by name, looked up in the reflected enum.
#[derive(Clone, Copy, Debug)]
pub struct ColorStyleValues {
    pub default: u8,
    pub highlight: u8,
    #[cfg_attr(not(feature = "vehicle-menu"), allow(dead_code))]
    pub positive: u8,
    pub negative: u8,
    pub foreground: u8,
}

pub fn color_style_values() -> Result<ColorStyleValues, String> {
    let value = |entry: &str| -> Result<u8, String> {
        let value = reflection::enum_value("EBrickUIColorStyle", entry)?;
        u8::try_from(value).map_err(|_| format!("{entry} is {value}"))
    };
    Ok(ColorStyleValues {
        default: value("EBrickUIColorStyle::Default")?,
        highlight: value("EBrickUIColorStyle::Highlight")?,
        positive: value("EBrickUIColorStyle::Positive")?,
        negative: value("EBrickUIColorStyle::Negative")?,
        foreground: value("EBrickUIColorStyle::Foreground")?,
    })
}

/// A class's reflected `SetColorStyle(EBrickUIColorStyle)`, e.g. `UButtonWidgetBase`'s or
/// `UMenuButtonWidget`'s (a menu button isn't a `UButtonWidgetBase`, it holds one).
pub struct SetColorStyle {
    function: *const UFunction,
    /// Offset of its parameter.
    parameter: usize,
}

// SAFETY: reflection records live as long as the game; only used on the game thread.
unsafe impl Send for SetColorStyle {}
unsafe impl Sync for SetColorStyle {}

impl SetColorStyle {
    pub fn find(class: *const UClass) -> Result<Self, String> {
        let function = reflection::find_function(class, "SetColorStyle")?;
        // SAFETY: a live function record; its only parameter is the new style.
        let parameter = unsafe {
            let mut parameters = reflection::properties(function.cast());
            match (parameters.next(), parameters.next()) {
                (Some(style), None)
                    if (reflection::is_kind(style, "EnumProperty")
                        || reflection::is_kind(style, "ByteProperty"))
                        && (*style).element_size == 1
                        && Parameters::fit(function) =>
                {
                    (*style).offset_internal as usize
                }
                _ => return Err("SetColorStyle: unexpected parameters".into()),
            }
        };
        Ok(Self {
            function,
            parameter,
        })
    }

    /// Restyles `object`.
    ///
    /// # Safety
    /// `object` must be a live object of the class (or a subclass) this was found on. Game thread
    /// only.
    pub unsafe fn call(&self, object: *mut c_void, style: u8) {
        let mut parameters = Parameters::new();
        // SAFETY: per the contract; the one-byte parameter lies within the checked parameter size.
        unsafe {
            parameters.as_mut_ptr().add(self.parameter).write(style);
            reflection::call(
                object.cast::<UObjectBase>(),
                self.function,
                parameters.as_mut_ptr(),
            );
        }
    }
}

/// A button's color style: the reflected `ColorStyle` field and `SetColorStyle` function.
pub struct ButtonColorStyle {
    field: usize,
    set: SetColorStyle,
}

pub fn button_color_style() -> Result<ButtonColorStyle, String> {
    let class =
        reflection::find_class("ButtonWidgetBase").ok_or("class ButtonWidgetBase not found")?;
    // An enum field is an EnumProperty, or a ByteProperty for the older `TEnumAsByte`.
    let field = reflection::field_offset(class, "ColorStyle", "EnumProperty", 1)
        .or_else(|_| reflection::field_offset(class, "ColorStyle", "ByteProperty", 1))?;
    Ok(ButtonColorStyle {
        field,
        set: SetColorStyle::find(class)?,
    })
}

impl ButtonColorStyle {
    /// The button's current style.
    ///
    /// # Safety
    /// `button` must be a live `UButtonWidgetBase`.
    pub unsafe fn get(&self, button: *const c_void) -> u8 {
        // SAFETY: per the contract; the offset comes from the class's reflection data.
        unsafe { button.byte_add(self.field).cast::<u8>().read() }
    }

    /// Restyles the button (nothing happens if it already has `style`).
    ///
    /// # Safety
    /// `button` must be a live `UButtonWidgetBase`. Game thread only.
    pub unsafe fn set(&self, button: *mut c_void, style: u8) {
        // SAFETY: per the contract; `SetColorStyle` was found on `UButtonWidgetBase`.
        unsafe { self.set.call(button, style) }
    }
}

/// The colors of the UI style the player picked (after engine init).
pub struct ThemeColors {
    /// `UBrickUserSettings`' default object, to call its static functions on.
    settings_object: *mut UObjectBase,
    /// `static UBrickUserSettings* UBrickUserSettings::GetUserSettings()`.
    settings: Getter<*mut UObjectBase>,
    /// Offset of `UBrickUserSettings::UIStyle` (a `UClass*`).
    style_class: usize,
    /// `BrickUIStyle`, which the picked class must derive from (as `GetUIStyle` checks).
    style: *const UStruct,
    /// Offset of `UBrickUIStyle::ColorStyles`, and how many it holds.
    colors: usize,
    count: usize,
}

// SAFETY: reflection records and the settings' default object live as long as the game; only used
// on the game thread.
unsafe impl Send for ThemeColors {}
unsafe impl Sync for ThemeColors {}

pub fn theme_colors() -> Result<ThemeColors, String> {
    let class = |name| reflection::find_class(name).ok_or(format!("class {name} not found"));
    let settings = class("BrickUserSettings")?;
    let style = class("BrickUIStyle")?;
    // SAFETY: a class found through reflection; its property records live as long as it.
    let (colors, count) = unsafe {
        let property = reflection::find_property(style.cast(), "ColorStyles");
        if property.is_null()
            || !reflection::is_kind(property, "StructProperty")
            || (*property).element_size != 16
        {
            return Err("BrickUIStyle: field 'ColorStyles' not found".into());
        }
        (
            (*property).offset_internal as usize,
            usize::try_from((*property).array_dim).unwrap_or(0),
        )
    };
    Ok(ThemeColors {
        settings_object: reflection::find_object("Default__BrickUserSettings", "BrickUserSettings")
            .ok_or("BrickUserSettings' default object not found")?,
        settings: Getter::find(settings, "GetUserSettings", "ObjectProperty")?,
        style_class: reflection::field_offset(settings, "UIStyle", "ClassProperty", 8)?,
        style: style.cast(),
        colors,
        count,
    })
}

impl ThemeColors {
    /// The UI style the player picked: its class's default object, a live `UBrickUIStyle`.
    ///
    /// # Safety
    /// Game thread only.
    unsafe fn picked(&self) -> Option<*mut UObjectBase> {
        // SAFETY: on the game thread; the settings and the style class's default object are live
        // if not null, and the offset comes from reflection.
        unsafe {
            let settings = self.settings.call(self.settings_object);
            if settings.is_null() {
                return None;
            }
            let class = settings
                .cast::<u8>()
                .add(self.style_class)
                .cast::<*const UClass>()
                .read();
            if class.is_null()
                || !reflection::with_parents(class.cast()).any(|parent| parent == self.style)
            {
                return None;
            }
            reflection::default_object(class).map(|style| style.cast())
        }
    }

    /// The color of `style` (an `EBrickUIColorStyle`) in the player's UI style (linear, with
    /// alpha), if the style is known.
    ///
    /// # Safety
    /// Game thread only.
    pub unsafe fn color(&self, style: u8) -> Option<[f32; 4]> {
        let index = usize::from(style);
        if index >= self.count {
            return None;
        }
        // SAFETY: per the contract; the offset comes from reflection, the index checked against the
        // array.
        unsafe {
            let style = self.picked()?;
            Some(
                style
                    .cast::<u8>()
                    .add(self.colors + index * 16)
                    .cast::<[f32; 4]>()
                    .read_unaligned(),
            )
        }
    }
}

/// The fonts of the UI style's texts: `UBrickUIStyle::TextStyles`, an `FTextBlockStyle` per
/// `EBrickUITextStyle`. A `UBrickTextBlock` never holds its font or color in its own fields: it
/// asks the style for them as it draws (BRMK `GetFont` 0x4300D0, `GetTextColor` 0x432FC0).
pub struct ThemeFonts {
    /// Offset of the array, its elements' size, and how many there are.
    styles: usize,
    stride: usize,
    count: usize,
    /// Offset of `Font` (an `FSlateFontInfo`) in an element.
    font: usize,
    /// The reflected fields of an `FSlateFontInfo` (offset and size): plain data all of them
    /// (object pointers, a name, numbers, the outline's settings).
    fields: Vec<(usize, usize)>,
}

/// A font's fields, as [`ThemeFonts`] copied them.
#[derive(Clone, PartialEq, Eq)]
pub struct Font(Vec<u8>);

pub fn theme_fonts() -> Result<ThemeFonts, String> {
    let class = reflection::find_class("BrickUIStyle").ok_or("class BrickUIStyle not found")?;
    // SAFETY: a class found through reflection; its property records, and those of the structs
    // they hold, live as long as it.
    unsafe {
        let styles = reflection::find_property(class.cast(), "TextStyles");
        if styles.is_null() || !reflection::is_kind(styles, "StructProperty") {
            return Err("BrickUIStyle: field 'TextStyles' not found".into());
        }
        let font = reflection::find_property(reflection::struct_type(styles), "Font");
        if font.is_null() || !reflection::is_kind(font, "StructProperty") {
            return Err("TextStyles: field 'Font' not found".into());
        }
        let fields = reflection::properties(reflection::struct_type(font))
            .map(|field| {
                (
                    (*field).offset_internal as usize,
                    ((*field).element_size * (*field).array_dim) as usize,
                )
            })
            .collect();
        Ok(ThemeFonts {
            styles: (*styles).offset_internal as usize,
            stride: (*styles).element_size as usize,
            count: usize::try_from((*styles).array_dim).unwrap_or(0),
            font: (*font).offset_internal as usize,
            fields,
        })
    }
}

impl ThemeFonts {
    /// The font of `style` (an `EBrickUITextStyle`) in the player's UI style, if it's known.
    ///
    /// # Safety
    /// Game thread only.
    pub unsafe fn font(&self, colors: &ThemeColors, style: u8) -> Option<Font> {
        let index = usize::from(style);
        if index >= self.count {
            return None;
        }
        // SAFETY: per the contract; the picked style is live, the index within its array, and the
        // fields within the font at their reflected offsets.
        unsafe {
            let font = colors
                .picked()?
                .cast::<u8>()
                .add(self.styles + index * self.stride + self.font);
            let mut bytes = Vec::new();
            for &(offset, size) in &self.fields {
                bytes.extend_from_slice(core::slice::from_raw_parts(font.add(offset), size));
            }
            Some(Font(bytes))
        }
    }

    /// Makes the `FSlateFontInfo` at `info` that `font`. Its shared pointer to a font without an
    /// object (not reflected) stays: a font with an object doesn't use it.
    ///
    /// # Safety
    /// `info` must be a live `FSlateFontInfo` of an object not drawn yet, `font` just read by
    /// [`Self::font`] (its objects are live). Game thread only.
    pub unsafe fn write(&self, info: *mut u8, font: &Font) {
        let mut bytes = font.0.as_slice();
        for &(offset, size) in &self.fields {
            let (field, rest) = bytes.split_at(size);
            // SAFETY: per the contract; plain data written at its reflected offset. The object
            // pointers in it are the engine's to track, as properties of the object.
            unsafe { core::ptr::copy_nonoverlapping(field.as_ptr(), info.add(offset), size) };
            bytes = rest;
        }
    }
}
