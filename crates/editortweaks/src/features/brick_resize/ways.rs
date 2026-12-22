//! Ways: how dragging a kind of piece acts in the Resize submode, switched over a piece of that kind
//! with the ways' keys (`keybinds::NEXT_WAY`, `PREVIOUS_WAY`: Ctrl + the mouse wheel), kept while
//! the game runs (`docs/fast-edit-mode.md`). A short notice at the piece tells the way chosen.
//!
//! So far only edges have two: resizing (across their length) or swinging (turning about the
//! opposite edge, see `resize::Resize::swing_target`). The Copy/Array submode has its own (see
//! [`step_array`]): faces a row or a spread, edges a grid or a ring; so has Constraints (see
//! [`step_shapes`]): the shape a click makes.

use std::sync::{Mutex, PoisonError};

use super::array_tool::{ArrayWays, EdgeArray, FaceArray};
use super::constraints::{CornerShape, EdgeShape, FaceShape, ShapeWays};

/// The kinds of pieces that may have ways.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Face,
    Edge,
    Corner,
    Spinner,
}

impl Kind {
    fn plural(self) -> &'static str {
        match self {
            Kind::Face => "Faces",
            Kind::Edge => "Edges",
            Kind::Corner => "Corners",
            Kind::Spinner => "Spinners",
        }
    }
}

/// How an edge drags.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum EdgeWay {
    /// Across its length: the brick's two sizes there change.
    #[default]
    Resize,
    /// About the opposite edge, the brick stretching to reach the mouse.
    Swing,
}

impl EdgeWay {
    pub const ALL: [Self; 2] = [Self::Resize, Self::Swing];

    pub fn name(self) -> &'static str {
        match self {
            EdgeWay::Resize => "resize",
            EdgeWay::Swing => "swing",
        }
    }
}

/// The way of each kind, in the Resize submode, in Copy/Array and in Constraints.
#[derive(Clone, Copy, Default)]
pub struct Ways {
    pub edge: EdgeWay,
    pub array: ArrayWays,
    pub shapes: ShapeWays,
}

/// The ways chosen, kept while the game runs: the ways' keys and the Fast Edit panel change them.
static CURRENT: Mutex<Ways> = Mutex::new(Ways {
    edge: EdgeWay::Resize,
    array: ArrayWays {
        face: FaceArray::Row,
        edge: EdgeArray::Grid,
    },
    shapes: ShapeWays {
        face: FaceShape::Point,
        edge: EdgeShape::Point,
        corner: CornerShape::Point,
    },
});

/// The ways chosen now.
pub fn current() -> Ways {
    *CURRENT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Changes the ways chosen.
pub fn change<T>(change: impl FnOnce(&mut Ways) -> T) -> T {
    change(&mut CURRENT.lock().unwrap_or_else(PoisonError::into_inner))
}

impl Ways {
    /// Goes `steps` ways on for `kind` (back if negative): what the notice says then.
    pub fn step(&mut self, kind: Kind, steps: i32) -> String {
        let way = match kind {
            Kind::Edge => {
                self.edge = cycled(&EdgeWay::ALL, self.edge, steps);
                self.edge.name()
            }
            Kind::Face | Kind::Corner | Kind::Spinner => {
                return format!("{}: resize (no other way yet)", kind.plural());
            }
        };
        format!("{}: {way}", kind.plural())
    }
}

/// In the Copy/Array submode, goes `steps` ways on for the pieces fixing `fixed` axes (1: faces, 2:
/// edges, 3: corners): what the notice says then.
pub fn step_array(ways: &mut ArrayWays, fixed: usize, steps: i32) -> String {
    match fixed {
        1 => {
            ways.face = cycled(&FaceArray::ALL, ways.face, steps);
            format!("Faces: {}", ways.face.name())
        }
        2 => {
            ways.edge = cycled(&EdgeArray::ALL, ways.edge, steps);
            format!("Edges: {}", ways.edge.name())
        }
        _ => "Corners: grid (no other way yet)".into(),
    }
}

/// In the Constraints submode, goes `steps` ways on for the pieces fixing `fixed` axes: what the
/// notice says then.
pub fn step_shapes(ways: &mut ShapeWays, fixed: usize, steps: i32) -> String {
    match fixed {
        1 => {
            ways.face = cycled(&FaceShape::ALL, ways.face, steps);
            format!("Faces: {}", ways.face.name())
        }
        2 => {
            ways.edge = cycled(&EdgeShape::ALL, ways.edge, steps);
            format!("Edges: {}", ways.edge.name())
        }
        _ => {
            ways.corner = cycled(&CornerShape::ALL, ways.corner, steps);
            format!("Corners: {}", ways.corner.name())
        }
    }
}

/// `steps` on from `now` in `all`, round.
fn cycled<T: Copy + PartialEq>(all: &[T], now: T, steps: i32) -> T {
    let count = all.len() as i32;
    let index = all.iter().position(|&each| each == now).unwrap_or(0) as i32;
    all[(index + steps).rem_euclid(count) as usize]
}
