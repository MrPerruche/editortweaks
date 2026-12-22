//! What Fast Edit shows, as lines: boxes, the part the mouse is on, what it snaps to. Drawn in the
//! vehicle. Colors come from the UI style the player picked ([`Ink`], [`Palette`]).
//!
//! Lines are drawn over the view by the game's UI ([`Stroke`], `screen_lines`): smooth, the same
//! width at any distance, what's drawn on top with a soft shadow so it stands out on light and dark
//! bricks alike. Where bricks are in front, a line goes ([`Pen::in_world`]), shows faint and thin
//! ([`Pen::dotted_behind`]), or shows anyway (`hidden`). Snap points and corners show as chips over
//! the view ([`Chip`], drawn by `snap_chip`); a snap point's pops up once.
//!
//! Where the game's UI can't be used, lines are shown in the world by the engine's line batcher
//! instead: their widths, given in pixels, are turned into centimeters at the distance of each
//! line's middle, so a line looks wider where it's nearer; on a line long enough to go too far (the
//! edge of a giant brick next to the camera), the stretches past [`WIDTHS`]'s limits get a width of
//! their own. A halo is a dark line behind, dotted lines go behind bricks.

use core::f64::consts::TAU;

use super::chip_image::{Icon, Picture};
use super::geometry::{self, Bounds, Frame, Vec3, WidthRule};
use super::model::{BrickModel, Element};
use super::parts::Part;
use crate::features::view_modes::physics::arrows::Arrow;
use crate::game::line_batcher::Line;
use crate::math;

/// A color by what it means: a role from the UI style the player picked (Options > Interface, see
/// [`Palette`]), or a color of its own (linear red, green, blue) where the meaning is the tool's.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Ink {
    /// The style's `Highlight`: what the mouse is on or drags.
    Accent,
    /// `Positive`: what a drag snaps to.
    Positive,
    /// `Negative`: what can't be dragged.
    Negative,
    /// `Foreground`, the text's color: boxes.
    Foreground,
    /// Guides, what the tools go by (the line tool's line, constraints): purple, unless the accent is
    /// (`fast_geometry::guide_color`).
    Guide,
    Own([f32; 3]),
}

/// The UI style's colors for the [`Ink`] roles (linear red, green, blue), read each frame so the
/// tool follows a change of style.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Palette {
    pub accent: [f32; 3],
    pub positive: [f32; 3],
    pub negative: [f32; 3],
    pub foreground: [f32; 3],
    /// `Default`: the panels' color (chips' bodies).
    pub panel: [f32; 3],
    /// Not the style's: picked to differ from its accent.
    pub guide: [f32; 3],
}

impl Palette {
    /// The default style's (BRMK content; `Positive` and `Negative` about), for a role the style
    /// doesn't give.
    pub const DEFAULT: Self = Self {
        accent: [0.791, 0.258, 0.03],
        positive: [0.05, 0.52, 0.1],
        negative: [0.75, 0.06, 0.05],
        foreground: [0.847, 0.847, 0.847],
        panel: [0.065, 0.068, 0.082],
        guide: fast_geometry::guide_color::PURPLE,
    };

    pub fn ink(&self, ink: Ink) -> [f32; 3] {
        match ink {
            Ink::Accent => self.accent,
            Ink::Positive => self.positive,
            Ink::Negative => self.negative,
            Ink::Foreground => self.foreground,
            Ink::Guide => self.guide,
            Ink::Own(color) => color,
        }
    }
}

/// How a line looks: its color, its width in pixels (0: the thinnest), whether it shows through
/// what's in front of it, whether it has a dark halo around it, and whether it shows solid only
/// where nothing hides it (see [`Drawing::segment`]): thin and dotted where bricks are in front.
#[derive(Clone, Copy)]
pub struct Pen {
    pub color: Ink,
    pub pixels: f32,
    /// How much of its color shows (1: all).
    pub opacity: f32,
    pub on_top: bool,
    pub halo: bool,
    pub dotted_behind: bool,
    /// Whether it's dotted all along.
    pub dotted: bool,
    /// Whether a face it draws is filled too, see-through (see [`Drawing::fill`]).
    pub fills: bool,
}

impl Pen {
    const fn new(color: Ink, pixels: f32) -> Self {
        Self {
            color,
            pixels,
            opacity: 1.0,
            on_top: true,
            halo: true,
            dotted_behind: false,
            dotted: false,
            fills: false,
        }
    }

    /// Hidden by bricks in front of it, without a halo.
    const fn in_world(self) -> Self {
        Self {
            on_top: false,
            halo: false,
            ..self
        }
    }

    const fn without_halo(self) -> Self {
        Self {
            halo: false,
            ..self
        }
    }

    /// Solid where nothing hides it, thin and dotted where bricks are in front.
    const fn dotted_behind(self) -> Self {
        Self {
            dotted_behind: true,
            ..self
        }
    }

    const fn dotted(self) -> Self {
        Self {
            dotted: true,
            ..self
        }
    }

    /// Only `opacity` of its color showing.
    pub const fn faded(self, opacity: f32) -> Self {
        Self { opacity, ..self }
    }

    /// What bricks in front of its lines do to them.
    fn behind(self) -> Behind {
        if self.dotted_behind {
            Behind::Fades
        } else if self.on_top {
            Behind::Shows
        } else {
            Behind::Hides
        }
    }

    /// Its faces filled, see-through.
    const fn filling(self) -> Self {
        Self {
            fills: true,
            ..self
        }
    }
}

/// The box of a brick that can be resized, under the mouse or being resized, where the editor's
/// outline can't show it (see `brick_resize`'s outline).
pub const BOX: Pen = Pen::new(Ink::Foreground, 0.0).in_world();
/// The box beside the editor's outline: faint, as the outline shows the brick.
pub const FAINT_BOX: Pen = Pen::new(Ink::Foreground, 0.0).in_world().faded(0.35);
/// The box of a brick that can't be resized (no `BrickSize`).
pub const FIXED_BOX: Pen = Pen::new(Ink::Own([0.15, 0.15, 0.15]), 0.0).in_world();
/// The part being pointed at or dragged.
pub const PART: Pen = Pen::new(Ink::Accent, 3.5).dotted_behind().filling();
/// The box a resized brick had when grabbed (dashed).
pub const GHOST: Pen = Pen::new(Ink::Foreground, 1.0);
/// The brick a Bridge click would make (its faces filled, see-through).
pub const BRIDGE: Pen = Pen::new(Ink::Accent, 1.2).dotted_behind().filling();
/// Copies an array would make, past the few whose faces are filled (`array_tool`).
pub const COPY: Pen = Pen::new(Ink::Accent, 1.2).dotted_behind();
/// Many copies: the engine's thinnest lines, hidden by bricks in front.
pub const COPY_FAR: Pen = Pen::new(Ink::Accent, 0.0).in_world();
/// A part of a brick's model that can't drag its box (its brick can't be resized, or it's in the
/// middle of the box).
pub const FIXED_PART: Pen = Pen::new(Ink::Negative, 3.0).dotted_behind();
/// The box and part snapped to, and the point (where it can't show as a chip, see
/// [`Drawing::snap_mark`]).
pub const TARGET_BOX: Pen = Pen::new(Ink::Positive, 1.0);
pub const TARGET: Pen = Pen::new(Ink::Positive, 3.0).dotted_behind();
pub const SNAP_POINT: Pen = Pen::new(Ink::Positive, 2.0);
/// The stretch of an edge a snap point is halfway along, between two crossings.
pub const SPAN: Pen = Pen::new(Ink::Accent, 1.2);
/// From the dragged part to the point it snapped to, where they're apart (dashed): what it lines
/// up with.
pub const GUIDE: Pen = Pen::new(Ink::Accent, 1.2);
/// The selected spinners' curve (`spinner_curve`): its centre line, its nodes and handles' tips,
/// and its handles.
pub const CURVE: Pen = Pen::new(Ink::Own([0.0, 0.8, 0.55]), 1.2);
pub const CURVE_CONTROL: Pen = Pen::new(Ink::Own([0.0, 0.8, 0.55]), 2.0);
pub const CURVE_HANDLE: Pen = Pen::new(Ink::Own([0.0, 0.8, 0.55]), 1.0).without_halo();
/// From a curve's control the spinners hold back to where the mouse asks for it (dashed).
pub const CURVE_HELD: Pen = Pen::new(Ink::Own([1.0, 0.35, 0.2]), 1.5);
/// A spinner's hub, while it's under the mouse while fast editing.
pub const HUB: Pen = Pen::new(Ink::Own([0.55, 0.85, 1.0]), 1.5).in_world();
/// Where the mouse points while resizing, when the engine hides the cursor.
pub const POINTER: Pen = Pen::new(Ink::Own([1.0, 1.0, 1.0]), 2.0);

/// A constraint (`constraints`), its plane filled see-through; one chosen or with the mouse on it;
/// one that doesn't count (grey, dotted); the one a click would make, and the brick's piece it's of.
/// All in the guides' color, like the line tool's, both being what the tools go by: nothing of a
/// constraint is in the accent, which is for bricks.
pub const CONSTRAINT: Pen = Pen::new(Ink::Guide, 1.4).dotted_behind().filling();
pub const CONSTRAINT_LIT: Pen = Pen::new(Ink::Guide, 2.4).dotted_behind().filling();
pub const CONSTRAINT_OFF: Pen = Pen::new(Ink::Own([0.35, 0.35, 0.35]), 1.2)
    .without_halo()
    .faded(0.8)
    .dotted_behind()
    .dotted();
pub const CONSTRAINT_PREVIEW: Pen = Pen::new(Ink::Guide, 1.4).faded(0.8).dotted();
pub const CONSTRAINT_PIECE: Pen = Pen::new(Ink::Guide, 2.4).dotted_behind().filling();

/// A line moved bricks turn about or slide along (see `hinge`), its points, and what a click would
/// place: purple, the line tool's own.
pub const LINE: Pen = Pen::new(Ink::Guide, 1.8);
/// The line past its points: the thinnest, dotted, hidden by bricks in front of it.
pub const LINE_PAST: Pen = Pen::new(Ink::Guide, 0.0).in_world().dotted();
/// The circle a grabbed point goes round the line on.
pub const CIRCLE: Pen = Pen::new(Ink::Guide, 1.2);

/// How long a corner's marks along its edges are (pixels), and the pointer's cross.
const CORNER_MARK_PIXELS: f32 = 22.0;
const POINTER_PIXELS: f32 = 16.0;
/// How wide a snap point's mark is (pixels), and the marks at the ends of a span.
pub const MARK_PIXELS: f32 = 20.0;
pub const END_MARK_PIXELS: f32 = 10.0;
/// A halo's color, how far it reaches past its line on each side (pixels), and how much further
/// from the camera than its line it is (share of the distance), so the line shows in front of it.
const HALO_COLOR: [f32; 3] = [0.01, 0.01, 0.01];
const HALO_PIXELS: f32 = 1.5;
const HALO_BEHIND: f64 = 0.002;
/// A new snap point's mark: how much bigger it starts (share of its size) and how long it takes to
/// shrink back (seconds). It then holds still.
const POP_GROWTH: f32 = 0.8;
const POP_SECONDS: f64 = 0.2;
/// A dashed line's dashes and the gaps between them (pixels, about), and the most dashes it has.
const DASH_PIXELS: f32 = 6.0;
const GAP_PIXELS: f32 = 4.0;
const MAX_DASHES: f64 = 200.0;
/// A line where bricks hide it (see [`Pen::dotted_behind`]): its width, its dots and the gaps
/// between them (pixels).
const HIDDEN_PIXELS: f32 = 1.5;
const DOT_PIXELS: f32 = 2.5;
const DOT_GAP_PIXELS: f32 = 3.5;
/// How much nearer the camera than it is a line tested against the bricks' depth is drawn (share
/// of its distance), so that the faces of its own brick, which it lies on, don't hide it.
const DEPTH_BIAS: f64 = 0.01;
/// How much wider or thinner than its pen a line may look along it, and so where it's cut when it
/// would go past that: into stretches between which the distance to the camera changes by 1.25
/// times (so about how much wider one is than the next), counting 1 cm as the nearest (a line right
/// through the camera gets no endless tiny stretches).
const WIDTHS: WidthRule = WidthRule {
    ratio: 1.25,
    nearest: 1.0,
    thinnest: 0.5,
    widest: 3.0,
};

/// The shape marking a snap point, facing the screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    Square,
    /// Pointing up.
    Triangle,
    /// Pointing down.
    TriangleDown,
    Diamond,
    Circle,
    /// An X.
    Cross,
    /// An X in a square.
    BoxedCross,
    Hourglass,
    /// A +.
    Plus,
}

/// What bricks in front of a line do to it: nothing (it shows), hide it, or make it faint and thin.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Behind {
    Shows,
    Hides,
    Fades,
}

/// A line to show over the view (see `screen_lines`), in the vehicle, before bricks in front of it
/// are taken into account (`hidden`).
#[derive(Clone, Copy, Debug)]
pub struct Stroke {
    pub ends: [Vec3; 2],
    /// Linear, with alpha.
    pub color: [f32; 4],
    /// Its width (the canvas's units).
    pub units: f32,
    /// Whether it has a soft dark shadow round it.
    pub rim: bool,
    /// Its dashes and the gaps between them (the canvas's units); `None`: solid.
    pub dash: Option<[f32; 2]>,
    pub behind: Behind,
}

/// A line as it shows over the view, in the world (see [`Stroke`]).
#[derive(Clone, Copy, Debug)]
pub struct ScreenStroke {
    pub ends: [[f32; 3]; 2],
    pub color: [f32; 4],
    pub units: f32,
    pub rim: bool,
    pub dash: Option<[f32; 2]>,
}

/// The width over the view of a line of the thinnest pen (the canvas's units).
const THINNEST_UNITS: f32 = 1.1;
/// How much wider than its pen's pixels a line shows over the view: the pens were sized for the
/// engine's lines, which look heavier than the same width over the view.
const WIDTH_SCALE: f32 = 1.6;
/// How much longer than its pen's pixels a dash and its gap show over the view.
const DASH_SCALE: f32 = 2.0;

/// The dots of a dotted line `units` wide, and the gaps between them (the canvas's units).
pub fn dots(units: f32) -> [f32; 2] {
    [units, units * 2.2]
}

/// The normal (length 1) of the face going round `corners`, on the side away from `inside`.
pub fn face_normal(corners: &[Vec3], inside: Vec3) -> Option<Vec3> {
    let middle = geometry::scale(
        corners
            .iter()
            .fold([0.0; 3], |sum, &corner| geometry::add(sum, corner)),
        1.0 / corners.len().max(1) as f64,
    );
    // Newell's method: steady for any polygon going round.
    let mut normal = [0.0; 3];
    for (index, &a) in corners.iter().enumerate() {
        let b = corners[(index + 1) % corners.len()];
        normal[0] += (a[1] - b[1]) * (a[2] + b[2]);
        normal[1] += (a[2] - b[2]) * (a[0] + b[0]);
        normal[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    let normal = geometry::normalized(normal)?;
    let outward = geometry::dot(normal, geometry::sub(middle, inside)) >= 0.0;
    Some(if outward {
        normal
    } else {
        geometry::scale(normal, -1.0)
    })
}

/// `color` (linear) in sRGB, as the editor's outline takes it (it's drawn after tone mapping).
pub fn to_srgb(color: [f32; 3]) -> [f32; 3] {
    color.map(|linear| {
        if linear <= 0.003_130_8 {
            linear * 12.92
        } else {
            1.055 * linear.powf(1.0 / 2.4) - 0.055
        }
    })
}

/// The size of a pixel at a distance from the camera, and the screen's directions, in the vehicle.
#[derive(Clone, Copy)]
pub struct PixelSize {
    pub camera: Vec3,
    /// Centimeters per pixel per centimeter away.
    pub per_distance: f64,
    /// The directions going right and down on the screen, and into it (length 1).
    pub right: Vec3,
    pub down: Vec3,
    pub forward: Vec3,
}

impl PixelSize {
    /// The size of a pixel at `point`, in centimeters.
    pub fn at(&self, point: Vec3) -> f64 {
        geometry::length(geometry::sub(point, self.camera)) * self.per_distance
    }

    /// `pixels` pixels at `point`, in centimeters.
    fn of(&self, pixels: f32, point: Vec3) -> f64 {
        f64::from(pixels) * self.at(point)
    }
}

/// How big a mark of `pixels` is `seconds` after it showed up: bigger at first, quickly shrinking
/// to its size.
pub fn popped(pixels: f32, seconds: f64) -> f32 {
    let left = (1.0 - seconds / POP_SECONDS).max(0.0) as f32;
    pixels * (1.0 + POP_GROWTH * left * left)
}

/// A picture over the 3D view at a point, drawn by the game's UI (`snap_chip`): a snap point's
/// chip, or a corner's handle (see [`Picture`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Chip {
    /// Where the point is in the world.
    pub at: [f32; 3],
    pub picture: Picture,
    /// How wide it shows (the canvas's units; bigger while it pops up, see [`popped`]).
    pub size: f32,
}

/// How a constraint's chip looks (see [`Drawing::icon`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IconLook {
    Normal,
    /// Chosen: its colors the other way round.
    Chosen,
    /// Of a constraint that doesn't count: grey.
    Off,
}

/// How much bigger a chip is with the mouse on it.
const HOVERED_SIZE: f32 = 1.2;
/// How much of the guides' color the light color of their chips has.
const LIGHT_SHARE: f32 = 0.15;
/// The color of chips that don't count (sRGB).
const OFF_COLOR: [f32; 3] = [0.45, 0.45, 0.45];

/// A see-through fill of a face (see [`Drawing::fill`]).
#[derive(Clone, Debug)]
pub struct Fill {
    /// Going round it, in the world.
    pub corners: Vec<Vec3>,
    /// Linear.
    pub color: [f32; 3],
}

/// What shows this frame, as [`Drawing`] made it: lines, chips over the view, and see-through face
/// fills (polygons) and push/pull arrows as meshes (`face_mesh`), in the world.
#[derive(Default)]
pub struct Shown {
    pub lines: Vec<Line>,
    /// Lines over the view, in the vehicle (see `hidden`).
    pub strokes: Vec<Stroke>,
    pub chips: Vec<Chip>,
    pub fills: Vec<Fill>,
    pub arrows: Vec<Arrow>,
}

/// How far out of its face a fill is (pixels), so the face doesn't hide it.
const FILL_OUT_PIXELS: f32 = 1.0;
/// A push/pull arrow: how far off its face it starts, how long and how thick it is (pixels).
const ARROW_GAP_PIXELS: f32 = 6.0;
const ARROW_PIXELS: f32 = 56.0;
const ARROW_THICKNESS_PIXELS: f32 = 11.0;

/// What to show this frame: lines in the world, chips over the view, fills and arrows.
pub struct Drawing {
    lines: Vec<Line>,
    strokes: Vec<Stroke>,
    /// Drawn first, under all the lines.
    halos: Vec<Line>,
    chips: Vec<Chip>,
    fills: Vec<Fill>,
    arrows: Vec<Arrow>,
    pixels: PixelSize,
    /// Where the vehicle is in the world.
    vehicle: Frame,
    palette: Palette,
    /// Whether lines and chips show over the view (the game's UI could be used), or in the world.
    chips_show: bool,
}

impl Drawing {
    pub fn new(pixels: PixelSize, vehicle: Frame, palette: Palette, chips_show: bool) -> Self {
        Self {
            lines: Vec::new(),
            strokes: Vec::new(),
            halos: Vec::new(),
            chips: Vec::new(),
            fills: Vec::new(),
            arrows: Vec::new(),
            pixels,
            vehicle,
            palette,
            chips_show,
        }
    }

    /// What was drawn, the halos first among the lines.
    pub fn into_shown(self) -> Shown {
        let mut lines = self.halos;
        lines.extend(self.lines);
        Shown {
            lines,
            strokes: self.strokes,
            chips: self.chips,
            fills: self.fills,
            arrows: self.arrows,
        }
    }

    /// A see-through fill of the face going round `corners` (in the vehicle), `outward` its side
    /// out of the brick: just out of it, so the face doesn't hide it. In `pen`'s color.
    pub fn fill(&mut self, corners: &[Vec3], outward: Vec3, pen: Pen) {
        if corners.len() < 3 {
            return;
        }
        let middle = geometry::scale(
            corners
                .iter()
                .fold([0.0; 3], |sum, &corner| geometry::add(sum, corner)),
            1.0 / corners.len() as f64,
        );
        let out = geometry::scale(outward, self.pixels.of(FILL_OUT_PIXELS, middle));
        let corners = corners
            .iter()
            .map(|&corner| self.vehicle.point(geometry::add(corner, out)))
            .collect();
        let color = self.palette.ink(pen.color);
        self.fills.push(Fill { corners, color });
    }

    /// A push/pull arrow from `from` (a face's middle, in the vehicle) along `direction` (out of
    /// the face, length 1).
    pub fn arrow(&mut self, from: Vec3, direction: Vec3) {
        let pixel = self.pixels.at(from);
        let along = |pixels: f32| {
            geometry::add(from, geometry::scale(direction, f64::from(pixels) * pixel))
        };
        self.arrows.push(Arrow {
            tail: self.vehicle.point(along(ARROW_GAP_PIXELS)),
            tip: self.vehicle.point(along(ARROW_GAP_PIXELS + ARROW_PIXELS)),
            thickness: f64::from(ARROW_THICKNESS_PIXELS) * pixel,
        });
    }

    /// A line from `start` to `end`. With a pen [dotted behind](Pen::dotted_behind) bricks, twice:
    /// solid and tested against the bricks' depth (a bit nearer the camera, so its own brick's
    /// faces don't hide it), and on top thin and dotted in the same color, which only shows where
    /// the solid one is hidden (it's inside it elsewhere).
    pub fn segment(&mut self, start: Vec3, end: Vec3, pen: Pen) {
        if pen.dotted && !self.chips_show {
            let pen = Pen {
                dotted: false,
                ..pen
            };
            self.dashes(start, end, pen, DOT_PIXELS, DOT_GAP_PIXELS);
            return;
        }
        if self.chips_show {
            self.strokes.push(self.screen_stroke(start, end, pen, None));
            return;
        }
        if pen.on_top && pen.dotted_behind {
            let camera = self.pixels.camera;
            let nearer = |point: Vec3| {
                geometry::add(
                    point,
                    geometry::scale(geometry::sub(camera, point), DEPTH_BIAS),
                )
            };
            let solid = Pen {
                on_top: false,
                dotted_behind: false,
                ..pen
            };
            self.solid(nearer(start), nearer(end), solid);
            let dotted = Pen {
                pixels: HIDDEN_PIXELS.min(pen.pixels),
                halo: false,
                dotted_behind: false,
                ..pen
            };
            self.dashes(start, end, dotted, DOT_PIXELS, DOT_GAP_PIXELS);
            return;
        }
        self.solid(start, end, pen);
    }

    /// A line over the view from `start` to `end`, dashed as `dash` says (the canvas's units).
    fn screen_stroke(&self, start: Vec3, end: Vec3, pen: Pen, dash: Option<[f32; 2]>) -> Stroke {
        let [red, green, blue] = self.palette.ink(pen.color);
        let units = pen.pixels.max(THINNEST_UNITS) * WIDTH_SCALE;
        Stroke {
            ends: [start, end],
            color: [red, green, blue, pen.opacity],
            units,
            rim: pen.halo,
            dash: dash.or_else(|| pen.dotted.then(|| dots(units))),
            behind: pen.behind(),
        }
    }

    /// One line from `start` to `end`, unless it's long enough to go past [`WIDTHS`]'s limits.
    /// The thinnest pen has no width to limit.
    fn solid(&mut self, start: Vec3, end: Vec3, pen: Pen) {
        if pen.pixels <= 0.0 {
            self.stroke(start, end, pen, 0.0);
            return;
        }
        let camera = self.pixels.camera;
        let stretches = geometry::stretches(start, end, camera, &WIDTHS);
        let at = |share| geometry::lerp([start, end], share);
        for stretch in geometry::merged(stretches) {
            self.stroke(
                at(stretch.from),
                at(stretch.to),
                pen,
                stretch.width_distance,
            );
        }
    }

    /// One line and its halo, as wide as `pen` says at `width_distance` from the camera.
    fn stroke(&mut self, start: Vec3, end: Vec3, pen: Pen, width_distance: f64) {
        if pen.halo {
            self.halo(start, end, pen, width_distance);
        }
        let line = self.line(start, end, pen, width_distance);
        self.lines.push(line);
    }

    fn line(&self, start: Vec3, end: Vec3, pen: Pen, width_distance: f64) -> Line {
        Line {
            start: math::narrow(self.vehicle.point(start)),
            end: math::narrow(self.vehicle.point(end)),
            color: self.palette.ink(pen.color).map(|value| value * pen.opacity),
            thickness: (f64::from(pen.pixels) * width_distance * self.pixels.per_distance) as f32,
            on_top: pen.on_top,
        }
    }

    /// A dark line under the segment from `start` to `end`: wider, a bit longer at both ends, and a
    /// bit further from the camera (where it looks the same), so the segment shows in front of it
    /// whether or not the engine tests the depth of lines on top.
    fn halo(&mut self, start: Vec3, end: Vec3, pen: Pen, width_distance: f64) {
        let pixels = self.pixels;
        let along = geometry::normalized(geometry::sub(end, start)).unwrap_or_default();
        let moved = |point: Vec3, outward: f64| {
            let point = geometry::add(
                point,
                geometry::scale(along, outward * pixels.of(HALO_PIXELS, point)),
            );
            let behind = geometry::scale(geometry::sub(point, pixels.camera), HALO_BEHIND);
            geometry::add(point, behind)
        };
        let halo = Pen {
            color: Ink::Own(HALO_COLOR),
            pixels: pen.pixels + 2.0 * HALO_PIXELS,
            ..pen
        };
        let line = self.line(moved(start, -1.0), moved(end, 1.0), halo, width_distance);
        self.halos.push(line);
    }

    /// The twelve edges of a box, a pixel outside it all along (so it doesn't hide them, and on a
    /// giant brick they don't float away from it next to the camera).
    pub fn outline(&mut self, frame: &Frame, bounds: &Bounds, pen: Pen) {
        for along in 0..3 {
            let (a, b) = ((along + 1) % 3, (along + 2) % 3);
            for (side_a, side_b) in [(-1, -1), (-1, 1), (1, -1), (1, 1)] {
                let mut sides = [0; 3];
                sides[a] = side_a;
                sides[b] = side_b;
                sides[along] = -1;
                let start = bounds.point(sides);
                sides[along] = 1;
                let end = bounds.point(sides);
                let pixels = self.pixels;
                // A point along the edge at `share` of it, moved out by a pixel there; past the
                // edge's ends too, to meet the other edges at the corners.
                let out = |share: f64| {
                    let mut point = geometry::lerp([start, end], share);
                    let pixel = pixels.at(frame.point(point));
                    point[a] += f64::from(side_a) * pixel;
                    point[b] += f64::from(side_b) * pixel;
                    if share == 0.0 {
                        point[along] -= pixel;
                    } else if share == 1.0 {
                        point[along] += pixel;
                    }
                    frame.point(point)
                };
                if self.chips_show {
                    let stroke = self.screen_stroke(out(0.0), out(1.0), pen, None);
                    self.strokes.push(stroke);
                    continue;
                }
                let ends = (frame.point(start), frame.point(end));
                // Not merged: where it's moved out follows the distance, whatever its width does.
                for stretch in geometry::stretches(ends.0, ends.1, pixels.camera, &WIDTHS) {
                    let (from, to) = (out(stretch.from), out(stretch.to));
                    self.stroke(from, to, pen, stretch.width_distance);
                }
            }
        }
    }

    /// A box's twelve edges and, with a pen that [fills](Pen::filling), its six faces filled.
    pub fn see_through_box(&mut self, frame: &Frame, bounds: &Bounds, pen: Pen) {
        self.outline(frame, bounds, pen);
        if !pen.fills {
            return;
        }
        for axis in 0..3 {
            for side in [-1, 1] {
                let mut sides = [0; 3];
                sides[axis] = side;
                let face = Part { sides };
                let corners: Vec<Vec3> = face
                    .corners(bounds)
                    .iter()
                    .map(|&corner| frame.point(corner))
                    .collect();
                let outward =
                    geometry::sub(frame.point(sides.map(f64::from)), frame.point([0.0; 3]));
                if let Some(outward) = geometry::normalized(outward) {
                    self.fill(&corners, outward, pen);
                }
            }
        }
    }

    /// A part of a box: a face's outline, an edge, or marks along a corner's three edges.
    pub fn part(&mut self, frame: &Frame, bounds: &Bounds, part: Part, pen: Pen) {
        let corners = part.corners(bounds);
        match corners.len() {
            1 if self.chips_show => self.handle(frame.point(corners[0]), pen),
            1 => {
                let corner = corners[0];
                let mark = self.pixels.of(CORNER_MARK_PIXELS, frame.point(corner));
                for axis in 0..3 {
                    let mut toward = part.sides;
                    toward[axis] = -toward[axis];
                    let edge = geometry::sub(bounds.point(toward), corner);
                    let length = geometry::length(edge);
                    let end = geometry::add(
                        corner,
                        geometry::scale(edge, (mark / length.max(1e-6)).min(0.4)),
                    );
                    self.segment(frame.point(corner), frame.point(end), pen);
                }
            }
            2 => self.segment(frame.point(corners[0]), frame.point(corners[1]), pen),
            count => {
                for index in 0..count {
                    let next = (index + 1) % count;
                    self.segment(frame.point(corners[index]), frame.point(corners[next]), pen);
                }
                if pen.fills {
                    let outward = geometry::sub(
                        frame.point(part.sides.map(f64::from)),
                        frame.point([0.0; 3]),
                    );
                    if let Some(outward) = geometry::normalized(outward) {
                        let shown: Vec<Vec3> =
                            corners.iter().map(|&corner| frame.point(corner)).collect();
                        self.fill(&shown, outward, pen);
                    }
                }
            }
        }
    }

    /// A part of a brick's model: a face's outline, an edge, or marks along a vertex's edges.
    /// `place` moves the model's points (in the brick) first, e.g. where a resize took them.
    pub fn element(
        &mut self,
        frame: &Frame,
        model: &BrickModel,
        element: Element,
        pen: Pen,
        place: impl Fn(Vec3) -> Vec3,
    ) {
        match element {
            Element::Face(face) => {
                let edges: Vec<[Vec3; 2]> = model.face_edges(face).collect();
                for &[start, end] in &edges {
                    self.segment(frame.point(place(start)), frame.point(place(end)), pen);
                }
                if pen.fills {
                    let corners: Vec<Vec3> = edges
                        .iter()
                        .map(|&[start, _]| frame.point(place(start)))
                        .collect();
                    // Out of the brick: away from its middle.
                    if let Some(outward) = face_normal(&corners, frame.point([0.0; 3])) {
                        self.fill(&corners, outward, pen);
                    }
                }
            }
            Element::Edge(edge) => {
                let [start, end] = model.edge(edge);
                self.segment(frame.point(place(start)), frame.point(place(end)), pen);
            }
            Element::Vertex(vertex) if self.chips_show => {
                self.handle(frame.point(place(model.point(vertex))), pen)
            }
            Element::Vertex(vertex) => {
                let corner = place(model.point(vertex));
                let mark = self.pixels.of(CORNER_MARK_PIXELS, frame.point(corner));
                for neighbor in model.neighbors(vertex) {
                    let edge = geometry::sub(place(neighbor), corner);
                    let length = geometry::length(edge);
                    let end = geometry::add(
                        corner,
                        geometry::scale(edge, (mark / length.max(1e-6)).min(0.4)),
                    );
                    self.segment(frame.point(corner), frame.point(end), pen);
                }
            }
        }
    }

    /// A snap point's mark `size` pixels wide at `point`, facing the screen.
    pub fn mark(&mut self, mark: Mark, point: Vec3, size: f32, pen: Pen) {
        /// A point of a mark: x going right and y down on the screen, from -1 to 1.
        type Spot = (f64, f64);
        const X: [[Spot; 2]; 2] = [[(-0.8, -0.8), (0.8, 0.8)], [(-0.8, 0.8), (0.8, -0.8)]];
        const PLUS: [[Spot; 2]; 2] = [[(-1.0, 0.0), (1.0, 0.0)], [(0.0, -1.0), (0.0, 1.0)]];
        let square = vec![(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
        // A closed outline, and lines.
        let (outline, lines): (Vec<Spot>, &[[Spot; 2]]) = match mark {
            Mark::Square => (square, &[]),
            Mark::Triangle => (vec![(0.0, -1.0), (0.87, 0.5), (-0.87, 0.5)], &[]),
            Mark::TriangleDown => (vec![(0.0, 1.0), (0.87, -0.5), (-0.87, -0.5)], &[]),
            Mark::Diamond => (vec![(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)], &[]),
            Mark::Circle => (
                (0..12)
                    .map(|step| {
                        let angle = TAU * f64::from(step) / 12.0;
                        (angle.cos(), angle.sin())
                    })
                    .collect(),
                &[],
            ),
            Mark::Cross => (Vec::new(), &X),
            Mark::BoxedCross => (square, &X),
            Mark::Hourglass => (
                vec![(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)],
                &[],
            ),
            Mark::Plus => (Vec::new(), &PLUS),
        };
        let half = self.pixels.of(size, point) / 2.0;
        let (right, down) = (self.pixels.right, self.pixels.down);
        let at = |(x, y): Spot| {
            geometry::add(
                point,
                geometry::add(
                    geometry::scale(right, x * half),
                    geometry::scale(down, y * half),
                ),
            )
        };
        let around =
            (0..outline.len()).map(|index| [outline[index], outline[(index + 1) % outline.len()]]);
        let segments: Vec<[Vec3; 2]> = around
            .chain(lines.iter().copied())
            .map(|ends| ends.map(at))
            .collect();
        for [start, end] in segments {
            self.segment(start, end, pen);
        }
    }

    /// A snap point's mark on a face: a square `size` pixels wide lying in its plane (across
    /// `normal`, length 1) at `point`, and a short line out of it along the normal.
    pub fn flat_mark(&mut self, point: Vec3, normal: Vec3, size: f32, pen: Pen) {
        let half = self.pixels.of(size, point) / 2.0;
        // Two directions in the plane, the first one level on the screen if it can be.
        let Some(first) = geometry::normalized(geometry::cross(normal, self.pixels.down))
            .or_else(|| geometry::normalized(geometry::cross(normal, self.pixels.right)))
        else {
            return;
        };
        let second = geometry::cross(normal, first);
        let at = |x: f64, y: f64| {
            geometry::add(
                point,
                geometry::add(
                    geometry::scale(first, x * half),
                    geometry::scale(second, y * half),
                ),
            )
        };
        let corners = [at(-1.0, -1.0), at(1.0, -1.0), at(1.0, 1.0), at(-1.0, 1.0)];
        for index in 0..4 {
            self.segment(corners[index], corners[(index + 1) % 4], pen);
        }
        self.segment(
            point,
            geometry::add(point, geometry::scale(normal, half)),
            pen,
        );
    }

    /// The mark of a snap point of the kind `mark` (`None`: on a face, across `normal` if known)
    /// at `point`, `seconds` after it was found, in `pen`'s color: a chip over the view (see
    /// [`Chip`]), or where chips can't show, lines (a face's lying on it), popping up from bigger.
    pub fn snap_mark(
        &mut self,
        mark: Option<Mark>,
        point: Vec3,
        normal: Option<Vec3>,
        seconds: f64,
        pen: Pen,
    ) {
        if self.chips_show {
            let picture = Picture::Snap {
                mark,
                ring: to_srgb(self.palette.ink(pen.color)),
                body: to_srgb(self.palette.panel),
            };
            self.chips.push(Chip {
                at: math::narrow(self.vehicle.point(point)),
                picture,
                size: popped(picture.units(), seconds),
            });
            return;
        }
        let size = popped(MARK_PIXELS, seconds);
        match (mark, normal) {
            (Some(mark), _) => self.mark(mark, point, size, pen),
            (None, Some(normal)) => self.flat_mark(point, normal, size, pen),
            (None, None) => self.mark(Mark::Square, point, size, pen),
        }
    }

    /// A corner's handle at `point` (in the vehicle), over the view, in `pen`'s color.
    fn handle(&mut self, point: Vec3, pen: Pen) {
        let picture = Picture::Handle {
            fill: to_srgb(self.palette.ink(pen.color)),
        };
        self.chips.push(Chip {
            at: math::narrow(self.vehicle.point(point)),
            picture,
            size: picture.units(),
        });
    }

    /// A constraint's `icon` in a round chip at `point` (in the vehicle), over the view: a point's,
    /// or what the constraint is; bigger while `hovered`. Where chips can't show, a point's cross
    /// or circle as lines.
    pub fn icon(&mut self, icon: Icon, point: Vec3, look: IconLook, hovered: bool) {
        if !self.chips_show {
            let pen = match look {
                IconLook::Off => CONSTRAINT_OFF,
                IconLook::Normal if !hovered => CONSTRAINT,
                _ => CONSTRAINT_LIT,
            };
            match icon {
                Icon::Relative => self.mark(Mark::Cross, point, END_MARK_PIXELS, pen),
                Icon::Global => self.mark(Mark::Circle, point, END_MARK_PIXELS, pen),
                _ => {}
            }
            return;
        }
        let color = match look {
            IconLook::Off => OFF_COLOR,
            _ => to_srgb(self.palette.guide),
        };
        let light = color.map(|value| 1.0 - (1.0 - value) * LIGHT_SHARE);
        let is_point = matches!(icon, Icon::Relative | Icon::Global);
        let (ring, body, shape) = match (look, is_point) {
            (IconLook::Chosen, true) => (light, light, color),
            (IconLook::Chosen, false) => (light, color, light),
            (_, true) => (color, color, light),
            (_, false) => (color, to_srgb(self.palette.panel), light),
        };
        let picture = Picture::Round {
            icon,
            ring,
            body,
            shape,
        };
        let bigger = if hovered { HOVERED_SIZE } else { 1.0 };
        self.chips.push(Chip {
            at: math::narrow(self.vehicle.point(point)),
            picture,
            size: picture.units() * bigger,
        });
    }

    /// Where the camera is, in the vehicle.
    pub fn camera(&self) -> Vec3 {
        self.pixels.camera
    }

    /// The size of a pixel at `point`, in centimeters.
    pub fn pixel_at(&self, point: Vec3) -> f64 {
        self.pixels.at(point)
    }

    /// How long the segment from `start` to `end` looks (pixels, about: at its middle's distance).
    pub fn pixels_between(&self, start: Vec3, end: Vec3) -> f64 {
        let middle = geometry::scale(geometry::add(start, end), 0.5);
        geometry::length(geometry::sub(end, start)) / self.pixels.at(middle)
    }

    /// A dashed line from `start` to `end`.
    pub fn dashed(&mut self, start: Vec3, end: Vec3, pen: Pen) {
        self.dashes(start, end, pen, DASH_PIXELS, GAP_PIXELS);
    }

    /// A line from `start` to `end` in dashes `dash_pixels` long, `gap_pixels` apart (about).
    fn dashes(&mut self, start: Vec3, end: Vec3, pen: Pen, dash_pixels: f32, gap_pixels: f32) {
        if self.chips_show {
            let dash = Some([dash_pixels * DASH_SCALE, gap_pixels * DASH_SCALE]);
            self.strokes.push(self.screen_stroke(start, end, pen, dash));
            return;
        }
        let pixels = self.pixels_between(start, end);
        let period = f64::from(dash_pixels + gap_pixels);
        let count = (pixels / period).ceil().clamp(1.0, MAX_DASHES) as usize;
        let dash = f64::from(dash_pixels) / period;
        let along = geometry::sub(end, start);
        let at = |share: f64| geometry::add(start, geometry::scale(along, share / count as f64));
        for index in 0..count {
            let from = index as f64;
            self.segment(at(from), at(from + dash), pen);
        }
    }

    /// A small upright cross at `point`, like the screen's cursor.
    pub fn pointer(&mut self, point: Vec3, pen: Pen) {
        let half = self.pixels.of(POINTER_PIXELS, point) / 2.0;
        for direction in [self.pixels.right, self.pixels.down] {
            let offset = geometry::scale(direction, half);
            self.segment(
                geometry::sub(point, offset),
                geometry::add(point, offset),
                pen,
            );
        }
    }
}
