//! The Constraints submode (`docs/fast-edit-mode.md`, "Constraints as objects"): making and editing
//! constraints ([`super::constraints`] keeps them).
//!
//! - A click on a corner, or wherever snapping finds a point, starts a constraint: each next click
//!   adds a point, on a brick (relative to it) or in empty space (global). The type key (Enter), or
//!   a click on its first or last point, finishes it; Escape drops it, the Cancel key takes its last
//!   point back.
//! - With the submode's ways, a click on an edge or a face makes its line or plane at once instead.
//! - Constraints are handled like bricks, by their chips: a click on a point's chooses it, on the one
//!   saying what the constraint is, all of them (Shift adds, or takes out). What's between them
//!   isn't clicked: points go anywhere on it. dragging moves what's chosen, onto snap points while
//!   snapping; Delete deletes it, Hide switches its constraints on or off, Cancel lets it go.
//! - [`keybinds::POINT_KIND`] switches the chosen points between relative and global.

use std::sync::{Mutex, PoisonError};

use fast_geometry::constraint::{Bricks, Form, Measure, Point};
use fast_geometry::shape::Shape;

use super::chip_image::Icon;
use super::constraints::{self, Chosen, Made, MadePoint};
use super::draw::{self, Drawing, IconLook};
use super::geometry::{self, Vec3};
use super::hinge;
use super::line_label::{self, Segment};
use super::motion::Grab;
use super::parts::Part;
use super::scene::{Placed, Scene, View};
use super::snap::{self, Snapper};
use super::vehicle_bricks::VehicleBricks;
use super::{grid, key_mode, overlay, ways};
use crate::features::keybinds;
use crate::features::mouse_moves::Pointer;
use crate::game::weak_object::WeakObject;
use crate::prelude::*;

/// How near the mouse must be to the middle of a chip to be on it, at least (pixels), and how far
/// past the chip's edge it still is.
const LEAST_REACH: f32 = 9.0;
const PAST_EDGE: f32 = 2.0;
/// How far the mouse goes (pixels) before a press is a drag.
const DRAG_PIXELS: f32 = 4.0;
/// The smallest cosine between the mouse's ray and the plane points are moved or placed in.
const MIN_PLANE_COSINE: f64 = 0.05;
/// How much further than usual a measure stands off the chip at its middle (the canvas's units).
const CHIP_CLEARS: f32 = 19.0;

/// What the panel's rows ask for, done at the editor's next tick: they can't reach the bricks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ask {
    /// The chosen points relative (`true`) or global.
    Relative(bool),
}

static ASKED: Mutex<Option<Ask>> = Mutex::new(None);

pub fn ask(ask: Ask) {
    *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = Some(ask);
}

/// The piece of a brick under the mouse, for a click to make a constraint of.
pub struct Under<'a> {
    pub placed: &'a Placed,
    pub part: Part,
    /// The point of the brick under the mouse.
    pub at: Vec3,
}

impl Under<'_> {
    /// Placing a point where the mouse is on it, or on the corner it's on.
    fn place(&self, bricks: &VehicleBricks) -> Target {
        let placed = self.placed;
        let at = match self.part.dimensions_fixed() {
            3 => placed.frame.point(placed.bounds.point(self.part.sides)),
            _ => self.at,
        };
        place_on(bricks, Some(placed.object), at)
    }
}

/// What a click would do now.
enum Target {
    /// Choose this point of a constraint, or grab it.
    Point(usize, usize),
    /// Choose the whole constraint, or grab it by this point of it.
    Whole(usize, Vec3),
    /// Place a point; in empty space, or not.
    Place(MadePoint, bool),
    /// Make this constraint, of a brick's piece.
    Make(Made),
    /// Finish the constraint being made.
    Finish,
}

/// A press on a constraint: a click, or the drag of what's chosen.
struct Press {
    pointer: Pointer,
    /// The point grabbed, and the plane it moves in unsnapped (its normal).
    grabbed: Vec3,
    across: Vec3,
    /// The constraints as they were, and the points moved.
    before: Vec<Made>,
    chosen: Chosen,
    /// What was clicked, chosen alone by a click without Shift.
    clicked: Chosen,
    add: bool,
    moving: bool,
}

/// What a click did, to tell beside where.
pub type Told = Option<(Vec3, String)>;

pub struct ConstraintTool {
    /// Finds the points to place and move points on. Made when first needed: the tool lives in a
    /// static, made at compile time.
    snapper: Option<Snapper>,
    target: Option<Target>,
    /// The points of the constraint being made.
    pending: Vec<MadePoint>,
    press: Option<Press>,
    kind_held: bool,
}

impl ConstraintTool {
    pub const fn new() -> Self {
        Self {
            snapper: None,
            target: None,
            pending: Vec::new(),
            press: None,
            kind_held: false,
        }
    }

    /// Whether there's nothing of the submode's to end.
    pub fn is_idle(&self) -> bool {
        self.target.is_none() && self.pending.is_empty() && self.press.is_none()
    }

    /// Whether a constraint is being made, point by point.
    pub fn is_making(&self) -> bool {
        !self.pending.is_empty()
    }

    /// The pointer of a press going on.
    pub fn pointer(&mut self) -> Option<&mut Pointer> {
        self.press.as_mut().map(|press| &mut press.pointer)
    }

    pub fn is_pressed(&self) -> bool {
        self.press.is_some()
    }

    /// Whether the mouse is on a brick's piece a click would make a constraint of.
    pub fn is_on_piece(&self) -> bool {
        matches!(self.target, Some(Target::Make(_)))
    }

    /// The submode is left: a line or plane being made is finished, a point alone dropped (it would
    /// turn later moves about it unasked).
    pub fn leave(&mut self) {
        if !constraints::chosen().is_empty() {
            constraints::choose(Chosen::new());
        }
        if self.is_idle() {
            return;
        }
        if self.press.take().is_some_and(|press| press.moving) {
            constraints::edit(|_, _| ());
        }
        if self.pending.len() > 1 {
            self.finish();
        }
        self.pending.clear();
        self.unpoint();
        constraints::choose(Chosen::new());
    }

    /// The mouse is off the view.
    pub fn unpoint(&mut self) {
        self.target = None;
        if let Some(snapper) = &mut self.snapper {
            snapper.stop();
        }
    }

    /// Finds what a click would do with the mouse at `view`, on the brick's piece `under` it.
    pub fn point(
        &mut self,
        bricks: &VehicleBricks,
        scene: &Scene,
        view: &View,
        models: bool,
        under: Option<Under>,
    ) {
        self.target = if self.is_making() {
            self.target_making(bricks, scene, view, models, under)
        } else {
            self.target_idle(bricks, scene, view, models, under)
        };
    }

    fn target_making(
        &mut self,
        bricks: &VehicleBricks,
        scene: &Scene,
        view: &View,
        models: bool,
        under: Option<Under>,
    ) -> Option<Target> {
        let ends = [self.pending.first()?, self.pending.last()?];
        if ends
            .iter()
            .any(|point| is_on(view, point.at, reach(Icon::Global)))
        {
            if let Some(snapper) = &mut self.snapper {
                snapper.stop();
            }
            return Some(Target::Finish);
        }
        let snapped = self.snap(scene, view, models);
        if let Some((at, brick, _)) = snapped {
            return Some(place_on(bricks, brick, at));
        }
        if let Some(under) = under {
            return Some(under.place(bricks));
        }
        let last = self.pending.last()?.at;
        let plane = Made::new(Form::Points, self.pending.clone()).shape();
        Some(match plane {
            // Kept flat.
            Some(Shape::Plane { point, normal }) => {
                let distance = geometry::ray_plane(&view.ray, point, normal, MIN_PLANE_COSINE)?;
                Target::Place(Point::global(geometry::along(&view.ray, distance)), true)
            }
            _ => Target::Place(Point::global(in_the_open(view, last)?), true),
        })
    }

    fn target_idle(
        &mut self,
        bricks: &VehicleBricks,
        scene: &Scene,
        view: &View,
        models: bool,
        under: Option<Under>,
    ) -> Option<Target> {
        if let Some(target) = made_under(view) {
            if let Some(snapper) = &mut self.snapper {
                snapper.stop();
            }
            return Some(target);
        }
        let ways = ways::current().shapes;
        let places_point = under
            .as_ref()
            .is_none_or(|under| ways.places_point(under.part.dimensions_fixed()));
        if let Some((at, brick, is_point)) = self.snap(scene, view, models)
            && (is_point || places_point)
        {
            return Some(place_on(bricks, brick, at));
        }
        if let Some(under) = under {
            if places_point {
                return Some(under.place(bricks));
            }
            let class = bricks.class_of(&under.placed.object)?;
            return constraints::of_part(under.placed, &class, under.part, ways).map(Target::Make);
        }
        let origins = scene.bricks().iter().map(|placed| placed.frame.origin);
        let middle = geometry::scale(
            origins.fold([0.0; 3], geometry::add),
            1.0 / scene.len().max(1) as f64,
        );
        Some(Target::Place(
            Point::global(in_the_open(view, middle)?),
            true,
        ))
    }

    /// What snapping finds under the mouse: where, on which brick, and whether it's a point (rather
    /// than anywhere along an edge or on a face). `None` while not snapping.
    fn snap(
        &mut self,
        scene: &Scene,
        view: &View,
        models: bool,
    ) -> Option<(Vec3, Option<WeakObject>, bool)> {
        let snapper = self.snapper.get_or_insert_with(Snapper::default);
        if !key_mode::snapping() {
            snapper.stop();
            return None;
        }
        let snapped = snapper.snap(&snap::snapping(), scene, view, models, |_| false)?;
        let brick = snapped
            .on
            .first()
            .map(|&(index, _)| scene.get(index).object);
        Some((snapped.target.point, brick, snapped.kind.is_point()))
    }

    /// The left button went down (`add`: with Shift).
    pub fn press(&mut self, view: &View, add: bool) -> Told {
        match self.target.take()? {
            Target::Point(of, point) => {
                let at = constraints::made().get(of)?.points.get(point)?.at;
                self.grab(view, at, [(of, point)].into(), add);
            }
            Target::Whole(of, at) => {
                let clicked = constraints::whole(of, constraints::made().get(of)?).collect();
                self.grab(view, at, clicked, add);
            }
            // A click beside everything lets go of what's chosen first.
            Target::Place(_, true) if !self.is_making() && !constraints::chosen().is_empty() => {
                constraints::choose(Chosen::new());
            }
            Target::Place(point, _) => {
                constraints::choose(Chosen::new());
                self.pending.push(point);
            }
            Target::Make(made) => {
                let told = (made.middle(), made.name().to_owned());
                log!("constraints: {} of a brick's piece", told.1);
                constraints::add(made);
                return Some(told);
            }
            Target::Finish => return self.finish(),
        }
        None
    }

    fn grab(&mut self, view: &View, grabbed: Vec3, clicked: Chosen, add: bool) {
        let mut chosen = constraints::chosen();
        let had = clicked.is_subset(&chosen);
        if add && had {
            chosen = &chosen - &clicked;
        } else if add {
            chosen = &chosen | &clicked;
        } else if !had {
            chosen = clicked.clone();
        }
        constraints::choose(chosen.clone());
        self.press = Some(Press {
            pointer: Pointer::new(view.mouse),
            grabbed,
            across: Grab::across_for(view.ray.direction),
            before: constraints::made(),
            chosen,
            clicked,
            add,
            moving: false,
        });
    }

    /// Follows the mouse during a press: once it goes away from it, what's chosen moves, the grabbed
    /// point onto what snapping finds, else in a plane facing the camera, by the grid's steps.
    pub fn follow(&mut self, bricks: &VehicleBricks, scene: &Scene, view: &View, models: bool) {
        let Some(start) = self.press.as_ref().map(|press| press.pointer.start()) else {
            return;
        };
        let snapped = self.snap(scene, view, models);
        let Some(press) = &mut self.press else {
            return;
        };
        let gone = (view.mouse[0] - start[0]).hypot(view.mouse[1] - start[1]);
        if !press.moving && gone < DRAG_PIXELS || press.chosen.is_empty() {
            return;
        }
        press.moving = true;
        let shift = match snapped {
            Some((at, ..)) => geometry::sub(at, press.grabbed),
            None => {
                let Some(distance) =
                    geometry::ray_plane(&view.ray, press.grabbed, press.across, MIN_PLANE_COSINE)
                else {
                    return;
                };
                let step = grid::steps().distance;
                geometry::sub(geometry::along(&view.ray, distance), press.grabbed)
                    .map(|shift| hinge::stepped(shift, step))
            }
        };
        let mut list = press.before.clone();
        for &(of, index) in &press.chosen {
            let point = &mut list[of].points[index];
            let to = geometry::add(point.at, shift);
            // The point put on a brick is relative to it; the others keep what they're relative to.
            let on_brick = snapped
                .filter(|_| point.at == press.grabbed)
                .and_then(|(_, brick, _)| bricks.point_on(&brick?, to));
            match on_brick {
                Some(relative) => *point = relative,
                None => point.move_to(to, |brick| bricks.place(brick)),
            }
        }
        constraints::preview(list);
    }

    /// The button went up. Whether there was a press.
    pub fn release(&mut self) -> bool {
        let Some(press) = self.press.take() else {
            return false;
        };
        if press.moving {
            log!("constraints: {} points moved", press.chosen.len());
            constraints::edit(|_, _| ());
        } else if !press.add {
            constraints::choose(press.clicked);
        }
        true
    }

    /// Finishes the constraint being made, if there's one.
    pub fn finish(&mut self) -> Told {
        if self.pending.is_empty() {
            return None;
        }
        let made = Made::new(Form::Points, core::mem::take(&mut self.pending));
        let text = match made.shape() {
            Some(_) => made.name().to_owned(),
            None => "Not in one plane: no effect yet".into(),
        };
        log!("constraints: {text}, {} points", made.points.len());
        let at = made.middle();
        constraints::add(made);
        Some((at, text))
    }

    /// Drops the constraint being made.
    pub fn drop_pending(&mut self) {
        self.pending.clear();
    }

    /// The Cancel key: takes the last point of the constraint being made back, or lets go of what's
    /// chosen. Whether there was either.
    pub fn cancel(&mut self) -> bool {
        let any = self.pending.pop().is_some() || !constraints::chosen().is_empty();
        if self.pending.is_empty() {
            constraints::choose(Chosen::new());
        }
        any
    }

    /// The key switching points between relative and global, and the panel asking for either: the
    /// chosen points, else the one under the mouse, else the last one placed. A point made relative
    /// is so to the brick it's nearest to.
    pub fn switch_kind(&mut self, bricks: &VehicleBricks, scene: &Scene) {
        let held = keybinds::POINT_KIND.is_held();
        let pressed = held && !core::mem::replace(&mut self.kind_held, held);
        self.kind_held = held;
        let asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner).take();
        if !pressed && asked.is_none() || self.is_pressed() {
            return;
        }
        let switched = |point: &MadePoint, relative: bool| {
            if !relative {
                return Point::global(point.at);
            }
            nearest_brick(scene, point.at)
                .and_then(|brick| bricks.point_on(&brick, point.at))
                .unwrap_or_else(|| point.clone())
        };
        if let Some(point) = self.pending.last_mut() {
            *point = switched(point, !point.is_relative());
            return;
        }
        let mut points = constraints::chosen();
        if points.is_empty()
            && let Some(Target::Point(of, point)) = self.target
        {
            points.insert((of, point));
        }
        if points.is_empty() {
            return;
        }
        constraints::edit(|list, _| {
            let relative = match asked {
                Some(Ask::Relative(relative)) => relative,
                None => !points
                    .iter()
                    .all(|&(of, point)| list[of].points[point].is_relative()),
            };
            for &(of, point) in &points {
                let point = &mut list[of].points[point];
                if point.is_relative() != relative {
                    *point = switched(point, relative);
                }
            }
            log!(
                "constraints: {} points {}",
                points.len(),
                if relative { "relative" } else { "global" }
            );
        });
    }

    /// Draws the constraints; `editing`, in the submode: with the chips to handle them by, and what
    /// a click would do.
    pub fn draw(&self, drawing: &mut Drawing, editing: bool) {
        let chosen = constraints::chosen();
        for (of, made) in constraints::made().iter().enumerate() {
            let hovered = matches!(self.target, Some(Target::Whole(on, _)) if on == of);
            let all = constraints::whole(of, made).all(|point| chosen.contains(&point));
            let pen = constraints::pen(made);
            let lit = editing && (hovered || all) && pen.color == draw::CONSTRAINT.color;
            let pen = if lit { draw::CONSTRAINT_LIT } else { pen };
            constraints::draw_shape(drawing, made, pen);
            let icon = constraints::icon(made);
            // Elsewhere, only a point's: nothing else shows it.
            if !editing && icon.is_some() {
                continue;
            }
            for (index, point) in made.points.iter().enumerate() {
                let hovered = matches!(self.target, Some(Target::Point(on, at))
                    if (on, at) == (of, index));
                let look = constraints::look(made, chosen.contains(&(of, index)));
                drawing.icon(constraints::point_icon(point), point.at, look, hovered);
            }
            if let Some(icon) = icon {
                let look = constraints::look(made, all);
                drawing.icon(icon, made.middle(), look, hovered);
            }
        }
        if !editing {
            return;
        }
        let next = match &self.target {
            Some(Target::Place(point, _)) => Some(point.clone()),
            Some(Target::Finish) => self.pending.first().cloned(),
            Some(Target::Make(made)) => {
                constraints::draw_shape(drawing, made, draw::CONSTRAINT_PREVIEW);
                None
            }
            _ => None,
        };
        for pair in self.pending.windows(2) {
            drawing.segment(pair[0].at, pair[1].at, draw::CONSTRAINT);
        }
        if let (Some(last), Some(next)) = (self.pending.last(), &next) {
            drawing.segment(last.at, next.at, draw::CONSTRAINT_PREVIEW);
        }
        let finishes = matches!(self.target, Some(Target::Finish));
        for (index, point) in self.pending.iter().enumerate() {
            let is_end = index == 0 || index + 1 == self.pending.len();
            let icon = constraints::point_icon(point);
            drawing.icon(icon, point.at, IconLook::Normal, finishes && is_end);
        }
        if let Some(Target::Place(point, open)) = &self.target {
            // Nothing says that a click beside everything only lets go: it places nothing then.
            if !*open || self.is_making() || chosen.is_empty() {
                let icon = constraints::point_icon(point);
                drawing.icon(icon, point.at, IconLook::Chosen, false);
            }
        }
    }

    /// The lengths, areas and volumes to show in the submode.
    ///
    /// # Safety
    /// Game thread only.
    pub unsafe fn labels(&self) -> Vec<Segment> {
        let mut shown = Vec::new();
        for made in constraints::made() {
            match made.measure() {
                Some(Measure::Length(_)) if made.points.len() == 2 => {
                    shown.push(Segment::line([made.points[0].at, made.points[1].at], None));
                }
                Some(measure) => {
                    // SAFETY: per the contract.
                    let text = unsafe { line_label::measure_text(measure) };
                    let at = made.middle();
                    shown.push(Segment::line([at, at], text));
                }
                None => continue,
            }
            // Beside the constraint's chip.
            if let Some(label) = shown.last_mut() {
                label.clear = CHIP_CLEARS;
            }
        }
        if let (Some(last), Some(Target::Place(next, _))) = (self.pending.last(), &self.target) {
            shown.push(Segment::line([last.at, next.at], None));
        }
        shown
    }
}

/// How near the mouse must be to the middle of `icon`'s chip to be on it (pixels).
fn reach(icon: Icon) -> f32 {
    (icon.units() / 2.0 * overlay::pixels_per_unit() + PAST_EDGE).max(LEAST_REACH)
}

/// Whether `at` shows within `pixels` of the mouse.
fn is_on(view: &View, at: Vec3, pixels: f32) -> bool {
    snap::from_mouse(view, at).is_some_and(|away| away <= pixels)
}

/// The constraint's point under the mouse, else the constraint whose own chip is.
fn made_under(view: &View) -> Option<Target> {
    /// Which of `chips` (each with where it is) the mouse is nearest, within `reach`.
    fn nearest<T>(view: &View, reach: f32, chips: impl Iterator<Item = (Vec3, T)>) -> Option<T> {
        chips
            .filter_map(|(at, chip)| Some((snap::from_mouse(view, at)?, chip)))
            .filter(|&(away, _)| away <= reach)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, chip)| chip)
    }
    let list = constraints::made();
    let points = list.iter().enumerate().flat_map(|(of, made)| {
        let points = made.points.iter().enumerate();
        points.map(move |(index, point)| (point.at, Target::Point(of, index)))
    });
    nearest(view, reach(Icon::Global), points).or_else(|| {
        let wholes = list
            .iter()
            .enumerate()
            .filter(|(_, made)| constraints::icon(made).is_some())
            .map(|(of, made)| (made.middle(), Target::Whole(of, made.middle())));
        nearest(view, reach(Icon::Line), wholes)
    })
}

/// Placing a point `at`, relative to `brick` if there's one.
fn place_on(bricks: &VehicleBricks, brick: Option<WeakObject>, at: Vec3) -> Target {
    let point = brick.and_then(|brick| bricks.point_on(&brick, at));
    Target::Place(point.unwrap_or_else(|| Point::global(at)), false)
}

/// Where the mouse is in the plane through `through` that faces the camera the most of the vehicle's,
/// by the grid's steps.
fn in_the_open(view: &View, through: Vec3) -> Option<Vec3> {
    let across = Grab::across_for(view.ray.direction);
    let distance = geometry::ray_plane(&view.ray, through, across, MIN_PLANE_COSINE)?;
    let step = grid::steps().distance;
    Some(geometry::along(&view.ray, distance).map(|at| hinge::stepped(at, step)))
}

/// The brick of `scene` whose box is nearest `at`.
fn nearest_brick(scene: &Scene, at: Vec3) -> Option<WeakObject> {
    scene
        .bricks()
        .iter()
        .map(|placed| {
            let local = placed.frame.local(at);
            let off = core::array::from_fn(|axis| {
                let (min, max) = (placed.bounds.min[axis], placed.bounds.max[axis]);
                (min - local[axis]).max(local[axis] - max).max(0.0)
            });
            (geometry::length(off), placed.object)
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, object)| object)
}
