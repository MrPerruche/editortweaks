//! Fast Edit's lines, drawn over the view with the game's UI ([`super::overlay`]) like its other
//! widgets: smooth-edged and the same width however far they are, in the UI style's colors, with
//! a soft shadow where they need to stand out ([`ScreenStroke`]). Each line is a border turned
//! along it, showing a stretch of line ([`LinePicture`]) stretched to its length; a dashed line is
//! a few borders, each showing [`chip_image::LINE_PERIODS`] dashes. Bricks in front of a line are
//! taken into account before ([`super::hidden`]).

use brickrust::ue::coreuobject::UObjectBase;

use super::chip_image::{self, LINE_PERIODS, LinePicture};
use super::draw::ScreenStroke;
use super::overlay::{self, Layer, Pictures};
use super::snap_chip::PIXELS_PER_UNIT;
use crate::game::viewport::Viewport;

/// Draw order of lines among the canvas's children: under the lengths' texts and the chips.
const Z_ORDER: i32 = crate::game::view_text::Z_ORDER - 10;
/// A line's shadow on each side, where it has one (the canvas's units).
const RIM_UNITS: f32 = 1.5;
/// Lines shorter than this aren't drawn (the canvas's units).
const SHORTEST_UNITS: f32 = 0.5;

/// The lines showing: the borders they're on, kept for the next frame, and the textures made.
pub struct ScreenLines {
    layer: Layer,
    pictures: Pictures,
}

impl ScreenLines {
    pub const fn new() -> Self {
        Self {
            layer: Layer::new("lines", Z_ORDER),
            pictures: Pictures::new("lines"),
        }
    }

    /// Shows `strokes` over the view of the editor `editor` (with `controller`, a player
    /// controller, or null), the first under the next, and hides the others. With no controller,
    /// hides them all.
    ///
    /// # Safety
    /// `editor` must be the live editor, `controller` a live player controller or null. Game
    /// thread only.
    pub unsafe fn show(
        &mut self,
        viewport: &Viewport,
        editor: *mut UObjectBase,
        controller: *mut UObjectBase,
        strokes: &[ScreenStroke],
    ) {
        if strokes.is_empty() && !self.layer.shows() {
            return;
        }
        let Some(kit) = overlay::kit() else { return };
        // SAFETY: per the contract.
        unsafe {
            let Some((panel, space)) = self.layer.begin(kit, controller) else {
                return;
            };
            let mut used = 0;
            for stroke in strokes {
                let [Some(start), Some(end)] =
                    stroke.ends.map(|point| viewport.project(controller, point))
                else {
                    continue;
                };
                let [start, end] = [start, end].map(|pixel| space.units(pixel));
                let along = [end[0] - start[0], end[1] - start[1]];
                let length = along[0].hypot(along[1]);
                if length < SHORTEST_UNITS {
                    continue;
                }
                let picture = picture(stroke);
                let key = format!("{picture:?}");
                let Some(texture) = self
                    .pictures
                    .texture(kit, editor, key, || chip_image::draw_line(picture))
                else {
                    continue;
                };
                let height = picture.size()[1] as f32 / PIXELS_PER_UNIT;
                let degrees = along[1].atan2(along[0]).to_degrees();
                let direction = [along[0] / length, along[1] / length];
                // Pieces along the line: one for a solid line (its ends square, half its width
                // past them, so lines meeting at a corner close it), a few for a dashed one.
                let (from, total, count) = match picture.dash {
                    Some([dash, gap]) => {
                        let period = (dash + gap) as f32 / PIXELS_PER_UNIT;
                        let count = (length / (period * LINE_PERIODS as f32)).round().max(1.0);
                        (0.0, length, count as usize)
                    }
                    None => {
                        let cap = stroke.units / 2.0;
                        (-cap, length + 2.0 * cap, 1)
                    }
                };
                let piece = total / count as f32;
                for index in 0..count {
                    let Some(slot) = self.layer.slot(kit, panel, used) else {
                        break;
                    };
                    used += 1;
                    let middle_along = from + piece * (index as f32 + 0.5);
                    let middle = [0, 1].map(|axis| start[axis] + direction[axis] * middle_along);
                    let size = [piece, height];
                    let corner = [0, 1].map(|axis| middle[axis] - size[axis] / 2.0);
                    slot.show(kit, texture, stroke.color, degrees, corner, size);
                }
            }
            self.layer.end(kit, used);
        }
    }
}

/// The picture a stroke shows, in the texture's pixels.
fn picture(stroke: &ScreenStroke) -> LinePicture {
    let pixels = |units: f32| (units * PIXELS_PER_UNIT).round().max(1.0) as u32;
    LinePicture {
        core: pixels(stroke.units),
        rim: if stroke.rim { pixels(RIM_UNITS) } else { 0 },
        dash: stroke.dash.map(|[dash, gap]| [pixels(dash), pixels(gap)]),
    }
}
