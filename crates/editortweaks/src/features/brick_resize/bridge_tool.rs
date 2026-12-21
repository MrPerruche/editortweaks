//! The Bridge submode of Fast Edit (`docs/fast-edit-mode.md`, "Round 2: Bridge"): a click on a
//! piece of a brick's box (a corner, an edge or a face), then on one of another brick (or of the
//! same one), makes a new brick spanning them. Before the second click, the brick it would make
//! shows while the mouse is on a piece; each press of R ([`keybinds::NEXT_ORIENTATION`]) shows the
//! next way to make it (rolled, on the other side). The ways come from `fast_geometry::bridge`.
//!
//! The new brick is a copy of the first resizable brick of the two (its class, color and other
//! properties), else of a resizable brick selected (neither resizable and none selected: nothing,
//! told), sized and placed to fill the bridge: its longest axis along it, its thinnest through it
//! (see `bridge::fit`), as thick and wide as it is where the pieces leave that free. It's made as
//! coop receives bricks: the brick saved as a vehicle of its own and loaded back, added to the
//! vehicle, then resized and placed, all one editor operation (one undo step; in a coop session,
//! sent as any new brick). With mirror mode on, a second copy goes at its mirror image (unless the
//! bridge is its own mirror image, across the plane), which the game pairs with it. The new bricks
//! end up the selection, as pasted bricks do.
//!
//! A click picks pieces, so selecting there takes a double click on a brick (Shift: adds it): the
//! first click only marked a piece, which the second forgets. A slower second click on the first
//! piece cancels it.
//!
//! With models on, the model's pieces count: a vertex as a corner, an edge as an edge, a face as
//! the rectangle around it. Not yet: tilted faces and edges at an angle to a face (a wedge's).

use std::collections::HashSet;
use std::time::Instant;

use brickrust::ue::coreuobject::UObjectBase;
use fast_geometry::bridge::{self, Face, NoBridge, Span};

use super::Game;
use super::draw::{self, Drawing};
use super::geometry::{Bounds, Frame, Vec3};
use super::model::{BrickModel, Element};
use super::scene::{Piece, Placed};
use crate::features::keybinds;
use crate::features::precise_moves;
use crate::game::brick_editor;
use crate::game::weak_object::WeakObject;
use crate::math::{self, Quat};
use crate::platform::keyboard;
use crate::prelude::*;

/// A piece clicked or pointed at, as it was then.
#[derive(Clone)]
pub struct Anchor {
    pub object: WeakObject,
    /// The piece, as the scene has it (to draw it).
    pub shown: Piece,
    /// Its brick's place, box and model then.
    pub frame: Frame,
    pub bounds: Bounds,
    model: Option<BrickModel>,
    /// Its brick's `BrickSize`, if it has one.
    pub size: Option<Vec3>,
    pub piece: bridge::Piece,
    /// From its brick's middle to the piece: planks lie on that side.
    pub outward: Vec3,
}

impl Anchor {
    /// `shown` of `placed`, `size` its `BrickSize` if it's scalable. `None` for a spinner's own
    /// pieces (not bridged yet).
    pub fn new(placed: &Placed, shown: Piece, size: Option<Vec3>) -> Option<Self> {
        let (frame, bounds) = (placed.frame, placed.bounds);
        let model = match shown {
            Piece::Model(_) => Some(placed.model.clone()?),
            _ => None,
        };
        let (piece, at) = match shown {
            Piece::Box(part) => {
                let at = frame.point(bounds.point(part.sides));
                (box_piece(&frame, &bounds, part), at)
            }
            Piece::Model(element) => model_piece(&frame, model.as_ref()?, element)?,
            Piece::Spinner(_) => return None,
        };
        let middle = frame.point(bounds.point([0; 3]));
        Some(Self {
            object: placed.object,
            shown,
            frame,
            bounds,
            model,
            size: size.filter(|_| placed.scalable),
            piece,
            outward: math::sub(at, middle),
        })
    }

    fn is_same(&self, other: &Anchor) -> bool {
        self.object == other.object && self.shown == other.shown
    }

    /// Draws the piece.
    pub fn draw(&self, drawing: &mut Drawing, pen: draw::Pen) {
        match (self.shown, &self.model) {
            (Piece::Box(part), _) => drawing.part(&self.frame, &self.bounds, part, pen),
            (Piece::Model(element), Some(model)) => {
                drawing.element(&self.frame, model, element, pen, |point| point)
            }
            _ => {}
        }
    }
}

/// A part of a box in the vehicle, as `bridge` takes it.
fn box_piece(frame: &Frame, bounds: &Bounds, part: super::parts::Part) -> bridge::Piece {
    let corners: Vec<Vec3> = part
        .corners(bounds)
        .into_iter()
        .map(|corner| frame.point(corner))
        .collect();
    match part.dimensions_fixed() {
        3 => bridge::Piece::Corner(corners[0]),
        2 => bridge::Piece::Edge([corners[0], corners[1]]),
        _ => {
            let axis = part.axes().next().unwrap_or(0);
            let (first, second) = ((axis + 1) % 3, (axis + 2) % 3);
            bridge::Piece::Face(Face {
                center: frame.point(bounds.point(part.sides)),
                normal: math::scale(frame.axes[axis], f64::from(part.sides[axis])),
                axes: [frame.axes[first], frame.axes[second]],
                half: [first, second].map(|axis| bounds.extent(axis).abs() / 2.0),
            })
        }
    }
}

/// A piece of a model in the vehicle, as `bridge` takes it, and its point (a face's middle): a
/// face as the rectangle around it, along its first edge.
fn model_piece(
    frame: &Frame,
    model: &BrickModel,
    element: Element,
) -> Option<(bridge::Piece, Vec3)> {
    match element {
        Element::Vertex(vertex) => {
            let point = frame.point(model.point(vertex));
            Some((bridge::Piece::Corner(point), point))
        }
        Element::Edge(edge) => {
            let ends = model.edge(edge).map(|end| frame.point(end));
            let middle = math::scale(math::add(ends[0], ends[1]), 0.5);
            Some((bridge::Piece::Edge(ends), middle))
        }
        Element::Face(face) => {
            let normal = math::normalized(frame.direction(model.normal(face)))?;
            let points: Vec<Vec3> = model
                .face_edges(face)
                .flatten()
                .map(|point| frame.point(point))
                .collect();
            let first = points.chunks(2).find_map(|ends| {
                let along = math::sub(*ends.get(1)?, ends[0]);
                math::normalized(math::sub(
                    along,
                    math::scale(normal, math::dot(along, normal)),
                ))
            })?;
            let axes = [first, math::cross(normal, first)];
            let origin = frame.point(model.center(face));
            let ranges = axes.map(|axis| {
                points
                    .iter()
                    .fold((f64::MAX, f64::MIN), |(low, high), &point| {
                        let at = math::dot(math::sub(point, origin), axis);
                        (low.min(at), high.max(at))
                    })
            });
            let center = math::add(
                origin,
                math::add(
                    math::scale(axes[0], (ranges[0].0 + ranges[0].1) / 2.0),
                    math::scale(axes[1], (ranges[1].0 + ranges[1].1) / 2.0),
                ),
            );
            let half = ranges.map(|(low, high)| (high - low) / 2.0);
            let face = Face {
                center,
                normal,
                axes,
                half,
            };
            Some((bridge::Piece::Face(face), center))
        }
    }
}

/// A brick to make: a copy of `source`, sized and placed.
pub struct Order {
    pub source: WeakObject,
    /// The size it's asked for, and the source's (its box scales with it).
    pub size: Vec3,
    pub source_size: Vec3,
    /// The middle of the source's box in its own space.
    pub middle: Vec3,
    pub rotation: Quat,
    /// Where the new box's middle goes (in the vehicle).
    pub center: Vec3,
}

/// What a click did.
pub enum Clicked {
    Nothing,
    /// Something to tell the player.
    Told(&'static str),
    /// A double click: the game selects what's under the mouse.
    Select,
}

/// The submode's state: the first piece clicked, and the bridges to the piece pointed at.
pub struct BridgeTool {
    pub first: Option<Anchor>,
    /// The piece pointed at, the ways to bridge to it, and the one shown.
    pub second: Option<Anchor>,
    pub spans: Vec<Span>,
    pub choice: usize,
    /// Why there's no bridge to the piece pointed at.
    pub refused: Option<NoBridge>,
    /// A resizable brick selected, to copy when neither piece's brick is resizable.
    selected: Option<Anchor>,
    /// Whether R was held at the last frame.
    next_held: bool,
    /// When the first piece was clicked last.
    clicked_at: Option<Instant>,
    /// A brick to make at the end of the tick, outside the lock.
    pub order: Option<Order>,
}

impl BridgeTool {
    pub const fn new() -> Self {
        Self {
            first: None,
            second: None,
            spans: Vec::new(),
            choice: 0,
            refused: None,
            selected: None,
            next_held: false,
            clicked_at: None,
            order: None,
        }
    }

    /// Forgets the pieces (out of the submode).
    pub fn forget(&mut self) {
        self.first = None;
        self.second = None;
        self.spans.clear();
        self.refused = None;
    }

    /// Whether a brick to copy is needed besides the pieces' (the first piece's and `second`):
    /// neither is resizable.
    pub fn needs_selected(&self, second: Option<&Anchor>) -> bool {
        let resizable = |anchor: Option<&Anchor>| anchor.is_some_and(|a| a.size.is_some());
        self.first.is_some() && !resizable(self.first.as_ref()) && !resizable(second)
    }

    /// Points at `second` (the piece under the mouse, if one that bridges): the ways to bridge to
    /// it from the first piece, R choosing. `selected`: a resizable brick selected (looked for if
    /// [`Self::needs_selected`]).
    pub fn point(&mut self, second: Option<Anchor>, selected: Option<Anchor>) {
        self.selected = selected;
        let next = keybinds::NEXT_ORIENTATION.is_held();
        let pressed = next && !self.next_held;
        self.next_held = next;
        let changed = match (&self.second, &second) {
            (Some(before), Some(now)) => !before.is_same(now),
            (None, None) => false,
            _ => true,
        };
        self.second = second;
        if changed {
            self.choice = 0;
        }
        let (Some(first), Some(second)) = (&self.first, &self.second) else {
            self.spans.clear();
            self.refused = None;
            return;
        };
        if first.is_same(second) {
            self.spans.clear();
            self.refused = None;
            return;
        }
        let Some(source) = source(first, second, self.selected.as_ref()) else {
            self.spans.clear();
            self.refused = None;
            return;
        };
        let profile = bridge::profile_of(extents(&source.bounds));
        let hints = hints(first, second);
        match bridge::bridges(&first.piece, &second.piece, profile, &hints) {
            Ok(spans) => {
                self.spans = spans;
                self.refused = None;
            }
            Err(why) => {
                self.spans.clear();
                self.refused = Some(why);
            }
        }
        if pressed && !self.spans.is_empty() {
            self.choice = (self.choice + 1) % self.spans.len();
        }
        self.choice = self.choice.min(self.spans.len().saturating_sub(1));
    }

    /// The bridge shown, if any.
    pub fn shown(&self) -> Option<&Span> {
        self.spans.get(self.choice)
    }

    /// A click: on a piece, the first one, or the second (the brick is ordered); on the first
    /// again, a double click or a cancel; elsewhere, the first one is forgotten.
    pub fn click(&mut self) -> Clicked {
        let now = Instant::now();
        let clicked_at = self.clicked_at.take();
        let Some(second) = self.second.clone() else {
            self.first = None;
            return Clicked::Nothing;
        };
        let Some(first) = self.first.clone() else {
            self.first = Some(second);
            self.clicked_at = Some(now);
            return Clicked::Told("Bridge from here: now click another piece");
        };
        if first.is_same(&second) {
            self.first = None;
            if super::DOUBLE_CLICK_SELECTS
                && clicked_at.is_some_and(|at| now - at <= keyboard::double_click_time())
            {
                return Clicked::Select;
            }
            return Clicked::Told("Bridge cancelled");
        }
        let Some(source) = source(&first, &second, self.selected.as_ref()) else {
            return Clicked::Told("Bridges copy a resizable brick: click one, or select one first");
        };
        let Some(span) = self.shown() else {
            return Clicked::Told(match self.refused {
                Some(NoBridge::Touching) => "They touch: nothing to bridge",
                Some(NoBridge::NotFacing) => "These faces don't face each other",
                Some(NoBridge::SameWay) => "These faces point the same way: nothing between them",
                Some(NoBridge::Tilted) => "At an angle: that needs a wedge (not yet)",
                None => "No bridge here",
            });
        };
        self.order = Some(order(source, span));
        self.first = None;
        self.spans.clear();
        Clicked::Nothing
    }

    /// The box of the brick that would be made: where it goes and its size.
    pub fn preview(&self) -> Option<(Frame, Bounds)> {
        let span = self.shown()?;
        let source = source(
            self.first.as_ref()?,
            self.second.as_ref()?,
            self.selected.as_ref(),
        )?;
        let fit = bridge::fit(span, extents(&source.bounds));
        let half = math::scale(fit.extents, 0.5);
        let frame = Frame::new(span.center, quat(fit.rotation));
        let bounds = Bounds {
            min: math::scale(half, -1.0),
            max: half,
        };
        Some((frame, bounds))
    }
}

/// The brick a bridge copies: the first of the two that can be resized, else the one selected.
fn source<'a>(
    first: &'a Anchor,
    second: &'a Anchor,
    selected: Option<&'a Anchor>,
) -> Option<&'a Anchor> {
    [Some(first), Some(second), selected]
        .into_iter()
        .flatten()
        .find(|anchor| anchor.size.is_some())
}

fn extents(bounds: &Bounds) -> Vec3 {
    core::array::from_fn(|axis| bounds.extent(axis).abs())
}

fn quat([x, y, z, w]: [f64; 4]) -> Quat {
    Quat { x, y, z, w }
}

/// Directions a bridge lines up with: away from the first brick at its piece (the side a plank
/// lies on: the first hint), and both bricks' axes (a strut's roll, squared up with the bricks
/// first between corners).
fn hints(first: &Anchor, second: &Anchor) -> Vec<Vec3> {
    let axes = first.frame.axes.into_iter().chain(second.frame.axes);
    let corners = matches!(
        (first.piece, second.piece),
        (bridge::Piece::Corner(_), bridge::Piece::Corner(_))
    );
    if corners {
        axes.chain([first.outward]).collect()
    } else {
        [first.outward].into_iter().chain(axes).collect()
    }
}

fn order(source: &Anchor, span: &Span) -> Order {
    let source_extents = extents(&source.bounds);
    let fit = bridge::fit(span, source_extents);
    let source_size = source.size.unwrap_or([1.0; 3]);
    let size = core::array::from_fn(|axis| {
        if source_extents[axis] > 0.0 {
            source_size[axis] * fit.extents[axis] / source_extents[axis]
        } else {
            source_size[axis]
        }
    });
    Order {
        source: source.object,
        size,
        source_size,
        middle: source.bounds.point([0; 3]),
        rotation: quat(fit.rotation),
        center: span.center,
    }
}

/// How far apart (cm) a bridge and its mirror image must be for mirror mode to make the second.
const MIRROR_APART_CM: f64 = 1.0;

/// Makes the brick `order` asks for (see the module's doc). Logs what went wrong, if anything.
///
/// # Safety
/// `editor` must be the live editor ticking. Game thread only, holding no lock of this feature:
/// the load tells the editor and other features about the new brick.
pub unsafe fn make(game: &Game, editor: *mut UObjectBase, order: Order) {
    let Some(archive) = &game.archive else {
        log!("can't make a bridge: the game's vehicle archive wasn't found");
        return;
    };
    let Some(source) = order.source.get() else {
        return;
    };
    // SAFETY: per the contract; the source is a live brick of the editor's vehicle, and every
    // object the editor lists is live until the operation ends.
    unsafe {
        let component = game.bricks.interface(editor);
        if component.is_null() {
            return;
        }
        let saved = match archive.save(component, &[source]) {
            Ok(saved) => saved,
            Err(reason) => {
                log!("can't make a bridge: {reason}");
                return;
            }
        };
        let mut before: HashSet<*mut UObjectBase> =
            game.bricks.editor_objects(editor).iter().copied().collect();
        if !game.spawn.known() {
            game.spawn.learn(before.iter().copied());
        }
        let mut outcome = Err(String::new());
        game.editor.operation(editor, super::CHANGED, || {
            outcome = (|| {
                archive.load(component, &saved, true, true)?;
                let made: Vec<_> = game
                    .bricks
                    .editor_objects(editor)
                    .iter()
                    .copied()
                    .filter(|object| !before.contains(object))
                    .collect();
                let &[object] = made.as_slice() else {
                    return Err(format!("{} new objects instead of 1", made.len()));
                };
                before.extend(made.iter().copied());
                let kept = game
                    .sizes
                    .resize(object, math::narrow(order.size), false)
                    .map_or(order.size, math::widen);
                // Its box's middle scales with its size, from the source's.
                let middle: Vec3 = core::array::from_fn(|axis| {
                    if order.source_size[axis] != 0.0 {
                        order.middle[axis] * kept[axis] / order.source_size[axis]
                    } else {
                        order.middle[axis]
                    }
                });
                let location = math::sub(order.center, order.rotation.rotate(middle));
                let rotation = order.rotation.to_rotator();
                let (location, rotation) = (math::narrow(location), math::narrow(rotation));
                if !game.spawn.set(object, location, rotation) {
                    return Err("bricks' places weren't found".into());
                }
                if let Some(mirror) = &game.mirror
                    && let Some(axis) = mirror.axis()
                {
                    let (mirrored, turned) =
                        precise_moves::mirrored(mirror, object, location, rotation, axis);
                    let apart =
                        math::length(math::sub(math::widen(mirrored), math::widen(location)));
                    // On the plane, the bridge is its own mirror image: one is enough.
                    if apart > MIRROR_APART_CM {
                        archive.load(component, &saved, true, true)?;
                        let made: Vec<_> = game
                            .bricks
                            .editor_objects(editor)
                            .iter()
                            .copied()
                            .filter(|object| !before.contains(object))
                            .collect();
                        let &[counterpart] = made.as_slice() else {
                            return Err(format!("{} mirrored objects instead of 1", made.len()));
                        };
                        let size = game
                            .mirrored_sizes
                            .as_ref()
                            .and_then(|sizes| sizes.of_counterpart(counterpart, math::narrow(kept)))
                            .unwrap_or(math::narrow(kept));
                        game.sizes.resize(counterpart, size, false);
                        game.spawn.set(counterpart, mirrored, turned);
                    }
                }
                Ok(kept)
            })();
            // A load leaves the operation marked unmodified (as from undo): it changed things,
            // even if something went wrong after (the new brick is undone with the rest).
            game.editor
                .clear_open_bits(editor, brick_editor::UNMODIFIED);
        });
        match outcome {
            Ok(kept) => log!(
                "bridge made: size {:.1} x {:.1} x {:.1} (asked {:.1} x {:.1} x {:.1})",
                kept[0],
                kept[1],
                kept[2],
                order.size[0],
                order.size[1],
                order.size[2]
            ),
            Err(reason) => log!("can't make a bridge: {reason}"),
        }
    }
}
