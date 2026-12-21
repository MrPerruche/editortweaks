//! The Bridge submode of Fast Edit (`docs/fast-edit-mode.md`, "Round 2: Bridge"): a click on a
//! piece of a brick's box (a corner, an edge or a face), then on one of another brick (or of the
//! same one), makes a new brick spanning them. Before the second click, the brick it would make
//! shows while the mouse is on a piece; each press of R ([`keybinds::NEXT_ORIENTATION`]) shows the
//! next way to make it (rolled, on the other side). The ways come from `fast_geometry::bridge`.
//!
//! The new brick is a copy of the first resizable brick of the two (its class, color and other
//! properties), sized and placed to fill the bridge: its longest axis along it, its thinnest
//! through it (see `bridge::fit`), as thick and wide as it is where the pieces leave that free.
//! It's made as coop receives bricks: the brick saved as a vehicle of its own and loaded back,
//! added to the vehicle, then resized and placed, all one editor operation (one undo step; in a
//! coop session, sent as any new brick). It ends up the selection, as pasted bricks do.
//!
//! Not yet: counterparts in mirror mode, model and spinner pieces (only boxes'), and a face to an
//! edge.

use std::collections::HashSet;

use brickrust::ue::coreuobject::UObjectBase;
use fast_geometry::bridge::{self, Face, NoBridge, Span};

use super::Game;
use super::geometry::{Bounds, Frame, Vec3};
use super::parts::Part;
use super::scene::Placed;
use crate::features::keybinds;
use crate::game::brick_editor;
use crate::game::weak_object::WeakObject;
use crate::math::{self, Quat};
use crate::prelude::*;

/// A piece clicked or pointed at, as it was then.
#[derive(Clone)]
pub struct Anchor {
    pub object: WeakObject,
    pub part: Part,
    /// Its brick's place and box then.
    pub frame: Frame,
    pub bounds: Bounds,
    /// Its brick's `BrickSize`, if it has one.
    pub size: Option<Vec3>,
    pub piece: bridge::Piece,
    /// From its brick's middle to the piece: planks lie on that side.
    pub outward: Vec3,
}

impl Anchor {
    /// `part` of `placed`, `size` its `BrickSize` if it's scalable.
    pub fn new(placed: &Placed, part: Part, size: Option<Vec3>) -> Self {
        let (frame, bounds) = (placed.frame, placed.bounds);
        let middle = frame.point(bounds.point([0; 3]));
        let at = frame.point(bounds.point(part.sides));
        Self {
            object: placed.object,
            part,
            frame,
            bounds,
            size: size.filter(|_| placed.scalable),
            piece: piece_of(&frame, &bounds, part),
            outward: math::sub(at, middle),
        }
    }

    fn is_same(&self, other: &Anchor) -> bool {
        self.object == other.object && self.part == other.part
    }
}

/// A part of a box in the vehicle, as `bridge` takes it.
fn piece_of(frame: &Frame, bounds: &Bounds, part: Part) -> bridge::Piece {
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

/// The submode's state: the first piece clicked, and the bridges to the piece pointed at.
pub struct BridgeTool {
    pub first: Option<Anchor>,
    /// The piece pointed at, the ways to bridge to it, and the one shown.
    pub second: Option<Anchor>,
    pub spans: Vec<Span>,
    pub choice: usize,
    /// Why there's no bridge to the piece pointed at.
    pub refused: Option<NoBridge>,
    /// Whether R was held at the last frame.
    next_held: bool,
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
            next_held: false,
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

    /// Points at `second` (the piece under the mouse, if a box's): the ways to bridge to it from
    /// the first piece, R choosing.
    pub fn point(&mut self, second: Option<Anchor>) {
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
        let Some(source) = source(first, second) else {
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

    /// A click: on a piece, the first one, or the second (the brick is ordered); elsewhere, the
    /// first one is forgotten. What to tell the player, if anything.
    pub fn click(&mut self) -> Option<&'static str> {
        let Some(second) = self.second.clone() else {
            self.first = None;
            return None;
        };
        let Some(first) = self.first.clone() else {
            self.first = Some(second);
            return Some("Bridge from here: now click another piece");
        };
        if first.is_same(&second) {
            self.first = None;
            return Some("Bridge cancelled");
        }
        let Some(source) = source(&first, &second) else {
            return Some("Bridges copy a resizable brick: click one of those");
        };
        let Some(span) = self.shown() else {
            return Some(match self.refused {
                Some(NoBridge::Touching) => "They touch: nothing to bridge",
                Some(NoBridge::NotFacing) => "These faces don't face each other",
                Some(NoBridge::NotYet) | None => "A face bridges to a face or a corner (for now)",
            });
        };
        self.order = Some(order(source, span));
        self.first = None;
        self.spans.clear();
        None
    }

    /// The box of the brick that would be made: where it goes and its size.
    pub fn preview(&self) -> Option<(Frame, Bounds)> {
        let span = self.shown()?;
        let source = source(self.first.as_ref()?, self.second.as_ref()?)?;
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

/// The brick a bridge copies: the first of the two that can be resized.
fn source<'a>(first: &'a Anchor, second: &'a Anchor) -> Option<&'a Anchor> {
    [first, second]
        .into_iter()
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
        let before: HashSet<*mut UObjectBase> =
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
                if !game
                    .spawn
                    .set(object, math::narrow(location), math::narrow(rotation))
                {
                    return Err("bricks' places weren't found".into());
                }
                // A load leaves the operation marked unmodified (as from undo): it changed things.
                game.editor
                    .clear_open_bits(editor, brick_editor::UNMODIFIED);
                Ok(kept)
            })();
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
