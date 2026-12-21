//! Snap points' marks over the 3D view ([`Chip`]s): a small box like the game's buttons, a black
//! edge round a face in the color of what it snaps to, and the snap's kind as a shape inside it
//! (see [`Mark`]), dark or white, whichever stands out on that color. Drawn by the game's UI on the
//! editor's widget (`game::view_canvas`, as the lengths are, see [`super::line_label`]), where the
//! point shows on the screen: over the bricks and every line, the same size however far the point
//! is, so it reads on light and dark bricks alike. A new point's chip pops up from bigger, then
//! holds still.
//!
//! A chip is plain borders: its edge, its face, and a bar for each stroke of its shape (turned
//! with `SetRenderTransformAngle`; a circle is a dozen of them). They're kept and reused from one
//! frame to the next, hidden while not needed.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use brickrust::ue::coreuobject::UObjectBase;

use super::draw::{Chip, Mark};
use crate::game::view_canvas::{self, Border, ViewCanvas};
use crate::game::viewport::Viewport;
use crate::game::weak_object::WeakObject;
use crate::prelude::*;

/// A chip's size, its black edge, its shape's size and its strokes' width (the canvas's units).
const CHIP: f32 = 24.0;
const EDGE: f32 = 2.5;
const SHAPE: f32 = 13.0;
const STROKE: f32 = 2.5;
/// A point on a face: a filled square this wide.
const DOT: f32 = 7.0;
/// The edge's color (linear, with alpha).
const EDGE_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
/// The shape's color on a light face, and on a dark one; and how light the face must be (its
/// luminance, linear) for the dark shape.
const DARK: [f32; 4] = [0.01, 0.01, 0.01, 1.0];
const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
const LIGHT_FACE: f32 = 0.18;
/// Draw order of a chip's edge among the canvas's children (its face and shape go over it), over
/// the lengths' texts.
const Z_ORDER: i32 = crate::game::view_text::Z_ORDER + 10;
/// How often the editor's canvas is looked for while it can't be found.
const PANEL_RETRY: Duration = Duration::from_secs(1);

/// What chips need from the game.
struct Kit {
    canvas: ViewCanvas,
}

// SAFETY: reflection records living as long as the game; only used on the game thread.
unsafe impl Send for Kit {}
unsafe impl Sync for Kit {}

static KIT: OnceLock<Option<Kit>> = OnceLock::new();

/// What chips need, looked for once (after engine init).
fn kit() -> Option<&'static Kit> {
    KIT.get_or_init(|| {
        view_canvas::find()
            .map(|canvas| Kit { canvas })
            .map_err(|reason| log!("snap points show as lines: {reason}"))
            .ok()
    })
    .as_ref()
}

/// Whether snap points can show as chips (after engine init); if not, they're drawn as lines.
pub fn available() -> bool {
    kit().is_some()
}

/// One border of a chip: its middle and size (the canvas's units), how far it's turned (degrees,
/// clockwise), its color, and its draw order over the chip's edge.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Piece {
    middle: [f32; 2],
    size: [f32; 2],
    degrees: f32,
    color: [f32; 4],
    layer: i32,
}

/// The strokes of `mark`'s shape, each from one point to another: x going right and y down, from
/// -1 to 1 (as [`super::draw::Drawing::mark`] draws them).
fn strokes(mark: Mark) -> Vec<[[f32; 2]; 2]> {
    let closed = |points: &[[f32; 2]]| -> Vec<[[f32; 2]; 2]> {
        (0..points.len())
            .map(|index| [points[index], points[(index + 1) % points.len()]])
            .collect()
    };
    let square = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
    let cross = [[[-0.8, -0.8], [0.8, 0.8]], [[-0.8, 0.8], [0.8, -0.8]]];
    match mark {
        Mark::Square => closed(&square),
        Mark::Triangle => closed(&[[0.0, -1.0], [0.87, 0.6], [-0.87, 0.6]]),
        Mark::TriangleDown => closed(&[[0.0, 1.0], [0.87, -0.6], [-0.87, -0.6]]),
        Mark::Diamond => closed(&[[0.0, -1.0], [1.0, 0.0], [0.0, 1.0], [-1.0, 0.0]]),
        Mark::Circle => {
            let points: Vec<[f32; 2]> = (0..12)
                .map(|step| {
                    let angle = core::f32::consts::TAU * step as f32 / 12.0;
                    [angle.cos(), angle.sin()]
                })
                .collect();
            closed(&points)
        }
        Mark::Cross => cross.to_vec(),
        Mark::BoxedCross => {
            let mut strokes = closed(&square);
            strokes.extend(cross);
            strokes
        }
        Mark::Hourglass => closed(&[[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0], [1.0, 1.0]]),
        Mark::Plus => vec![[[-1.0, 0.0], [1.0, 0.0]], [[0.0, -1.0], [0.0, 1.0]]],
    }
}

/// The color of a shape on a face of `fill` (linear): dark on a light face, white on a dark one.
fn shape_color(fill: [f32; 3]) -> [f32; 4] {
    let luminance = 0.2126 * fill[0] + 0.7152 * fill[1] + 0.0722 * fill[2];
    if luminance > LIGHT_FACE { DARK } else { WHITE }
}

/// The borders of `chip` with its middle at `middle` (the canvas's units).
fn pieces(chip: &Chip, middle: [f32; 2]) -> Vec<Piece> {
    let scale = chip.scale;
    let square = |size: f32, color: [f32; 4], layer: i32| Piece {
        middle,
        size: [size * scale; 2],
        degrees: 0.0,
        color,
        layer,
    };
    let shape = shape_color(chip.fill);
    let mut pieces = vec![
        square(CHIP, EDGE_COLOR, 0),
        square(
            CHIP - 2.0 * EDGE,
            [chip.fill[0], chip.fill[1], chip.fill[2], 1.0],
            1,
        ),
    ];
    let Some(mark) = chip.mark else {
        pieces.push(square(DOT, shape, 2));
        return pieces;
    };
    let half = SHAPE / 2.0 * scale;
    let stroke = STROKE * scale;
    for [from, to] in strokes(mark) {
        let [from, to] = [from, to].map(|point| point.map(|value| value * half));
        let along = [to[0] - from[0], to[1] - from[1]];
        let length = along[0].hypot(along[1]);
        pieces.push(Piece {
            middle: [
                middle[0] + (from[0] + to[0]) / 2.0,
                middle[1] + (from[1] + to[1]) / 2.0,
            ],
            // Square ends half the stroke past both points, to close the corners.
            size: [length + stroke, stroke],
            degrees: along[1].atan2(along[0]).to_degrees(),
            color: shape,
            layer: 2,
        });
    }
    pieces
}

/// The chips showing: the borders they're made of, kept for the next frame.
pub struct SnapChips {
    /// The canvas they're on, and our borders there.
    panel: Option<WeakObject>,
    borders: Vec<Border>,
    /// How many show.
    shown: usize,
    /// When the canvas was last looked for in vain.
    missed: Option<Instant>,
    /// Making one failed (logged): no more tries.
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
            missed: None,
            failed: false,
        }
    }

    /// Shows `chips` over the view of the editor `controller` (a player controller, or null) edits
    /// with, and hides the others. With no controller, hides them all.
    ///
    /// # Safety
    /// `controller` must be a live player controller or null. Game thread only.
    pub unsafe fn show(
        &mut self,
        viewport: &Viewport,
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
            self.borders.retain(|border| kit.canvas.is_alive(border));
            let mut wanted = Vec::new();
            for chip in chips {
                // Behind the camera: not shown.
                if let Some(pixel) = viewport.project(controller, chip.at) {
                    wanted.extend(pieces(chip, space.units(pixel)));
                }
            }
            while self.borders.len() < wanted.len() && !self.failed {
                match kit.canvas.add_border(panel, EDGE_COLOR) {
                    Some(border) => self.borders.push(border),
                    None => {
                        log!("snap points' chips won't show: no border could be made");
                        self.failed = true;
                    }
                }
            }
            let used = wanted.len().min(self.borders.len());
            for (border, piece) in self.borders.iter().zip(&wanted) {
                kit.canvas.set_color(border, piece.color);
                kit.canvas.set_angle(border, piece.degrees);
                kit.canvas.set_order(border, Z_ORDER + piece.layer);
                let corner = [0, 1].map(|axis| piece.middle[axis] - piece.size[axis] / 2.0);
                kit.canvas.place(border, corner, piece.size);
            }
            self.hide_from(kit, used);
        }
    }

    /// Hides the borders past the first `used`.
    ///
    /// # Safety
    /// Game thread only.
    unsafe fn hide_from(&mut self, kit: &Kit, used: usize) {
        for border in self
            .borders
            .iter()
            .skip(used)
            .take(self.shown.saturating_sub(used))
        {
            // SAFETY: per the contract.
            unsafe { kit.canvas.hide(border) };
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
                for border in self.borders.drain(..) {
                    kit.canvas.remove(&border);
                }
                self.panel = Some(WeakObject::new(panel));
            }
            Some(panel)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chip(mark: Option<Mark>, fill: [f32; 3]) -> Chip {
        Chip {
            at: [0.0; 3],
            mark,
            fill,
            scale: 1.0,
        }
    }

    #[test]
    fn edge_then_face_then_shape() {
        let pieces = pieces(&chip(Some(Mark::Plus), [0.0, 0.5, 0.0]), [100.0, 50.0]);
        assert_eq!(pieces.len(), 4);
        assert_eq!(pieces[0].size, [CHIP; 2]);
        assert_eq!(pieces[0].color, EDGE_COLOR);
        assert_eq!(pieces[1].size, [CHIP - 2.0 * EDGE; 2]);
        assert!(pieces[1].layer > pieces[0].layer && pieces[2].layer > pieces[1].layer);
        // The plus's bars cross at the middle, one level, one upright.
        for bar in &pieces[2..] {
            assert!((bar.middle[0] - 100.0).abs() < 1e-4 && (bar.middle[1] - 50.0).abs() < 1e-4);
            assert!((bar.size[0] - (SHAPE + STROKE)).abs() < 1e-4);
        }
        assert!((pieces[2].degrees).abs() < 1e-4);
        assert!((pieces[3].degrees - 90.0).abs() < 1e-4);
    }

    #[test]
    fn a_face_point_is_a_dot() {
        let pieces = pieces(&chip(None, [0.0, 0.5, 0.0]), [0.0, 0.0]);
        assert_eq!(pieces.len(), 3);
        assert_eq!(pieces[2].size, [DOT; 2]);
    }

    #[test]
    fn popping_scales_everything() {
        let mut popped = chip(Some(Mark::Square), [0.0, 0.5, 0.0]);
        popped.scale = 2.0;
        let pieces = pieces(&popped, [0.0, 0.0]);
        assert_eq!(pieces[0].size, [CHIP * 2.0; 2]);
        assert!((pieces[2].size[1] - STROKE * 2.0).abs() < 1e-4);
    }

    #[test]
    fn the_shape_stands_out_on_its_face() {
        assert_eq!(shape_color([0.05, 0.52, 0.1]), DARK);
        assert_eq!(shape_color([0.79, 0.26, 0.03]), DARK);
        assert_eq!(shape_color([0.02, 0.1, 0.6]), WHITE);
    }

    #[test]
    fn every_mark_has_strokes_inside_its_box() {
        for mark in [
            Mark::Square,
            Mark::Triangle,
            Mark::TriangleDown,
            Mark::Diamond,
            Mark::Circle,
            Mark::Cross,
            Mark::BoxedCross,
            Mark::Hourglass,
            Mark::Plus,
        ] {
            let strokes = strokes(mark);
            assert!(!strokes.is_empty());
            assert!(
                strokes
                    .iter()
                    .flatten()
                    .flatten()
                    .all(|value| value.abs() <= 1.0)
            );
        }
    }
}
