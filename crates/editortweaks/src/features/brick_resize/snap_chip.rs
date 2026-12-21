//! Pictures over the 3D view at points ([`Chip`]s): snap points' chips and corners' handles (see
//! [`super::chip_image`]). Drawn by the game's UI on the editor's widget (`game::view_canvas`, as
//! the lengths are, see [`super::line_label`]), where the point shows on the screen: over the
//! bricks and every line, the same size however far the point is, so they read on light and dark
//! bricks alike. A new snap point's chip pops up from bigger, then holds still.
//!
//! Each chip is one border showing a texture of ours: its picture, drawn with smooth edges
//! ([`chip_image::draw`]) at twice the size it shows, as a PNG the engine imports
//! (`game::textures`). A texture is made the first time its picture shows and kept for the next
//! times (a border showing it keeps it alive; made again if the engine let it go). Borders are
//! kept and reused from one frame to the next, hidden while not needed.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use brickrust::ue::coreuobject::UObjectBase;

use super::chip_image::{self, Picture};
use super::draw::Chip;
use crate::game::textures::Textures;
use crate::game::view_canvas::{self, Border, ViewCanvas};
use crate::game::viewport::Viewport;
use crate::game::weak_object::WeakObject;
use crate::prelude::*;

/// How many texture pixels a chip has per unit it shows: sharp on screens scaling the UI up.
const PIXELS_PER_UNIT: f32 = 2.0;
/// Draw order of chips among the canvas's children: over the lengths' texts.
const Z_ORDER: i32 = crate::game::view_text::Z_ORDER + 10;
/// How often the editor's canvas is looked for while it can't be found.
const PANEL_RETRY: Duration = Duration::from_secs(1);
/// A border's color: the texture as it is.
const UNTINTED: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

/// What chips need from the game.
struct Kit {
    canvas: ViewCanvas,
    textures: Textures,
}

// SAFETY: reflection records living as long as the game; only used on the game thread.
unsafe impl Send for Kit {}
unsafe impl Sync for Kit {}

static KIT: OnceLock<Option<Kit>> = OnceLock::new();

/// What chips need, looked for once (after engine init).
fn kit() -> Option<&'static Kit> {
    KIT.get_or_init(|| {
        let found = (|| {
            Ok::<_, String>(Kit {
                canvas: view_canvas::find()?,
                textures: Textures::find()?,
            })
        })();
        found
            .map_err(|reason| log!("snap points and corners show as lines: {reason}"))
            .ok()
    })
    .as_ref()
}

/// Whether chips can show (after engine init); if not, snap points and corners are drawn as lines.
pub fn available() -> bool {
    kit().is_some()
}

/// A picture's key in the texture cache: its debug text (colors to the digit, which is all that
/// changes them).
fn key(picture: &Picture, pixels: u32) -> String {
    format!("{picture:?}@{pixels}")
}

/// One of our borders, and the texture it shows.
struct Shown {
    border: Border,
    texture: Option<*mut UObjectBase>,
}

/// The chips showing: the borders they're on, kept for the next frame, and the textures made.
pub struct SnapChips {
    /// The canvas they're on, and our borders there.
    panel: Option<WeakObject>,
    borders: Vec<Shown>,
    /// How many show.
    shown: usize,
    /// The textures made, by [`key`] (a few: a picture per kind of snap point and color).
    textures: Vec<(String, WeakObject)>,
    /// When the canvas was last looked for in vain.
    missed: Option<Instant>,
    /// Making a border or texture failed (logged): no more tries.
    failed: bool,
}

// SAFETY: weak pointers to game objects, only used on the game thread.
unsafe impl Send for SnapChips {}

impl SnapChips {
    pub const fn new() -> Self {
        Self {
            panel: None,
            borders: Vec::new(),
            shown: 0,
            textures: Vec::new(),
            missed: None,
            failed: false,
        }
    }

    /// Shows `chips` over the view of the editor `editor` (with `controller`, a player controller,
    /// or null), and hides the others. With no controller, hides them all.
    ///
    /// # Safety
    /// `editor` must be the live editor, `controller` a live player controller or null. Game
    /// thread only.
    pub unsafe fn show(
        &mut self,
        viewport: &Viewport,
        editor: *mut UObjectBase,
        controller: *mut UObjectBase,
        chips: &[Chip],
    ) {
        if (chips.is_empty() || controller.is_null()) && self.shown == 0 {
            return;
        }
        let Some(kit) = kit() else { return };
        // SAFETY: per the contract.
        unsafe {
            if controller.is_null() {
                self.hide_from(kit, 0);
                return;
            }
            let Some(panel) = self.panel(kit, controller) else {
                return;
            };
            let Some(space) = kit.canvas.space(panel, controller) else {
                // Not laid out yet.
                self.hide_from(kit, 0);
                return;
            };
            self.borders
                .retain(|shown| kit.canvas.is_alive(&shown.border));
            self.shown = self.shown.min(self.borders.len());
            let mut used = 0;
            for chip in chips {
                // Behind the camera: not shown.
                let Some(pixel) = viewport.project(controller, chip.at) else {
                    continue;
                };
                let Some(texture) = self.texture(kit, editor, &chip.picture) else {
                    continue;
                };
                if used == self.borders.len() {
                    if self.failed {
                        break;
                    }
                    let Some(border) = kit.canvas.add_border(panel, UNTINTED) else {
                        log!("chips won't show: no border could be made");
                        self.failed = true;
                        break;
                    };
                    kit.canvas.set_order(&border, Z_ORDER);
                    self.borders.push(Shown {
                        border,
                        texture: None,
                    });
                }
                let shown = &mut self.borders[used];
                used += 1;
                if shown.texture != Some(texture) {
                    kit.canvas.set_texture(&shown.border, texture);
                    shown.texture = Some(texture);
                }
                let middle = space.units(pixel);
                let corner = middle.map(|value| value - chip.size / 2.0);
                kit.canvas.place(&shown.border, corner, [chip.size; 2]);
            }
            self.hide_from(kit, used);
        }
    }

    /// The texture of `picture`, made if it isn't yet; `None` if it can't be.
    ///
    /// # Safety
    /// `editor` must be the live editor. Game thread only.
    unsafe fn texture(
        &mut self,
        kit: &Kit,
        editor: *mut UObjectBase,
        picture: &Picture,
    ) -> Option<*mut UObjectBase> {
        let size = match picture {
            Picture::Snap { .. } => super::draw::CHIP_UNITS,
            Picture::Handle { .. } => super::draw::HANDLE_UNITS,
        };
        let pixels = (size * PIXELS_PER_UNIT).round() as u32;
        let key = key(picture, pixels);
        let made = self.textures.iter().find(|(made, _)| *made == key);
        if let Some(texture) = made.and_then(|(_, texture)| texture.get_live()) {
            return Some(texture);
        }
        if self.failed {
            return None;
        }
        let png = match chip_image::draw(*picture, pixels).to_png() {
            Ok(png) => png,
            Err(reason) => {
                log!("chips won't show: {reason}");
                self.failed = true;
                return None;
            }
        };
        // SAFETY: per the contract; the editor is an actor in the world.
        let texture = unsafe { kit.textures.import_buffer(editor, &png) };
        if texture.is_null() {
            log!("chips won't show: the engine couldn't make a texture of one");
            self.failed = true;
            return None;
        }
        // SAFETY: just made, live.
        let texture_weak = unsafe { WeakObject::new(texture) };
        match self.textures.iter_mut().find(|(made, _)| *made == key) {
            Some((_, made)) => *made = texture_weak,
            None => self.textures.push((key, texture_weak)),
        }
        Some(texture)
    }

    /// Hides the borders past the first `used`.
    ///
    /// # Safety
    /// Game thread only.
    unsafe fn hide_from(&mut self, kit: &Kit, used: usize) {
        let hidden = self.shown.saturating_sub(used);
        for shown in self.borders.iter().skip(used).take(hidden) {
            // SAFETY: per the contract.
            unsafe { kit.canvas.hide(&shown.border) };
        }
        self.shown = used;
    }

    /// The editor's canvas: found again (looking through every object, at most every
    /// [`PANEL_RETRY`]) if it changed or is hidden, our borders taken off the old one.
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
            self.hide_from(kit, 0);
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
            if known != Some(panel) {
                for shown in self.borders.drain(..) {
                    kit.canvas.remove(&shown.border);
                }
                self.shown = 0;
                self.panel = Some(WeakObject::new(panel));
            }
            Some(panel)
        }
    }
}
