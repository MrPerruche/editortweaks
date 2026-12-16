//! The maths of dragging the editor's sliders, for the mod's `features/slider_drag`: which drags are
//! absolute, drags past a slider's ends, Alt-drags, drags whose mouse release got lost, and carrying
//! on from a property's limit. No game code, so `cargo test -p slider_math` runs anywhere.
//!
//! The game's drag (`UBrickSliderWidget::NativeOnMouseMove`, see the mod's `game/slider_drag.rs`):
//! an absolute drag puts the value under the cursor (`Min + (X - Left) / Width * (Max - Min)`), a
//! relative one moves it by the mouse's movement and keeps the hidden cursor over the slider.

use std::time::{Duration, Instant};

/// `FModifierKeysState` bits for the left and right Shift keys.
pub const SHIFT: u16 = 0b00_0011;
/// `FModifierKeysState` bits for the left and right Control keys.
pub const CONTROL: u16 = 0b00_1100;
/// The left Control key's bit.
const LEFT_CONTROL: u16 = 0b00_0100;

/// Whether the game drags absolutely (the value under the cursor) with `modifier_keys` held, for a
/// slider whose type uses the fast mode (`fast`, all but the distance types): `!Shift && fast !=
/// Control`, as `NativeOnMouseMove` decides.
pub fn is_absolute(fast: bool, modifier_keys: u16) -> bool {
    let shift = modifier_keys & SHIFT != 0;
    let control = modifier_keys & CONTROL != 0;
    !shift && fast != control
}

/// `modifier_keys` with Control released if it's held, else held: the other drag mode.
pub fn toggle_control(modifier_keys: u16) -> u16 {
    if modifier_keys & CONTROL != 0 {
        modifier_keys & !CONTROL
    } else {
        modifier_keys | LEFT_CONTROL
    }
}

/// Whether a slider's ends are the same value (or aren't numbers): an absolute drag would never
/// leave it.
pub fn degenerate(min: f32, max: f32) -> bool {
    !(max > min && (max - min).is_finite())
}

/// The value an absolute drag puts under the cursor at `x`, on a slider from `left` that is `width`
/// wide, going from `min` to `max`; past its ends proportionally.
pub fn value_at(x: f32, left: f32, width: f32, min: f32, max: f32) -> f32 {
    min + (x - left) / width * (max - min)
}

/// A mouse move during an absolute drag, as [`Absolute::step`] needs it. Positions and widths in
/// screen pixels.
#[derive(Clone, Copy, Debug)]
pub struct Move {
    /// Where the cursor is, along X.
    pub x: f32,
    /// The mouse's movement along X (raw mouse counts: the slider captures the mouse).
    pub moved: f32,
    /// The slider's left edge and width on screen.
    pub left: f32,
    pub width: f32,
    /// The slider's ends.
    pub min: f32,
    pub max: f32,
    /// The value being dragged to now (`DragValue`).
    pub current: f32,
}

/// What to do with a mouse move of an absolute drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// Let the game drag as it does.
    Game,
    /// Drag to this value, with the game keeping the cursor over the slider (moving nothing).
    Set(f32),
}

/// An absolute drag of a slider that may go past its ends.
///
/// Over the slider, the game drags (the value under the cursor). Once the cursor leaves it sideways,
/// the drag is taken over for good: the value moves by the mouse's movement, as far as it would
/// have moved the cursor over the slider (its whole width is the whole range), and the game keeps
/// the hidden cursor over the slider meanwhile, as in its relative drags. So the cursor never needs
/// moving back from the screen's edges, and never strays onto another monitor. For good: once
/// taken over, the cursor isn't where the value is any more, and handing back would make the value
/// jump to it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Absolute {
    taken_over: bool,
}

impl Absolute {
    /// Whether the drag is taken over (see the type's doc).
    pub fn taken_over(&self) -> bool {
        self.taken_over
    }

    /// Takes the drag over now, wherever the cursor is: after something else moved the value (an
    /// Alt-drag, which keeps the cursor over the slider), the value under the cursor isn't the
    /// value any more.
    pub fn take_over(&mut self) {
        self.taken_over = true;
    }

    /// What to do with the mouse move `event`. The slider's ends must not be [`degenerate`].
    pub fn step(&mut self, event: &Move) -> Step {
        if !(event.width > 0.0 && event.width.is_finite()) {
            return Step::Game;
        }
        if !self.taken_over {
            let over = (event.left..=event.left + event.width).contains(&event.x);
            if over || !event.x.is_finite() {
                return Step::Game;
            }
            self.taken_over = true;
            // Where the game would have put it: on from there.
            return Step::Set(value_at(
                event.x,
                event.left,
                event.width,
                event.min,
                event.max,
            ));
        }
        let moved = if event.moved.is_finite() {
            event.moved
        } else {
            0.0
        };
        Step::Set(event.current + moved / event.width * (event.max - event.min))
    }
}

/// Alt-drag speed with the mouse one slider width away from where Alt was pressed (four times that
/// at two widths): the value changes by this much of its own size per second, e.g. 1.0 moves 100
/// by 100 per second. So it grows exponentially, ×2.7 per second at 1.0.
pub const ALT_DRAG_SPEED: f64 = 1.0;
/// Near zero, where that gets slow, the value still changes by at least this much of the slider's
/// range per second (with the mouse one slider width away). Above zero.
pub const ALT_DRAG_MIN_SPEED: f64 = 0.01;
/// Alt-drag speed factor while Shift is held too: as much slower as Shift makes normal drags
/// (0.002 instead of 0.05 per mouse count).
pub const ALT_DRAG_SHIFT_FACTOR: f32 = 1.0 / 25.0;
/// Alt-drag speed factor while Control is held too (with Shift too, both apply).
pub const ALT_DRAG_CONTROL_FACTOR: f32 = 1.0 / 4.0;

/// The Alt-drag speed factor of Shift and Control.
pub fn alt_drag_factor(shift: bool, control: bool) -> f32 {
    let mut factor = 1.0;
    if shift {
        factor *= ALT_DRAG_SHIFT_FACTOR;
    }
    if control {
        factor *= ALT_DRAG_CONTROL_FACTOR;
    }
    factor
}

/// Where an Alt-drag takes `current` on a slider from `min` to `max`, with the mouse held
/// `distance` slider widths away (negative to the left) for `seconds`.
pub fn alt_drag_target(current: f32, min: f32, max: f32, distance: f32, seconds: f32) -> f32 {
    let amount = distance * distance.abs() * seconds;
    if amount == 0.0 || !amount.is_finite() {
        return current;
    }
    let span = if degenerate(min, max) { 1.0 } else { max - min };
    // The speed is `ALT_DRAG_SPEED * hypot(value, scale)`: proportional to the value far from zero,
    // `span * ALT_DRAG_MIN_SPEED` at zero. With `value = scale * sinh(u)`, that's `u` changing at
    // a constant rate, so a step of any length lands exactly where it should (no overshooting
    // past zero when frames are slow).
    let scale = f64::from(span) * ALT_DRAG_MIN_SPEED / ALT_DRAG_SPEED;
    let u = (f64::from(current) / scale).asinh() + ALT_DRAG_SPEED * f64::from(amount);
    (scale * u.sinh()) as f32
}

/// How long the mouse button must have been up during a drag before the drag is ended by the mod:
/// the game's own release is usually just behind (Windows tells the button's state before the game
/// handles its release), and ends it itself.
pub const STUCK_AFTER: Duration = Duration::from_millis(200);

/// Watches the mouse button during a drag: the game only ends a drag when it gets the button's
/// release, which can be lost (the window losing the focus mid-drag), and drags on every mouse
/// move until then.
#[derive(Clone, Copy, Debug, Default)]
pub struct ButtonWatch {
    up_since: Option<Instant>,
}

/// What a mouse move during a drag should do, by the mouse button.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    /// Held: drag.
    Down,
    /// Up for less than [`STUCK_AFTER`]: move nothing, the game's release is likely on its way.
    Released,
    /// Up for longer: the release was lost, end the drag.
    Lost,
}

impl ButtonWatch {
    /// Whether the button is `up` (as Windows tells, with the game's window focused) at `now`.
    pub fn check(&mut self, up: bool, now: Instant) -> Button {
        if !up {
            self.up_since = None;
            return Button::Down;
        }
        let since = *self.up_since.get_or_insert(now);
        if now.saturating_duration_since(since) < STUCK_AFTER {
            Button::Released
        } else {
            Button::Lost
        }
    }
}

/// Which component of a property's value a drag step stored, if its property kept another value
/// than the one asked for: the drag then carries on from the value kept.
///
/// `requested` and `stored` are the values asked for and kept (one per component), `sent` the
/// value the dragged slider sent, and `in_row` the slider's place among its row's sliders, if it's
/// in a row (`Some(None)`: a row, but not its slider). `None` if nothing was kept differently, or
/// not this slider's value (another property stored during the step).
pub fn kept_component(
    requested: &[f32],
    stored: &[f32],
    sent: f32,
    in_row: Option<Option<usize>>,
) -> Option<usize> {
    if requested == stored {
        return None;
    }
    // With the axes locked, the slider's value went into every component: its own place says which
    // one is its. Out of a row, the first that holds it and was changed.
    let component = match in_row {
        Some(place) => place,
        None => (0..requested.len().min(stored.len()))
            .find(|&i| requested[i] == sent && stored[i] != sent),
    };
    component.filter(|&i| requested.get(i) == Some(&sent) && i < stored.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT_SHIFT: u16 = 0b0001;

    #[test]
    fn drag_modes_follow_shift_and_control() {
        // Fast types: absolute, Control makes them relative, Shift always relative.
        assert!(is_absolute(true, 0));
        assert!(!is_absolute(true, LEFT_CONTROL));
        assert!(!is_absolute(true, LEFT_SHIFT));
        assert!(!is_absolute(true, LEFT_SHIFT | LEFT_CONTROL));
        // Distance types: relative, Control makes them absolute.
        assert!(!is_absolute(false, 0));
        assert!(is_absolute(false, 0b1000));
        assert!(!is_absolute(false, LEFT_SHIFT | 0b1000));
    }

    #[test]
    fn toggling_control_switches_the_drag_mode() {
        assert_eq!(toggle_control(0), 0b0100);
        assert_eq!(toggle_control(0b0100), 0);
        assert_eq!(toggle_control(0b1000), 0);
        assert_eq!(toggle_control(0b1100), 0);
        assert_eq!(toggle_control(0b0001), 0b0101);
        // Without Shift (which makes any drag relative), it switches between the two.
        for keys in [0, 0b0100, 0b1000] {
            assert_ne!(
                is_absolute(true, keys),
                is_absolute(true, toggle_control(keys))
            );
        }
    }

    #[test]
    fn same_or_broken_ends_are_degenerate() {
        assert!(degenerate(5.0, 5.0));
        assert!(degenerate(6.0, 5.0));
        assert!(degenerate(f32::NAN, 5.0));
        assert!(degenerate(f32::MIN, f32::MAX));
        assert!(degenerate(0.0, f32::INFINITY));
        assert!(!degenerate(0.0, 1.0));
        assert!(!degenerate(-1e6, 1e6));
    }

    fn event(x: f32, moved: f32, current: f32) -> Move {
        // A slider from x = 100 to 300 on screen, going from 0 to 10.
        Move {
            x,
            moved,
            left: 100.0,
            width: 200.0,
            min: 0.0,
            max: 10.0,
            current,
        }
    }

    #[test]
    fn over_the_slider_the_game_drags() {
        let mut drag = Absolute::default();
        assert_eq!(drag.step(&event(100.0, 5.0, 0.0)), Step::Game);
        assert_eq!(drag.step(&event(200.0, 5.0, 5.0)), Step::Game);
        assert_eq!(drag.step(&event(300.0, 5.0, 10.0)), Step::Game);
        assert!(!drag.taken_over());
    }

    #[test]
    fn past_an_end_the_value_carries_on_from_where_the_cursor_left() {
        let mut drag = Absolute::default();
        // 20 pixels past the right end: a tenth of the width, a tenth of the range past 10.
        assert_eq!(drag.step(&event(320.0, 20.0, 10.0)), Step::Set(11.0));
        assert!(drag.taken_over());
        // Then by the mouse's movement, whatever the cursor's place (kept over the slider).
        assert_eq!(drag.step(&event(300.0, 40.0, 11.0)), Step::Set(13.0));
        assert_eq!(drag.step(&event(300.0, -20.0, 13.0)), Step::Set(12.0));
        // Past the left end the same way.
        let mut drag = Absolute::default();
        assert_eq!(drag.step(&event(80.0, -20.0, 0.0)), Step::Set(-1.0));
    }

    #[test]
    fn a_taken_over_drag_stays_taken_over_back_over_the_slider() {
        let mut drag = Absolute::default();
        drag.step(&event(320.0, 20.0, 10.0));
        // Back over the slider, the value keeps following the mouse, never jumping to the cursor.
        assert_eq!(drag.step(&event(150.0, -40.0, 11.0)), Step::Set(9.0));
        assert_eq!(drag.step(&event(150.0, -100.0, 9.0)), Step::Set(4.0));
    }

    #[test]
    fn a_taken_over_drag_follows_the_value_it_was_given() {
        // A property stopping the value at its limit (the drag value set back): moving back takes
        // effect at once.
        let mut drag = Absolute::default();
        drag.step(&event(320.0, 20.0, 10.0));
        assert_eq!(drag.step(&event(300.0, -20.0, 10.5)), Step::Set(9.5));
    }

    #[test]
    fn a_drag_taken_over_by_hand_follows_the_mouse_over_the_slider() {
        // After an Alt-drag left the value at 50 with the cursor in the middle (5): no jump to 5.
        let mut drag = Absolute::default();
        drag.take_over();
        assert_eq!(drag.step(&event(200.0, 20.0, 50.0)), Step::Set(51.0));
    }

    #[test]
    fn broken_moves_change_nothing() {
        let mut drag = Absolute::default();
        let mut zero_width = event(400.0, 5.0, 0.0);
        zero_width.width = 0.0;
        assert_eq!(drag.step(&zero_width), Step::Game);
        assert_eq!(drag.step(&event(f32::NAN, 5.0, 0.0)), Step::Game);
        assert!(!drag.taken_over());
        drag.step(&event(320.0, 20.0, 10.0));
        assert_eq!(drag.step(&event(300.0, f32::NAN, 11.0)), Step::Set(11.0));
    }

    #[test]
    fn value_at_maps_the_slider_and_beyond() {
        assert_eq!(value_at(100.0, 100.0, 200.0, 0.0, 10.0), 0.0);
        assert_eq!(value_at(200.0, 100.0, 200.0, 0.0, 10.0), 5.0);
        assert_eq!(value_at(500.0, 100.0, 200.0, 0.0, 10.0), 20.0);
        assert_eq!(value_at(0.0, 100.0, 200.0, -10.0, 10.0), -20.0);
    }

    #[test]
    fn alt_drag_speeds_up_with_the_value() {
        // One width away for a second: about ×e far from zero, either sign.
        let up = alt_drag_target(100.0, 0.0, 10.0, 1.0, 1.0);
        assert!((up / 100.0 - std::f32::consts::E).abs() < 0.01, "{up}");
        let down = alt_drag_target(100.0, 0.0, 10.0, -1.0, 1.0);
        assert!(
            (down * std::f32::consts::E / 100.0 - 1.0).abs() < 0.01,
            "{down}"
        );
        // Twice the distance: four times the amount.
        let far = alt_drag_target(100.0, 0.0, 10.0, 2.0, 0.25);
        assert!((far - up).abs() < 0.01, "{far} vs {up}");
    }

    #[test]
    fn alt_drag_crosses_zero_without_stalling() {
        // From 0 it still moves, at about a hundredth of the range per second.
        let moved = alt_drag_target(0.0, 0.0, 10.0, 1.0, 0.1);
        assert!(moved > 0.009 && moved < 0.011, "{moved}");
        // A long step lands past zero instead of overshooting wildly.
        let crossed = alt_drag_target(0.05, 0.0, 10.0, -1.0, 1.0);
        assert!(crossed < 0.0 && crossed > -0.2, "{crossed}");
        // Degenerate ends use a span of 1.
        assert!(alt_drag_target(0.0, 3.0, 3.0, 1.0, 1.0) > 0.0);
    }

    #[test]
    fn alt_drag_holds_still_without_distance_or_time() {
        assert_eq!(alt_drag_target(42.0, 0.0, 10.0, 0.0, 1.0), 42.0);
        assert_eq!(alt_drag_target(42.0, 0.0, 10.0, 1.0, 0.0), 42.0);
        assert_eq!(alt_drag_target(42.0, 0.0, 10.0, f32::NAN, 1.0), 42.0);
    }

    #[test]
    fn modifier_keys_slow_alt_drags() {
        assert_eq!(alt_drag_factor(false, false), 1.0);
        assert_eq!(alt_drag_factor(true, false), ALT_DRAG_SHIFT_FACTOR);
        assert_eq!(alt_drag_factor(false, true), ALT_DRAG_CONTROL_FACTOR);
        assert_eq!(
            alt_drag_factor(true, true),
            ALT_DRAG_SHIFT_FACTOR * ALT_DRAG_CONTROL_FACTOR
        );
    }

    #[test]
    fn a_lost_release_ends_the_drag_after_a_while() {
        let start = Instant::now();
        let mut watch = ButtonWatch::default();
        assert_eq!(watch.check(false, start), Button::Down);
        assert_eq!(watch.check(true, start), Button::Released);
        assert_eq!(
            watch.check(true, start + Duration::from_millis(199)),
            Button::Released
        );
        assert_eq!(watch.check(true, start + STUCK_AFTER), Button::Lost);
        // Pressed again: the wait starts over.
        assert_eq!(watch.check(false, start + STUCK_AFTER), Button::Down);
        assert_eq!(
            watch.check(true, start + Duration::from_millis(300)),
            Button::Released
        );
    }

    #[test]
    fn the_kept_component_is_the_dragged_ones() {
        // Nothing kept differently.
        assert_eq!(kept_component(&[1.0, 2.0], &[1.0, 2.0], 1.0, None), None);
        // Out of a row: the component holding the value sent that was changed.
        assert_eq!(
            kept_component(&[1.0, 50.0, 3.0], &[1.0, 40.0, 3.0], 50.0, None),
            Some(1)
        );
        // Locked axes: every component got the value; the row says which slider this is.
        assert_eq!(
            kept_component(&[50.0; 3], &[40.0, 50.0, 30.0], 50.0, Some(Some(2))),
            Some(2)
        );
        // Another property's store (the value sent isn't there).
        assert_eq!(kept_component(&[7.0], &[6.0], 50.0, None), None);
        assert_eq!(kept_component(&[7.0], &[6.0], 50.0, Some(Some(0))), None);
        // A row, but not this slider's.
        assert_eq!(
            kept_component(&[50.0; 3], &[40.0; 3], 50.0, Some(None)),
            None
        );
    }
}
