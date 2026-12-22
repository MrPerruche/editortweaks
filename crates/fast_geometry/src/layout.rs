//! Copies laid out and still being changed (`docs/fast-edit-mode.md`, "Copy with handles"): a
//! pattern of [`crate::array`] as numbers ([`Layout`]), and the handles that change them, by
//! dragging ([`HandleDrag`]) or by an exact value ([`Layout::set`]).
//!
//! | Handle | Where | Changes |
//! |---|---|---|
//! | [`Handle::End`] | past the last copy | how many copies, or how far they reach ([`Keep`]) |
//! | [`Handle::Gap`] | the near end of the first copy | the gap between copies; a ring's angle |
//! | [`Handle::Center`] | a ring's middle | where the ring turns about; its radius |
//! | [`Handle::Rise`] | over the last copy | how far each copy rises from the one before |
//! | [`Handle::Twist`] | beside the last copy | how much each copy turns from the one before |

use crate::array::{self, MOST_COPIES, Placement, Steps};
use crate::vector::{Vec3, add, cross, dot, length, normalized, scale, sub};

/// The least a copy is from the one before (cm): closer ones would be the same brick twice.
pub const LEAST_PITCH: f64 = 1.0;

/// The steps dragged values go by (cm, degrees), unless snapped to a point; 0: any value.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DragSteps {
    pub distance: f64,
    pub angle: f64,
}

/// The whole number of `step`s nearest `value`; `value` itself if `step` is 0.
fn stepped(value: f64, step: f64) -> f64 {
    if step > 0.0 {
        (value / step).round() * step
    } else {
        value
    }
}

/// `value`, what's left of sums meant to be 0 being 0 (not -0 either).
fn tidy(value: f64) -> f64 {
    if value.abs() < 1e-9 { 0.0 } else { value }
}

/// Copies along a direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Run {
    /// Length 1.
    pub direction: Vec3,
    /// How long the group is along it.
    pub length: f64,
    /// Between one copy's end and the next one's start; negative: overlapping.
    pub gap: f64,
    pub count: usize,
}

impl Run {
    /// How far each copy is from the one before.
    pub fn pitch(&self) -> f64 {
        self.length + self.gap
    }

    /// With the copies `pitch` apart (at least [`LEAST_PITCH`]).
    fn with_pitch(self, pitch: f64) -> Self {
        Self {
            gap: tidy(pitch.max(LEAST_PITCH) - self.length),
            ..self
        }
    }
}

/// Copies turned about a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ring {
    /// A point of the line, and its direction (length 1).
    pub pivot: Vec3,
    pub axis: Vec3,
    /// How far round each copy is from the one before (degrees, right-handed about the axis).
    pub step: f64,
    pub count: usize,
}

impl Ring {
    /// How many copies fit round before one would be on the original again.
    pub fn most(&self) -> usize {
        ((360.0 / self.step.abs().max(1e-6) - 1.0 + 1e-6).floor() as usize).clamp(1, MOST_COPIES)
    }

    /// Whether the copies go all the way round, evenly.
    pub fn is_full(&self) -> bool {
        ((self.count + 1) as f64 * self.step.abs() - 360.0).abs() < 1e-6
    }

    /// With the copies `step` degrees apart: a ring all the way round stays so if the step
    /// divides it.
    fn with_step(self, step: f64) -> Self {
        let least = 360.0 / (MOST_COPIES + 1) as f64;
        let ring = Self {
            step: step.abs().clamp(least, 180.0).copysign(step),
            ..self
        };
        let most = ring.most();
        Self {
            count: if self.is_full() {
                most
            } else {
                self.count.min(most)
            },
            ..ring
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pattern {
    Row(Run),
    Grid([Run; 2]),
    Ring(Ring),
}

/// A pattern of copies of a group.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub pattern: Pattern,
    pub both_ways: bool,
    /// The group's middle, and half its box along each of its axes.
    pub center: Vec3,
    pub halves: [Vec3; 3],
    /// Which way copies rise, and what they twist about (length 1).
    pub rise: Vec3,
    pub twist: Vec3,
    pub steps: Steps,
}

/// What can be dragged of a layout. The index is a grid's direction (0 for rows and rings).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    End(usize),
    Gap(usize),
    Center,
    Rise,
    Twist,
}

/// A handle's value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value {
    Count(usize),
    /// In cm.
    Length(f64),
    /// In degrees.
    Angle(f64),
}

/// What dragging a row's or a grid's end keeps: the gap (more copies as it goes further), or how
/// many there are (they spread).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    Gap,
    Count,
}

/// What a handle moves along: a line through it, or a plane through it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Track {
    Line(Vec3),
    Plane(Vec3),
}

impl Layout {
    /// Where the copies go.
    pub fn copies(&self) -> Vec<Placement> {
        let both = self.both_ways;
        let mut copies = match self.pattern {
            Pattern::Row(run) => array::row(run.direction, run.pitch(), run.count, both),
            Pattern::Grid(runs) => array::grid(
                runs.map(|run| run.direction),
                runs.map(|run| run.pitch()),
                runs.map(|run| run.count),
                both,
            ),
            Pattern::Ring(ring) => array::ring(ring.pivot, ring.axis, ring.step, ring.count, both),
        };
        self.steps
            .apply(&mut copies, self.rise, self.twist, self.center);
        copies
    }

    /// How far the group's box reaches from its middle along `direction` (length 1).
    fn reach(&self, direction: Vec3) -> f64 {
        self.halves
            .iter()
            .map(|half| dot(*half, direction).abs())
            .sum()
    }

    fn run(&self, index: usize) -> Option<Run> {
        match self.pattern {
            Pattern::Row(run) if index == 0 => Some(run),
            Pattern::Grid(runs) => runs.get(index).copied(),
            _ => None,
        }
    }

    fn with_run(mut self, index: usize, run: Run) -> Self {
        match &mut self.pattern {
            Pattern::Row(row) => *row = run,
            Pattern::Grid(runs) => runs[index] = run,
            Pattern::Ring(_) => {}
        }
        self
    }

    /// The copy `count` along the direction `index` (none along the other): `None` for 0, the
    /// group itself.
    fn copy_along(&self, index: usize, count: usize) -> Option<Placement> {
        let run = self.run(index)?;
        let steps = i32::try_from(count).ok().filter(|&count| count > 0)?;
        let offset = scale(run.direction, run.pitch() * f64::from(steps));
        let mut copy = [Placement::shifted(offset, steps)];
        self.steps
            .apply(&mut copy, self.rise, self.twist, self.center);
        Some(copy[0])
    }

    /// The copy furthest from the group (not the other way), and how many steps away it is.
    fn last(&self) -> Option<Placement> {
        match self.pattern {
            Pattern::Row(run) => self.copy_along(0, run.count),
            Pattern::Grid(runs) => {
                let steps = runs.map(|run| run.count as f64);
                let count = (runs[0].count + runs[1].count) as i32;
                let offset = add(
                    scale(runs[0].direction, runs[0].pitch() * steps[0]),
                    scale(runs[1].direction, runs[1].pitch() * steps[1]),
                );
                let mut copy = [Placement::shifted(offset, count)];
                self.steps
                    .apply(&mut copy, self.rise, self.twist, self.center);
                (count > 0).then_some(copy[0])
            }
            Pattern::Ring(ring) => {
                let mut copy = [ring_copy(&ring, ring.count as f64)];
                self.steps
                    .apply(&mut copy, self.rise, self.twist, self.center);
                (ring.count > 0).then_some(copy[0])
            }
        }
    }

    /// The handles there are, and where, `margin` (cm) off what they're beside.
    pub fn handles(&self, margin: f64) -> Vec<(Handle, Vec3)> {
        let all = [
            Handle::End(0),
            Handle::End(1),
            Handle::Gap(0),
            Handle::Gap(1),
            Handle::Center,
            Handle::Rise,
            Handle::Twist,
        ];
        all.into_iter()
            .filter_map(|handle| Some((handle, self.place(handle, margin)?)))
            .collect()
    }

    /// Where `handle` is, `margin` (cm) off what it's beside; `None` if the layout hasn't it.
    pub fn place(&self, handle: Handle, margin: f64) -> Option<Vec3> {
        let center = self.center;
        match handle {
            Handle::End(index) => match self.pattern {
                Pattern::Ring(ring) if index == 0 => {
                    // Between the last copy and the next one there would be.
                    Some(ring_copy(&ring, ring.count as f64 + 0.5).point(center, center))
                }
                _ => {
                    let run = self.run(index)?;
                    let middle = self
                        .copy_along(index, run.count)
                        .map_or(center, |copy| copy.point(center, center));
                    Some(add(middle, scale(run.direction, run.length / 2.0)))
                }
            },
            Handle::Gap(index) => match self.pattern {
                Pattern::Ring(ring) if index == 0 => {
                    let mut copy = [ring_copy(&ring, 1.0)];
                    self.steps.apply(&mut copy, self.rise, self.twist, center);
                    Some(copy[0].point(center, center))
                }
                _ => {
                    let run = self.run(index)?;
                    let copy = self.copy_along(index, run.count.min(1))?;
                    Some(sub(
                        copy.point(center, center),
                        scale(run.direction, run.length / 2.0),
                    ))
                }
            },
            Handle::Center => match self.pattern {
                // The line's point level with the group.
                Pattern::Ring(ring) => {
                    let up = dot(sub(center, ring.pivot), ring.axis);
                    Some(add(ring.pivot, scale(ring.axis, up)))
                }
                _ => None,
            },
            Handle::Rise => {
                let middle = self.last()?.point(center, center);
                Some(add(
                    middle,
                    scale(self.rise, self.reach(self.rise) + margin),
                ))
            }
            Handle::Twist => {
                let last = self.last()?;
                // Beside the copy, square to what it twists about; it turns with the copy.
                let side = normalized(cross(self.twist, self.rise)).or_else(|| {
                    self.halves.iter().find_map(|half| {
                        normalized(sub(*half, scale(self.twist, dot(*half, self.twist))))
                    })
                })?;
                let out = scale(last.direction(side), self.reach(side) * last.scale + margin);
                Some(add(last.point(center, center), out))
            }
        }
    }

    /// What `handle` moves along from where it is.
    pub fn track(&self, handle: Handle) -> Track {
        match (handle, self.pattern) {
            (Handle::End(_) | Handle::Gap(_) | Handle::Center, Pattern::Ring(ring)) => {
                Track::Plane(ring.axis)
            }
            (Handle::End(index) | Handle::Gap(index), _) => {
                Track::Line(self.run(index).map_or(self.twist, |run| run.direction))
            }
            (Handle::Center, _) => Track::Plane(self.twist),
            (Handle::Rise, _) => Track::Line(self.rise),
            (Handle::Twist, _) => Track::Plane(self.twist_axis()),
        }
    }

    /// What the last copy twists about where it is (a ring turned it).
    fn twist_axis(&self) -> Vec3 {
        self.last()
            .map_or(self.twist, |copy| copy.direction(self.twist))
    }

    /// `handle`'s value: how many copies an end has, a gap, a ring's angle from one copy to the
    /// next, its radius, the rise and the twist per copy. `None` if the layout hasn't it.
    pub fn value(&self, handle: Handle) -> Option<Value> {
        Some(match (handle, self.pattern) {
            (Handle::End(0), Pattern::Ring(ring)) => Value::Count(ring.count),
            (Handle::Gap(0), Pattern::Ring(ring)) => Value::Angle(ring.step),
            (Handle::End(index), _) => Value::Count(self.run(index)?.count),
            (Handle::Gap(index), _) => Value::Length(tidy(self.run(index)?.gap)),
            (Handle::Center, Pattern::Ring(_)) => {
                Value::Length(length(sub(self.center, self.place(handle, 0.0)?)))
            }
            (Handle::Center, _) => return None,
            (Handle::Rise, _) => Value::Length(tidy(self.steps.rise)),
            (Handle::Twist, _) => Value::Angle(tidy(self.steps.twist)),
        })
    }

    /// With `handle` at the exact `value` (kept within what makes sense); unchanged if it hasn't
    /// that handle, or the value isn't of its kind.
    pub fn set(mut self, handle: Handle, value: Value) -> Self {
        match (handle, value, self.pattern) {
            (Handle::End(0), Value::Count(count), Pattern::Ring(ring)) => {
                let count = count.clamp(1, ring.most());
                self.pattern = Pattern::Ring(Ring { count, ..ring });
            }
            (Handle::End(index), Value::Count(count), _) => {
                if let Some(run) = self.run(index) {
                    let least = self.least_count(index);
                    let count = count.clamp(least, MOST_COPIES);
                    return self.with_run(index, Run { count, ..run });
                }
            }
            (Handle::Gap(0), Value::Angle(step), Pattern::Ring(ring)) if step != 0.0 => {
                self.pattern = Pattern::Ring(ring.with_step(step));
            }
            (Handle::Gap(index), Value::Length(gap), _) => {
                if let Some(run) = self.run(index) {
                    return self.with_run(index, run.with_pitch(run.length + gap));
                }
            }
            (Handle::Center, Value::Length(radius), Pattern::Ring(ring)) => {
                if let Some(pivot) = self.place(Handle::Center, 0.0)
                    && let Some(away) = normalized(sub(pivot, self.center))
                {
                    let pivot = add(self.center, scale(away, radius.max(0.0)));
                    self.pattern = Pattern::Ring(Ring { pivot, ..ring });
                }
            }
            (Handle::Rise, Value::Length(rise), _) => self.steps.rise = rise,
            (Handle::Twist, Value::Angle(twist), _) => self.steps.twist = twist,
            _ => {}
        }
        self
    }

    /// The fewest copies along the direction `index`: one, or none if a grid has some the other
    /// way.
    fn least_count(&self, index: usize) -> usize {
        match self.pattern {
            Pattern::Grid(runs) => usize::from(runs[1 - index.min(1)].count == 0),
            _ => 1,
        }
    }
}

/// The copy `steps` steps round `ring` (between two copies for a part of one).
fn ring_copy(ring: &Ring, steps: f64) -> Placement {
    Placement {
        rotation: array::about(ring.axis, ring.step * steps),
        pivot: ring.pivot,
        offset: [0.0; 3],
        step: steps as i32,
        scale: 1.0,
    }
}

/// A handle being dragged.
#[derive(Clone, Copy, Debug)]
pub struct HandleDrag {
    pub handle: Handle,
    /// The layout and where the handle was when it was grabbed.
    start: Layout,
    from: Vec3,
    /// How far round it was dragged so far (degrees): more than a turn is possible.
    turned: f64,
}

impl HandleDrag {
    /// `None` if `layout` hasn't that `handle` (`margin` off what it's beside).
    pub fn new(layout: Layout, handle: Handle, margin: f64) -> Option<Self> {
        Some(Self {
            handle,
            start: layout,
            from: layout.place(handle, margin)?,
            turned: 0.0,
        })
    }

    /// Where the handle was when it was grabbed, and what it moves along.
    pub fn track(&self) -> (Vec3, Track) {
        (self.from, self.start.track(self.handle))
    }

    /// How far the handle went round `pivot` about `axis` to `to` (see [`Self::turned`]).
    fn turn_to(&mut self, pivot: Vec3, axis: Vec3, to: Vec3) -> Option<f64> {
        let now = array::angle_about(axis, sub(self.from, pivot), sub(to, pivot))?;
        // The nearest to last time's of those a whole number of turns apart.
        self.turned = now + ((self.turned - now) / 360.0).round() * 360.0;
        Some(self.turned)
    }

    /// The layout with the handle dragged to `to`: a point snapped to (`snapped`, what the handle
    /// is for goes exactly there), or where the mouse is on its track (values then go by
    /// `steps`). `keep`: what a row's or grid's end does.
    pub fn to(&mut self, to: Vec3, snapped: bool, steps: DragSteps, keep: Keep) -> Layout {
        let start = self.start;
        let steps = if snapped { DragSteps::default() } else { steps };
        let whole = |value: f64| stepped(value, steps.distance);
        match (self.handle, start.pattern) {
            (Handle::End(0), Pattern::Ring(ring)) => {
                let Some(turned) = self.turn_to(ring.pivot, ring.axis, to) else {
                    return start;
                };
                let steps = ring.count as f64 + turned / ring.step;
                let count = steps.round().max(1.0) as usize;
                start.set(self.handle, Value::Count(count))
            }
            (Handle::Gap(0), Pattern::Ring(ring)) => {
                let Some(turned) = self.turn_to(ring.pivot, ring.axis, to) else {
                    return start;
                };
                let step = stepped(ring.step + turned, steps.angle);
                if step == 0.0 {
                    return start;
                }
                start.set(self.handle, Value::Angle(step))
            }
            (Handle::End(index), _) => {
                let Some(run) = start.run(index) else {
                    return start;
                };
                // How far the last copy is from the group.
                let reached = if snapped {
                    dot(sub(to, start.center), run.direction) - run.length / 2.0
                } else {
                    run.pitch() * run.count as f64 + dot(sub(to, self.from), run.direction)
                };
                match keep {
                    Keep::Count if run.count > 0 => {
                        let pitch = whole(reached - run.length * run.count as f64)
                            / run.count as f64
                            + run.length;
                        start.with_run(index, run.with_pitch(pitch))
                    }
                    _ => {
                        let steps = reached / run.pitch();
                        // Snapped: as many as fit before it.
                        let steps = if snapped {
                            (steps + 1e-6).floor()
                        } else {
                            steps.round()
                        };
                        start.set(self.handle, Value::Count(steps.max(0.0) as usize))
                    }
                }
            }
            (Handle::Gap(index), _) => {
                let Some(run) = start.run(index) else {
                    return start;
                };
                let gap = if snapped {
                    dot(sub(to, start.center), run.direction) - run.length / 2.0
                } else {
                    run.gap + dot(sub(to, self.from), run.direction)
                };
                start.set(self.handle, Value::Length(whole(gap)))
            }
            (Handle::Center, Pattern::Ring(ring)) => {
                let moved = sub(to, self.from);
                let across = sub(moved, scale(ring.axis, dot(moved, ring.axis)));
                let pivot = add(ring.pivot, across);
                let moved = Layout {
                    pattern: Pattern::Ring(Ring { pivot, ..ring }),
                    ..start
                };
                match moved.value(Handle::Center) {
                    Some(Value::Length(radius)) if steps.distance > 0.0 => {
                        moved.set(Handle::Center, Value::Length(whole(radius)))
                    }
                    _ => moved,
                }
            }
            (Handle::Center, _) => start,
            (Handle::Rise, _) => {
                let Some(last) = start.last().map(|copy| f64::from(copy.step)) else {
                    return start;
                };
                let rise = start.steps.rise + dot(sub(to, self.from), start.rise) / last;
                start.set(self.handle, Value::Length(whole(rise)))
            }
            (Handle::Twist, _) => {
                let Some(last) = start.last() else {
                    return start;
                };
                let middle = last.point(start.center, start.center);
                let Some(turned) = self.turn_to(middle, start.twist_axis(), to) else {
                    return start;
                };
                let twist = start.steps.twist + turned / f64::from(last.step);
                start.set(self.handle, Value::Angle(stepped(twist, steps.angle)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FREE: DragSteps = DragSteps {
        distance: 0.0,
        angle: 0.0,
    };
    const X: Vec3 = [1.0, 0.0, 0.0];
    const Y: Vec3 = [0.0, 1.0, 0.0];
    const Z: Vec3 = [0.0, 0.0, 1.0];

    fn close(a: Vec3, b: Vec3) -> bool {
        length(sub(a, b)) < 1e-6
    }

    fn run(direction: Vec3, count: usize) -> Run {
        Run {
            direction,
            length: 20.0,
            gap: 10.0,
            count,
        }
    }

    /// A 20 cm cube at the origin.
    fn layout(pattern: Pattern) -> Layout {
        Layout {
            pattern,
            both_ways: false,
            center: [0.0; 3],
            halves: [[10.0, 0.0, 0.0], [0.0, 10.0, 0.0], [0.0, 0.0, 10.0]],
            rise: Z,
            twist: match pattern {
                Pattern::Ring(ring) => ring.axis,
                _ => X,
            },
            steps: Steps::default(),
        }
    }

    /// 50 cm from the middle, a copy each 45 degrees.
    fn ring(count: usize) -> Layout {
        layout(Pattern::Ring(Ring {
            pivot: [50.0, 0.0, 0.0],
            axis: Z,
            step: 45.0,
            count,
        }))
    }

    fn count(layout: &Layout, index: usize) -> usize {
        match layout.value(Handle::End(index)) {
            Some(Value::Count(count)) => count,
            other => panic!("{other:?}"),
        }
    }

    fn gap(layout: &Layout, index: usize) -> f64 {
        match layout.value(Handle::Gap(index)) {
            Some(Value::Length(gap) | Value::Angle(gap)) => gap,
            other => panic!("{other:?}"),
        }
    }

    fn dragged(layout: Layout, handle: Handle, by: Vec3, keep: Keep) -> Layout {
        let mut drag = HandleDrag::new(layout, handle, 0.0).unwrap();
        let to = add(drag.track().0, by);
        drag.to(to, false, FREE, keep)
    }

    #[test]
    fn a_rows_handles_are_at_the_last_copys_end_and_the_first_ones_start() {
        let row = layout(Pattern::Row(run(X, 3)));
        assert!(close(
            row.place(Handle::End(0), 0.0).unwrap(),
            [100.0, 0.0, 0.0]
        ));
        assert!(close(
            row.place(Handle::Gap(0), 0.0).unwrap(),
            [20.0, 0.0, 0.0]
        ));
        assert!(close(
            row.place(Handle::Rise, 5.0).unwrap(),
            [90.0, 0.0, 15.0]
        ));
        assert!(row.place(Handle::Center, 0.0).is_none());
        assert!(row.place(Handle::End(1), 0.0).is_none());
        assert_eq!(row.handles(0.0).len(), 4);
    }

    #[test]
    fn no_gap_is_exactly_none() {
        // Lengths whose sums with a gap round: what was left showed as -0.0000000000000004.
        for length in [1.1, 10.3, 33.333_333, 110.000_545, 1e5 / 3.0] {
            let from = Run {
                length,
                ..run(X, 3)
            };
            for start in [0.1, 0.7, -0.3, 1234.567] {
                let row = layout(Pattern::Row(from));
                let row = row.set(Handle::Gap(0), Value::Length(start));
                let row = row.set(Handle::Gap(0), Value::Length(-0.0));
                assert_eq!(gap(&row, 0).to_bits(), 0.0_f64.to_bits());
                assert_eq!(row.run(0).unwrap().gap.to_bits(), 0.0_f64.to_bits());
            }
        }
    }

    #[test]
    fn grabbing_any_handle_changes_nothing() {
        let steps = Steps {
            rise: 7.0,
            twist: 13.0,
            grow: 0.1,
        };
        let patterns = [
            layout(Pattern::Row(run(X, 3))),
            layout(Pattern::Grid([run(X, 2), run(Y, 4)])),
            layout(Pattern::Grid([run(X, 2), run(Y, 0)])),
            ring(3),
            ring(7),
        ];
        for start in patterns.map(|layout| Layout { steps, ..layout }) {
            for (handle, at) in start.handles(5.0) {
                for keep in [Keep::Gap, Keep::Count] {
                    let mut drag = HandleDrag::new(start, handle, 5.0).unwrap();
                    let kept = drag.to(at, false, FREE, keep);
                    for (before, after) in start.copies().iter().zip(kept.copies()) {
                        let point = [3.0, 4.0, 5.0];
                        assert!(
                            close(
                                before.point(point, start.center),
                                after.point(point, start.center)
                            ),
                            "{handle:?} of {start:?}"
                        );
                    }
                    assert_eq!(start.copies().len(), kept.copies().len());
                }
            }
        }
    }

    #[test]
    fn dragging_a_rows_end_adds_copies_or_spreads_them() {
        let row = layout(Pattern::Row(run(X, 3)));
        let more = dragged(row, Handle::End(0), [61.0, 0.0, 0.0], Keep::Gap);
        assert_eq!((count(&more, 0), gap(&more, 0)), (5, 10.0));
        let wider = dragged(row, Handle::End(0), [30.0, 0.0, 0.0], Keep::Count);
        assert_eq!((count(&wider, 0), gap(&wider, 0)), (3, 20.0));
        // Never none.
        let least = dragged(row, Handle::End(0), [-900.0, 0.0, 0.0], Keep::Gap);
        assert_eq!(count(&least, 0), 1);
        let closest = dragged(row, Handle::End(0), [-900.0, 0.0, 0.0], Keep::Count);
        assert!((gap(&closest, 0) - (LEAST_PITCH - 20.0)).abs() < 1e-9);
    }

    #[test]
    fn a_snapped_end_stops_before_the_point_or_on_it() {
        let row = layout(Pattern::Row(run(X, 1)));
        let mut drag = HandleDrag::new(row, Handle::End(0), 0.0).unwrap();
        // Copies end at 40, 70, 100.
        assert_eq!(
            count(&drag.to([99.0, 5.0, 0.0], true, FREE, Keep::Gap), 0),
            2
        );
        assert_eq!(
            count(&drag.to([100.0, 5.0, 0.0], true, FREE, Keep::Gap), 0),
            3
        );
        let three = layout(Pattern::Row(run(X, 3)));
        let mut drag = HandleDrag::new(three, Handle::End(0), 0.0).unwrap();
        let spread = drag.to([110.5, 5.0, 0.0], true, FREE, Keep::Count);
        assert!(close(
            spread.place(Handle::End(0), 0.0).unwrap(),
            [110.5, 0.0, 0.0]
        ));
    }

    #[test]
    fn dragging_the_gap_keeps_the_count() {
        let row = layout(Pattern::Row(run(X, 3)));
        let apart = dragged(row, Handle::Gap(0), [5.3, 0.0, 0.0], Keep::Gap);
        assert_eq!(count(&apart, 0), 3);
        assert!((gap(&apart, 0) - 15.3).abs() < 1e-9);
    }

    #[test]
    fn a_grids_directions_change_on_their_own_and_one_may_be_empty() {
        let grid = layout(Pattern::Grid([run(X, 2), run(Y, 1)]));
        let wide = dragged(grid, Handle::End(1), [0.0, 62.0, 0.0], Keep::Gap);
        assert_eq!((count(&wide, 0), count(&wide, 1)), (2, 3));
        let flat = dragged(grid, Handle::End(1), [0.0, -300.0, 0.0], Keep::Gap);
        assert_eq!((count(&flat, 0), count(&flat, 1)), (2, 0));
        // Not both.
        let left = dragged(flat, Handle::End(0), [-300.0, 0.0, 0.0], Keep::Gap);
        assert_eq!((count(&left, 0), count(&left, 1)), (1, 0));
        // The empty direction's end is at the group's own.
        assert!(close(
            flat.place(Handle::End(1), 0.0).unwrap(),
            [0.0, 10.0, 0.0]
        ));
        assert!(flat.place(Handle::Gap(1), 0.0).is_none());
    }

    #[test]
    fn a_rings_end_goes_round_past_half_a_turn() {
        let start = ring(1);
        let mut drag = HandleDrag::new(start, Handle::End(0), 0.0).unwrap();
        let (from, _) = drag.track();
        let at = |degrees: f64| {
            let pivot = [50.0, 0.0, 0.0];
            add(
                pivot,
                array::rotate(array::about(Z, degrees), sub(from, pivot)),
            )
        };
        let mut last = start;
        for degrees in (0..=270).step_by(30) {
            last = drag.to(at(f64::from(degrees)), false, FREE, Keep::Gap);
        }
        assert_eq!(count(&last, 0), 7);
        // Never onto the original.
        for degrees in (270..=500).step_by(30) {
            last = drag.to(at(f64::from(degrees)), false, FREE, Keep::Gap);
        }
        assert_eq!(count(&last, 0), 7);
    }

    #[test]
    fn a_full_ring_stays_full_when_its_angle_changes() {
        let full = ring(7);
        let six = full.set(Handle::Gap(0), Value::Angle(60.0));
        assert_eq!((count(&six, 0), gap(&six, 0)), (5, 60.0));
        let part = ring(2).set(Handle::Gap(0), Value::Angle(30.0));
        assert_eq!((count(&part, 0), gap(&part, 0)), (2, 30.0));
        // Fewer if they'd go past the original; the other way round is fine.
        let fewer = ring(5).set(Handle::Gap(0), Value::Angle(-90.0));
        assert_eq!((count(&fewer, 0), gap(&fewer, 0)), (3, -90.0));
    }

    #[test]
    fn a_dragged_ring_angle_goes_by_steps_or_freely() {
        let start = ring(3);
        let mut drag = HandleDrag::new(start, Handle::Gap(0), 0.0).unwrap();
        let pivot = [50.0, 0.0, 0.0];
        let to = |degrees: f64| {
            add(
                pivot,
                array::rotate(array::about(Z, degrees), sub([0.0; 3], pivot)),
            )
        };
        assert!((gap(&drag.to(to(58.0), false, FREE, Keep::Gap), 0) - 58.0).abs() < 1e-6);
        let steps = DragSteps {
            distance: 10.0,
            angle: 15.0,
        };
        assert!((gap(&drag.to(to(58.0), false, steps, Keep::Gap), 0) - 60.0).abs() < 1e-9);
        // A point snapped to is exact.
        assert!((gap(&drag.to(to(58.0), true, steps, Keep::Gap), 0) - 58.0).abs() < 1e-6);
        assert!((gap(&drag.to(to(58.0), true, FREE, Keep::Gap), 0) - 58.0).abs() < 1e-6);
    }

    #[test]
    fn lengths_go_by_steps_only_when_asked() {
        let row = layout(Pattern::Row(run(X, 3)));
        let steps = DragSteps {
            distance: 5.0,
            angle: 0.0,
        };
        let mut drag = HandleDrag::new(row, Handle::Gap(0), 0.0).unwrap();
        let to = add(drag.track().0, [3.3, 0.0, 0.0]);
        assert!((gap(&drag.to(to, false, FREE, Keep::Gap), 0) - 13.3).abs() < 1e-9);
        assert!((gap(&drag.to(to, false, steps, Keep::Gap), 0) - 15.0).abs() < 1e-9);
        let mut center = HandleDrag::new(ring(3), Handle::Center, 0.0).unwrap();
        let to = add(center.track().0, [3.3, 0.0, 0.0]);
        let moved = center.to(to, false, steps, Keep::Gap);
        assert!(matches!(
            moved.value(Handle::Center),
            Some(Value::Length(radius)) if (radius - 55.0).abs() < 1e-9
        ));
    }

    #[test]
    fn a_rings_middle_moves_across_its_axis_and_takes_a_radius() {
        let start = ring(3);
        let moved = dragged(start, Handle::Center, [10.0, 5.0, 30.0], Keep::Gap);
        assert!(close(
            moved.place(Handle::Center, 0.0).unwrap(),
            [60.0, 5.0, 0.0]
        ));
        let wide = start.set(Handle::Center, Value::Length(80.0));
        assert!(close(
            wide.place(Handle::Center, 0.0).unwrap(),
            [80.0, 0.0, 0.0]
        ));
        assert_eq!(wide.value(Handle::Center), Some(Value::Length(80.0)));
    }

    #[test]
    fn the_last_copys_rise_and_twist_are_shared_out() {
        let row = layout(Pattern::Row(run(X, 4)));
        let stairs = dragged(row, Handle::Rise, [0.0, 0.0, 40.0], Keep::Gap);
        assert_eq!(stairs.value(Handle::Rise), Some(Value::Length(10.0)));
        assert!(close(
            stairs.copies()[0].point([0.0; 3], [0.0; 3]),
            [30.0, 0.0, 10.0]
        ));
        let mut drag = HandleDrag::new(row, Handle::Twist, 0.0).unwrap();
        let middle = [120.0, 0.0, 0.0];
        let (from, track) = drag.track();
        assert_eq!(track, Track::Plane(X));
        let turned = |degrees: f64| {
            add(
                middle,
                array::rotate(array::about(X, degrees), sub(from, middle)),
            )
        };
        let twisted = drag.to(turned(60.0), false, FREE, Keep::Gap);
        assert!(matches!(
            twisted.value(Handle::Twist),
            Some(Value::Angle(twist)) if (twist - 15.0).abs() < 1e-9
        ));
        // The handle stays under the mouse.
        assert!(close(
            twisted.place(Handle::Twist, 0.0).unwrap(),
            turned(60.0)
        ));
    }

    #[test]
    fn values_of_another_kind_or_missing_handles_change_nothing() {
        let row = layout(Pattern::Row(run(X, 3)));
        assert_eq!(row.set(Handle::End(0), Value::Angle(3.0)), row);
        assert_eq!(row.set(Handle::End(1), Value::Count(3)), row);
        assert_eq!(row.set(Handle::Center, Value::Length(3.0)), row);
        assert_eq!(count(&row.set(Handle::End(0), Value::Count(0)), 0), 1);
        assert_eq!(
            count(&row.set(Handle::End(0), Value::Count(9999)), 0),
            MOST_COPIES
        );
    }
}
