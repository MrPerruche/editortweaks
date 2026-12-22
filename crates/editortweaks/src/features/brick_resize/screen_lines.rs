//! Fast Edit's lines, drawn over the view with the game's UI ([`super::overlay`]) like its other
//! widgets: smooth-edged and the same width however far they are, in the UI style's colors, with
//! a soft shadow where they need to stand out ([`ScreenStroke`]). Each line is a border turned
//! along it, showing a stretch of line ([`LinePicture`]) stretched to its length; a dashed line is
//! a few borders, each showing some dashes. Bricks in front of a line are taken into account before
//! ([`super::hidden`]).
//!
//! They go under the editor's panels, showing through them as the view does, and are cut to the
//! canvas here (it doesn't, and long ones go far past it). They're under everything else on it.

use brickrust::ue::coreuobject::UObjectBase;

use fast_geometry::screen;

use super::chip_image::{self, LinePicture};
use super::draw::ScreenStroke;
use super::overlay::{self, Layer, Pictures};
use super::snap_chip::PIXELS_PER_UNIT;
use crate::game::viewport::Viewport;

/// Draw order of lines among the canvas's children: under the chips, the lengths' texts, and the
/// game's own widgets there (at 0).
const Z_ORDER: i32 = -30;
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
            let canvas = kit.canvas.local_size(panel);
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
                // What's on the canvas of it.
                let shown = match canvas {
                    Some(size) => screen::inside([start, end], size),
                    None => Some([0.0, 1.0]),
                };
                let Some(shown) = shown else {
                    continue;
                };
                let [from, to] = shown.map(|share| (share * f64::from(length)) as f32);
                let degrees = along[1].atan2(along[0]).to_degrees();
                let direction = [along[0] / length, along[1] / length];
                // Pieces along the line (where from, how long, how many dashes): one for a solid
                // line, a few for a dashed one.
                let pieces: Vec<(f32, f32, u32)> = match stroke.dash {
                    Some([dash, gap]) => screen::dashes(
                        length.into(),
                        [from, to].map(f64::from),
                        (dash + gap).into(),
                    )
                    .iter()
                    .map(|piece| (piece.from as f32, piece.length as f32, piece.count))
                    .collect(),
                    None => {
                        // Its ends square, half its width past them, so lines meeting at a corner
                        // close it; not where it's cut.
                        let cap = |cut: bool| if cut { 0.0 } else { stroke.units / 2.0 };
                        let from = from - cap(shown[0] > 0.0);
                        let to = to + cap(shown[1] < 1.0);
                        vec![(from, to - from, 0)]
                    }
                };
                for (from, piece, dashes) in pieces {
                    let picture = picture(stroke, dashes);
                    let height = picture.size()[1] as f32 / PIXELS_PER_UNIT;
                    let key = format!("{picture:?}");
                    let Some(texture) = self
                        .pictures
                        .texture(kit, editor, key, || chip_image::draw_line(picture))
                    else {
                        break;
                    };
                    let Some(slot) = self.layer.slot(kit, panel, used) else {
                        break;
                    };
                    used += 1;
                    let middle_along = from + piece / 2.0;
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

/// The picture a stroke shows, in the texture's pixels, with `dashes` dashes if it's dashed.
fn picture(stroke: &ScreenStroke, dashes: u32) -> LinePicture {
    let pixels = |units: f32| (units * PIXELS_PER_UNIT).round().max(1.0) as u32;
    LinePicture {
        core: pixels(stroke.units),
        rim: if stroke.rim { pixels(RIM_UNITS) } else { 0 },
        dash: stroke.dash.map(|[dash, gap]| [pixels(dash), pixels(gap)]),
        dashes,
    }
}
