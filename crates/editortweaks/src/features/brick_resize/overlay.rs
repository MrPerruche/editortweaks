//! What Fast Edit draws over the 3D view with the game's UI, under the editor's own
//! (`game::under_ui`, as the lengths are, see [`super::line_label`]): snap points' chips and
//! corners' handles ([`super::snap_chip`]) and the lines ([`super::screen_lines`]). Each is a
//! border showing a texture of ours, drawn with smooth edges in Rust (`chip_image`) and imported by
//! the engine as a PNG (`game::textures`).
//!
//! A [`Layer`] keeps its borders from one frame to the next (reused in order, hidden while not
//! needed); [`Pictures`] keeps the textures made, by a key (a border showing one keeps it alive; it's
//! made again if the engine let it go).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use brickrust::ue::coreuobject::UObjectBase;
use model_io::image::Image;

use crate::game::textures::Textures;
use crate::game::under_ui;
use crate::game::view_canvas::{self, Border, PanelSpace, ViewCanvas};
use crate::game::weak_object::WeakObject;
use crate::prelude::*;

/// How often the editor's canvas is looked for while it can't be found.
const PANEL_RETRY: Duration = Duration::from_secs(1);
/// A new border's color: the texture as it is.
const UNTINTED: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

/// What drawing over the view needs from the game.
pub struct Kit {
    pub canvas: ViewCanvas,
    textures: Textures,
}

// SAFETY: reflection records living as long as the game; only used on the game thread.
unsafe impl Send for Kit {}
unsafe impl Sync for Kit {}

static KIT: OnceLock<Option<Kit>> = OnceLock::new();

/// What drawing over the view needs, looked for once (after engine init).
pub fn kit() -> Option<&'static Kit> {
    KIT.get_or_init(|| {
        let found = (|| {
            Ok::<_, String>(Kit {
                canvas: view_canvas::find()?,
                textures: Textures::find()?,
            })
        })();
        found
            .map_err(|reason| {
                log!("Fast Edit draws in the world instead of over the view: {reason}")
            })
            .ok()
    })
    .as_ref()
}

/// Whether things can be drawn over the view (after engine init); if not, Fast Edit draws them as
/// lines in the world.
pub fn available() -> bool {
    kit().is_some()
}

/// [`pixels_per_unit`]'s bits.
static PIXELS_PER_UNIT: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

/// How many pixels a unit of the canvas is (the screen's size and the UI's scale), as last drawn:
/// how big what's drawn over the view is under the mouse.
pub fn pixels_per_unit() -> f32 {
    f32::from_bits(PIXELS_PER_UNIT.load(Ordering::Relaxed))
}

/// One of a layer's borders, with what it was last given (so only changes are passed on).
pub struct Slot {
    pub border: Border,
    pub texture: Option<*mut UObjectBase>,
    pub color: [f32; 4],
    pub angle: f32,
}

impl Slot {
    /// Makes it show `texture`, tinted `color` (linear, with alpha), turned by `degrees`
    /// (clockwise, about its middle), at `corner` with `size` (the canvas's units).
    ///
    /// # Safety
    /// `texture` must be a live `UTexture2D`. Game thread only.
    pub unsafe fn show(
        &mut self,
        kit: &Kit,
        texture: *mut UObjectBase,
        color: [f32; 4],
        degrees: f32,
        corner: [f32; 2],
        size: [f32; 2],
    ) {
        // SAFETY: per the contract.
        unsafe {
            if self.texture != Some(texture) {
                kit.canvas.set_texture(&self.border, texture);
                self.texture = Some(texture);
            }
            if self.color != color {
                kit.canvas.set_color(&self.border, color);
                self.color = color;
            }
            if self.angle != degrees {
                kit.canvas.set_angle(&self.border, degrees);
                self.angle = degrees;
            }
            kit.canvas.place(&self.border, corner, size);
        }
    }
}

/// Borders over the view, at one draw order among the canvas's children (among themselves, the
/// first used is drawn first).
pub struct Layer {
    /// What it shows, for the log.
    what: &'static str,
    order: i32,
    /// The editor's canvas, the one they're on (under the game's UI, else the same), and our
    /// borders there.
    panel: Option<WeakObject>,
    drawn_on: Option<WeakObject>,
    slots: Vec<Slot>,
    /// How many show.
    shown: usize,
    /// When the canvas was last looked for in vain.
    missed: Option<Instant>,
    /// Making a border failed (logged): no more tries.
    failed: bool,
}

// SAFETY: weak pointers to game objects, only used on the game thread.
unsafe impl Send for Layer {}

impl Layer {
    pub const fn new(what: &'static str, order: i32) -> Self {
        Self {
            what,
            order,
            panel: None,
            drawn_on: None,
            slots: Vec::new(),
            shown: 0,
            missed: None,
            failed: false,
        }
    }

    /// Whether any of its borders shows.
    pub fn shows(&self) -> bool {
        self.shown > 0
    }

    /// Gets ready to draw over the view of `controller` (a live player controller, or null): the
    /// canvas and how its units map to the viewport's pixels. `None` (all hidden) if there's
    /// nothing to draw on.
    ///
    /// # Safety
    /// `controller` must be a live player controller or null. Game thread only.
    pub unsafe fn begin(
        &mut self,
        kit: &Kit,
        controller: *mut UObjectBase,
    ) -> Option<(*mut UObjectBase, PanelSpace)> {
        // SAFETY: per the contract.
        unsafe {
            if controller.is_null() {
                self.end(kit, 0);
                return None;
            }
            let editor_canvas = self.panel(kit, controller)?;
            let panel = under_ui::canvas(editor_canvas, controller).unwrap_or(editor_canvas);
            if !self.drawn_on.as_ref().is_some_and(|on| on.is(panel)) {
                for slot in self.slots.drain(..) {
                    kit.canvas.remove(&slot.border);
                }
                self.shown = 0;
                self.drawn_on = Some(WeakObject::new(panel));
            }
            let Some(space) = kit.canvas.space(panel, controller) else {
                // Not laid out yet.
                self.end(kit, 0);
                return None;
            };
            PIXELS_PER_UNIT.store(space.pixels_per_unit().to_bits(), Ordering::Relaxed);
            self.slots.retain(|slot| kit.canvas.is_alive(&slot.border));
            self.shown = self.shown.min(self.slots.len());
            Some((panel, space))
        }
    }

    /// The border at `index` (the next one after those used), made if there are none left; `None`
    /// if one can't be made.
    ///
    /// # Safety
    /// `panel` must be the one [`Self::begin`] returned this frame. Game thread only.
    pub unsafe fn slot(
        &mut self,
        kit: &Kit,
        panel: *mut UObjectBase,
        index: usize,
    ) -> Option<&mut Slot> {
        if index == self.slots.len() {
            if self.failed {
                return None;
            }
            // SAFETY: per the contract.
            let Some(border) = (unsafe { kit.canvas.add_border(panel, UNTINTED) }) else {
                log!("{} won't show: no border could be made", self.what);
                self.failed = true;
                return None;
            };
            // SAFETY: per the contract.
            unsafe { kit.canvas.set_order(&border, self.order) };
            self.slots.push(Slot {
                border,
                texture: None,
                color: UNTINTED,
                angle: 0.0,
            });
        }
        self.slots.get_mut(index)
    }

    /// Hides the borders past the first `used`.
    ///
    /// # Safety
    /// Game thread only.
    pub unsafe fn end(&mut self, kit: &Kit, used: usize) {
        let hidden = self.shown.saturating_sub(used);
        for slot in self.slots.iter().skip(used).take(hidden) {
            // SAFETY: per the contract.
            unsafe { kit.canvas.hide(&slot.border) };
        }
        self.shown = used.min(self.slots.len());
    }

    /// The editor's canvas: found again (looking through every object, at most every
    /// [`PANEL_RETRY`]) if it changed or is hidden.
    ///
    /// # Safety
    /// `controller` must be a live player controller. Game thread only.
    unsafe fn panel(
        &mut self,
        kit: &Kit,
        controller: *mut UObjectBase,
    ) -> Option<*mut UObjectBase> {
        // SAFETY: per the contract; the panels are live (`WeakObject::get`).
        unsafe {
            let known = self.panel.as_ref().and_then(WeakObject::get);
            if let Some(panel) = known
                && kit.canvas.shows(panel)
            {
                return Some(panel);
            }
            self.end(kit, 0);
            if self
                .missed
                .is_some_and(|missed| missed.elapsed() < PANEL_RETRY)
            {
                return None;
            }
            let Some(panel) = kit.canvas.panel(controller) else {
                self.missed = Some(Instant::now());
                return None;
            };
            self.missed = None;
            self.panel = Some(WeakObject::new(panel));
            Some(panel)
        }
    }
}

/// The textures made for a layer's pictures, by a key naming the picture (a few).
pub struct Pictures {
    what: &'static str,
    made: Vec<(String, WeakObject)>,
    /// Making one failed (logged): no more tries.
    failed: bool,
}

// SAFETY: weak pointers to game objects, only used on the game thread.
unsafe impl Send for Pictures {}

impl Pictures {
    pub const fn new(what: &'static str) -> Self {
        Self {
            what,
            made: Vec::new(),
            failed: false,
        }
    }

    /// The texture `key` names, made from `draw`'s picture if it isn't yet; `None` if it can't be.
    ///
    /// # Safety
    /// `editor` must be the live editor. Game thread only.
    pub unsafe fn texture(
        &mut self,
        kit: &Kit,
        editor: *mut UObjectBase,
        key: String,
        draw: impl FnOnce() -> Image,
    ) -> Option<*mut UObjectBase> {
        let known = self.made.iter().position(|(made, _)| *made == key);
        if let Some(texture) = known.and_then(|index| self.made[index].1.get_live()) {
            return Some(texture);
        }
        if self.failed {
            return None;
        }
        let png = match draw().to_png() {
            Ok(png) => png,
            Err(reason) => {
                log!("{} won't show: {reason}", self.what);
                self.failed = true;
                return None;
            }
        };
        // SAFETY: per the contract; the editor is an actor in the world.
        let texture = unsafe { kit.textures.import_buffer(editor, &png) };
        if texture.is_null() {
            log!(
                "{} won't show: the engine couldn't make a texture",
                self.what
            );
            self.failed = true;
            return None;
        }
        // SAFETY: just made, live.
        let weak = unsafe { WeakObject::new(texture) };
        match known {
            Some(index) => self.made[index].1 = weak,
            None => self.made.push((key, weak)),
        }
        Some(texture)
    }
}
