//! Pictures over the 3D view at points ([`Chip`]s): snap points' chips and corners' handles (see
//! [`super::chip_image`]), drawn over the view ([`super::overlay`]) where the point shows on the
//! screen, on the canvas between the editor's panels: over the bricks and every line, the same size however far the point is, so they read
//! on light and dark bricks alike. A new snap point's chip pops up from bigger, then holds still.
//!
//! Each picture is drawn at twice the size it shows ([`PIXELS_PER_UNIT`]), sharp on screens scaling
//! the UI up.

use brickrust::ue::coreuobject::UObjectBase;

use super::chip_image;
use super::draw::Chip;
use super::overlay::{self, Layer, Pictures};
use crate::game::view_canvas;
use crate::game::viewport::Viewport;

/// How many texture pixels a chip has per unit it shows.
pub const PIXELS_PER_UNIT: f32 = 2.0;
/// Draw order of chips among the canvas's children: over the lines, under the lengths' texts and the
/// game's own widgets there (at 0).
const Z_ORDER: i32 = -20;
/// A chip's color: the texture as it is.
const UNTINTED: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

/// The chips showing: the borders they're on, kept for the next frame, and the textures made.
pub struct SnapChips {
    layer: Layer,
    pictures: Pictures,
}

impl SnapChips {
    pub const fn new() -> Self {
        Self {
            layer: Layer::new("chips", Z_ORDER),
            pictures: Pictures::new("chips"),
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
        if chips.is_empty() && !self.layer.shows() {
            return;
        }
        let Some(kit) = overlay::kit() else { return };
        // SAFETY: per the contract.
        unsafe {
            let Some((panel, space)) = self.layer.begin(kit, controller) else {
                return;
            };
            let canvas = kit.canvas.local_size(panel);
            let mut used = 0;
            for chip in chips {
                // Behind the camera: not shown.
                let Some(pixel) = viewport.project(controller, chip.at) else {
                    continue;
                };
                let middle = space.units(pixel);
                if canvas.is_some_and(|size| !view_canvas::is_on(middle, size)) {
                    // Over the panels beside the view.
                    continue;
                }
                let pixels = (chip.picture.units() * PIXELS_PER_UNIT).round() as u32;
                let picture = chip.picture;
                let key = format!("{picture:?}@{pixels}");
                let Some(texture) = self
                    .pictures
                    .texture(kit, editor, key, || chip_image::draw(picture, pixels))
                else {
                    continue;
                };
                let Some(slot) = self.layer.slot(kit, panel, used) else {
                    break;
                };
                used += 1;
                let corner = middle.map(|value| value - chip.size / 2.0);
                slot.show(kit, texture, UNTINTED, 0.0, corner, [chip.size; 2]);
            }
            self.layer.end(kit, used);
        }
    }
}
