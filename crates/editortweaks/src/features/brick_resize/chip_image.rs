//! The pictures of the chips shown over the 3D view (see [`super::snap_chip`]), drawn here with
//! smooth edges (each pixel covered by a shape as much as it is: no jagged steps), as PNGs for the
//! engine's texture import. Two kinds:
//!
//! - a snap point's chip: a rounded box, a thin black rim (so it stands out on light bricks), a
//!   ring in the color of what it snaps to, the body in the UI style's panel color, and the
//!   snap's kind as a white shape inside ([`Mark`]; a dot for a point on a face);
//! - a handle on a corner: a small rounded box in the accent color, with a black rim;
//! - a stretch of line ([`LinePicture`]), white (tinted by its border) with a soft shadow.
//!
//! Colors are sRGB here (the texture is read as sRGB).

use model_io::image::Image;

use super::draw::Mark;

/// What a picture shows, and in which colors (sRGB, 0 to 1).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Picture {
    Snap {
        mark: Option<Mark>,
        ring: [f32; 3],
        body: [f32; 3],
    },
    Handle {
        fill: [f32; 3],
    },
}

/// A stretch of line over the view (see `screen_lines`), along the picture: a white core (the
/// border's color tints it) with smooth edges, a soft dark shadow round it if it has a rim, and a
/// clear pixel at the top and bottom (the border's own edges, which aren't smoothed when it's
/// turned, show nothing). Sizes in the picture's pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LinePicture {
    /// The core's width.
    pub core: u32,
    /// The shadow's width on each side (0: none).
    pub rim: u32,
    /// Dashes and the gaps between them, [`LINE_PERIODS`] of each along the picture; `None`:
    /// solid, the same all along.
    pub dash: Option<[u32; 2]>,
}

/// How many dashes a dashed line's picture has.
pub const LINE_PERIODS: u32 = 4;
/// How dark a line's shadow is next to its core (its opacity), fading out over its width.
const LINE_RIM_OPACITY: f32 = 0.45;
/// How long a solid line's picture is (it's the same all along).
const SOLID_LENGTH: u32 = 4;

impl LinePicture {
    /// The picture's size: along the line, across it.
    pub fn size(&self) -> [u32; 2] {
        let length = match self.dash {
            Some([dash, gap]) => LINE_PERIODS * (dash + gap),
            None => SOLID_LENGTH,
        };
        [length, self.core + 2 * self.rim + 2]
    }
}

/// `picture`'s pixels (see [`LinePicture::size`]).
pub fn draw_line(picture: LinePicture) -> Image {
    let [width, height] = picture.size();
    let half_core = picture.core as f32 / 2.0;
    let rim = picture.rim as f32;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height {
        for column in 0..width {
            let across = (row as f32 + 0.5 - height as f32 / 2.0).abs() - half_core;
            // How far outside its dash the pixel is along the line (the dash in the middle of each
            // period); negative inside.
            let along = match picture.dash {
                Some([dash, gap]) => {
                    let period = (dash + gap) as f32;
                    let within = (column as f32 + 0.5).rem_euclid(period);
                    (within - period / 2.0).abs() - dash as f32 / 2.0
                }
                None => f32::NEG_INFINITY,
            };
            // The signed distance to the dash's rectangle.
            let outside = across.max(0.0).hypot(along.max(0.0)) + across.max(along).min(0.0);
            let mut color = [0.0; 4];
            if rim > 0.0 {
                let fade = (1.0 - outside / rim).clamp(0.0, 1.0);
                color = blend(color, BLACK, LINE_RIM_OPACITY * fade * fade);
            }
            color = blend(color, WHITE, coverage(outside));
            rgba.extend(color.map(|value| (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8));
        }
    }
    Image {
        width,
        height,
        rgba,
    }
}

/// A snap chip's proportions, as shares of its width: the corners' radius, the black rim, the
/// ring, the shape's half size and its strokes' width, and a face point's dot (its radius).
const SNAP_RADIUS: f32 = 0.24;
const SNAP_RIM: f32 = 0.035;
const SNAP_RING: f32 = 0.085;
const SHAPE_HALF: f32 = 0.24;
const STROKE: f32 = 0.085;
const DOT: f32 = 0.11;
/// A handle's: its corners' radius and black rim.
const HANDLE_RADIUS: f32 = 0.3;
const HANDLE_RIM: f32 = 0.14;
/// The shape's color.
const WHITE: [f32; 3] = [1.0, 1.0, 1.0];
const BLACK: [f32; 3] = [0.0, 0.0, 0.0];

/// How much of a pixel a shape `distance` pixels outside its edge covers (negative: inside).
fn coverage(distance: f32) -> f32 {
    (0.5 - distance).clamp(0.0, 1.0)
}

/// The signed distance from `point` to a rounded square of half size `half` and corner radius
/// `radius`, its middle at 0 (negative inside).
fn rounded_square(point: [f32; 2], half: f32, radius: f32) -> f32 {
    let q = point.map(|value| value.abs() - (half - radius));
    let outside = q[0].max(0.0).hypot(q[1].max(0.0));
    outside + q[0].max(q[1]).min(0.0) - radius
}

/// The distance from `point` to the segment from `a` to `b`.
fn to_segment(point: [f32; 2], [a, b]: [[f32; 2]; 2]) -> f32 {
    let along = [b[0] - a[0], b[1] - a[1]];
    let from_a = [point[0] - a[0], point[1] - a[1]];
    let length2 = along[0] * along[0] + along[1] * along[1];
    let share = if length2 > 0.0 {
        ((from_a[0] * along[0] + from_a[1] * along[1]) / length2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (from_a[0] - along[0] * share).hypot(from_a[1] - along[1] * share)
}

/// The strokes of `mark`'s shape, each from one point to another: x going right and y down, from
/// -1 to 1; `true` with them for a circle (one stroke, its radius 1, drawn round).
fn strokes(mark: Mark) -> (Vec<[[f32; 2]; 2]>, bool) {
    let closed = |points: &[[f32; 2]]| -> Vec<[[f32; 2]; 2]> {
        (0..points.len())
            .map(|index| [points[index], points[(index + 1) % points.len()]])
            .collect()
    };
    let square = [[-0.85, -0.85], [0.85, -0.85], [0.85, 0.85], [-0.85, 0.85]];
    let cross = [[[-0.8, -0.8], [0.8, 0.8]], [[-0.8, 0.8], [0.8, -0.8]]];
    let strokes = match mark {
        Mark::Square => closed(&square),
        Mark::Triangle => closed(&[[0.0, -0.95], [0.95, 0.75], [-0.95, 0.75]]),
        Mark::TriangleDown => closed(&[[0.0, 0.95], [0.95, -0.75], [-0.95, -0.75]]),
        Mark::Diamond => closed(&[[0.0, -1.0], [1.0, 0.0], [0.0, 1.0], [-1.0, 0.0]]),
        Mark::Circle => return (Vec::new(), true),
        Mark::Cross => cross.to_vec(),
        Mark::BoxedCross => {
            let mut strokes = closed(&square);
            strokes.extend(cross.map(|stroke| stroke.map(|point| point.map(|v| v * 0.85))));
            strokes
        }
        Mark::Hourglass => closed(&[[-0.85, -0.85], [0.85, -0.85], [-0.85, 0.85], [0.85, 0.85]]),
        Mark::Plus => vec![[[-1.0, 0.0], [1.0, 0.0]], [[0.0, -1.0], [0.0, 1.0]]],
    };
    (strokes, false)
}

/// `over` with `share` of it laid on `under` (straight alpha, sRGB).
fn blend(under: [f32; 4], over: [f32; 3], share: f32) -> [f32; 4] {
    if share <= 0.0 {
        return under;
    }
    let alpha = share + under[3] * (1.0 - share);
    let mix = |below: f32, above: f32| {
        if alpha > 0.0 {
            (above * share + below * under[3] * (1.0 - share)) / alpha
        } else {
            0.0
        }
    };
    [
        mix(under[0], over[0]),
        mix(under[1], over[1]),
        mix(under[2], over[2]),
        alpha,
    ]
}

/// `picture`, `size` pixels square.
pub fn draw(picture: Picture, size: u32) -> Image {
    let pixels = size as f32;
    let half = pixels / 2.0;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for row in 0..size {
        for column in 0..size {
            // The pixel's middle, from the picture's.
            let point = [column as f32 + 0.5 - half, row as f32 + 0.5 - half];
            let color = match picture {
                Picture::Snap { mark, ring, body } => snap_pixel(point, pixels, mark, ring, body),
                Picture::Handle { fill } => handle_pixel(point, pixels, fill),
            };
            rgba.extend(color.map(|value| (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8));
        }
    }
    Image {
        width: size,
        height: size,
        rgba,
    }
}

fn snap_pixel(
    point: [f32; 2],
    pixels: f32,
    mark: Option<Mark>,
    ring: [f32; 3],
    body: [f32; 3],
) -> [f32; 4] {
    let half = pixels / 2.0;
    let outer = rounded_square(point, half, SNAP_RADIUS * pixels);
    let rim = SNAP_RIM * pixels;
    let ring_width = SNAP_RING * pixels;
    let mut color = blend([0.0; 4], BLACK, coverage(outer));
    color = blend(color, ring, coverage(outer + rim));
    color = blend(color, body, coverage(outer + rim + ring_width));
    let shape = match mark {
        None => point[0].hypot(point[1]) - DOT * pixels,
        Some(mark) => {
            let scale = SHAPE_HALF * pixels;
            let (strokes, circle) = strokes(mark);
            let line = if circle {
                (point[0].hypot(point[1]) - scale).abs()
            } else {
                strokes
                    .into_iter()
                    .map(|stroke| to_segment(point, stroke.map(|p| p.map(|v| v * scale))))
                    .fold(f32::INFINITY, f32::min)
            };
            line - STROKE * pixels / 2.0
        }
    };
    blend(color, WHITE, coverage(shape))
}

fn handle_pixel(point: [f32; 2], pixels: f32, fill: [f32; 3]) -> [f32; 4] {
    let outer = rounded_square(point, pixels / 2.0, HANDLE_RADIUS * pixels);
    let color = blend([0.0; 4], BLACK, coverage(outer));
    blend(color, fill, coverage(outer + HANDLE_RIM * pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(image: &Image, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * image.width + x) * 4) as usize;
        [
            image.rgba[at],
            image.rgba[at + 1],
            image.rgba[at + 2],
            image.rgba[at + 3],
        ]
    }

    const GREEN: [f32; 3] = [0.2, 0.75, 0.35];
    const DARK: [f32; 3] = [0.15, 0.15, 0.17];

    #[test]
    fn a_chip_has_clear_corners_a_rim_a_ring_a_body_and_a_shape() {
        let image = draw(
            Picture::Snap {
                mark: Some(Mark::Plus),
                ring: GREEN,
                body: DARK,
            },
            72,
        );
        assert_eq!(pixel(&image, 0, 0)[3], 0, "the corner is rounded off");
        assert_eq!(
            pixel(&image, 36, 0),
            [0, 0, 0, 255],
            "black rim at the edge"
        );
        assert_eq!(pixel(&image, 36, 5)[1], 191, "green ring inside the rim");
        assert_eq!(pixel(&image, 22, 22), [38, 38, 43, 255], "the body");
        assert_eq!(
            pixel(&image, 36, 36),
            [255, 255, 255, 255],
            "the plus's middle"
        );
    }

    #[test]
    fn a_line_is_clear_at_its_edges_and_white_in_its_core() {
        let picture = LinePicture {
            core: 5,
            rim: 3,
            dash: None,
        };
        let image = draw_line(picture);
        let [width, height] = picture.size();
        assert_eq!((image.width, image.height), (width, height));
        let alpha = |row: u32| image.rgba[(row * width * 4 + 3) as usize];
        assert_eq!(alpha(0), 0);
        assert_eq!(alpha(height - 1), 0);
        let middle = (height / 2 * width * 4) as usize;
        assert_eq!(&image.rgba[middle..middle + 4], &[255, 255, 255, 255]);
    }

    #[test]
    fn a_dashed_line_has_gaps() {
        let picture = LinePicture {
            core: 4,
            rim: 0,
            dash: Some([6, 4]),
        };
        let image = draw_line(picture);
        let [width, height] = picture.size();
        let row = height / 2;
        let alpha = |column: u32| image.rgba[((row * width + column) * 4 + 3) as usize];
        // The first period: a gap of 2, the dash, a gap of 2.
        assert_eq!(alpha(0), 0);
        assert_eq!(alpha(5), 255);
        assert_eq!(alpha(9), 0);
    }

    #[test]
    fn edges_are_smooth() {
        let image = draw(Picture::Handle { fill: GREEN }, 32);
        // Across the rounded corner, some pixel is partly covered.
        let partly = (0..16).any(|at| {
            let alpha = pixel(&image, at, at)[3];
            alpha > 0 && alpha < 255
        });
        assert!(partly);
    }

    #[test]
    fn every_mark_draws_white_somewhere() {
        for mark in [
            None,
            Some(Mark::Square),
            Some(Mark::Triangle),
            Some(Mark::TriangleDown),
            Some(Mark::Diamond),
            Some(Mark::Circle),
            Some(Mark::Cross),
            Some(Mark::BoxedCross),
            Some(Mark::Hourglass),
            Some(Mark::Plus),
        ] {
            let image = draw(
                Picture::Snap {
                    mark,
                    ring: GREEN,
                    body: DARK,
                },
                72,
            );
            let white = image
                .rgba
                .chunks(4)
                .filter(|pixel| pixel == &[255, 255, 255, 255])
                .count();
            assert!(white > 20, "{mark:?}");
        }
    }
}
