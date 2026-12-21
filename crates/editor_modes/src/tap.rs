//! Keys that tell a tap from a hold, followed once per frame:
//!
//! - [`Tap`]: a key tapped (down and up again quickly, nothing else done meanwhile), e.g. the Fast
//!   Edit mode's key: Alt tapped switches modes, Alt held for Alt + Tab or Alt + a drag doesn't.
//! - [`Latch`]: a switch on a key, tapped to toggle it, held to flip it for as long as it's held,
//!   e.g. snapping on Space: tapped, snapping stays on; held while it's off, it snaps until let go.

use std::time::{Duration, Instant};

/// How long a key may be held for it to be a tap.
pub const TAP: Duration = Duration::from_millis(300);

/// Taps of a key.
#[derive(Default)]
pub struct Tap {
    /// While the key is held: when it went down, and whether it can still end as a tap.
    down: Option<Down>,
}

struct Down {
    since: Instant,
    tapping: bool,
}

impl Tap {
    pub const fn new() -> Self {
        Self { down: None }
    }

    /// One frame at `now`: whether the key is `held`, and whether something `interrupted` it (a
    /// mouse button down, another key, the game not focused), which keeps it from being a tap.
    /// Whether it was tapped: it came up within [`TAP`] of going down, uninterrupted.
    pub fn step(&mut self, now: Instant, held: bool, interrupted: bool) -> bool {
        match (&mut self.down, held) {
            (None, true) => {
                self.down = Some(Down {
                    since: now,
                    tapping: !interrupted,
                });
                false
            }
            (Some(down), true) => {
                down.tapping &= !interrupted && now.duration_since(down.since) <= TAP;
                false
            }
            (Some(down), false) => {
                let tapped = down.tapping && !interrupted && now.duration_since(down.since) <= TAP;
                self.down = None;
                tapped
            }
            (None, false) => false,
        }
    }

    /// Whether the key is down (as of the last step).
    pub fn is_down(&self) -> bool {
        self.down.is_some()
    }

    /// Forgets a press going on: its release won't be a tap.
    pub fn cancel(&mut self) {
        if let Some(down) = &mut self.down {
            down.tapping = false;
        }
    }
}

/// A switch on a key: a tap toggles it, holding the key flips it while held.
///
/// While the key is down the switch is already flipped, so a drag started right away has it; if
/// the key then comes up as a tap, it stays so, else it goes back.
#[derive(Default)]
pub struct Latch {
    on: bool,
    tap: Tap,
}

impl Latch {
    pub const fn new(on: bool) -> Self {
        Self {
            on,
            tap: Tap::new(),
        }
    }

    /// One frame (see [`Tap::step`]); whether it's on now.
    pub fn step(&mut self, now: Instant, held: bool, interrupted: bool) -> bool {
        if self.tap.step(now, held, interrupted) {
            self.on = !self.on;
        }
        self.is_on()
    }

    /// Whether it's on: toggled on, or flipped by the key held.
    pub fn is_on(&self) -> bool {
        self.on != self.tap.is_down()
    }

    /// Whether it's toggled on, the key aside.
    pub fn is_toggled(&self) -> bool {
        self.on
    }

    /// Toggles it on or off, the key aside (a button, say).
    pub fn set(&mut self, on: bool) {
        self.on = on;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn a_quick_press_is_a_tap() {
        let start = Instant::now();
        let mut tap = Tap::new();
        assert!(!tap.step(start, true, false));
        assert!(!tap.step(ms(start, 100), true, false));
        assert!(tap.step(ms(start, 150), false, false));
        assert!(!tap.step(ms(start, 200), false, false));
    }

    #[test]
    fn a_long_press_is_no_tap() {
        let start = Instant::now();
        let mut tap = Tap::new();
        tap.step(start, true, false);
        tap.step(ms(start, 400), true, false);
        assert!(!tap.step(ms(start, 450), false, false));
    }

    #[test]
    fn coming_up_late_is_no_tap_even_without_a_frame_between() {
        let start = Instant::now();
        let mut tap = Tap::new();
        tap.step(start, true, false);
        assert!(!tap.step(ms(start, 301), false, false));
    }

    #[test]
    fn an_interruption_spoils_the_tap() {
        let start = Instant::now();
        let mut tap = Tap::new();
        tap.step(start, true, false);
        tap.step(ms(start, 50), true, true);
        tap.step(ms(start, 80), true, false);
        assert!(!tap.step(ms(start, 100), false, false));

        // Pressed while interrupted, or released then.
        tap.step(ms(start, 200), true, true);
        assert!(!tap.step(ms(start, 250), false, false));
        tap.step(ms(start, 300), true, false);
        assert!(!tap.step(ms(start, 350), false, true));
    }

    #[test]
    fn a_cancelled_press_is_no_tap() {
        let start = Instant::now();
        let mut tap = Tap::new();
        tap.step(start, true, false);
        tap.cancel();
        assert!(!tap.step(ms(start, 50), false, false));
        // The next one counts again.
        tap.step(ms(start, 100), true, false);
        assert!(tap.step(ms(start, 150), false, false));
    }

    #[test]
    fn a_tap_toggles_the_latch_without_flicker() {
        let start = Instant::now();
        let mut latch = Latch::new(false);
        assert!(!latch.step(start, false, false));
        // Down: flipped at once, and it stays so after a tap.
        assert!(latch.step(ms(start, 10), true, false));
        assert!(latch.step(ms(start, 100), false, false));
        assert!(latch.is_toggled());
        assert!(latch.step(ms(start, 500), false, false));
        // Another tap: off again.
        assert!(!latch.step(ms(start, 600), true, false));
        assert!(!latch.step(ms(start, 650), false, false));
        assert!(!latch.is_toggled());
    }

    #[test]
    fn holding_flips_the_latch_until_let_go() {
        let start = Instant::now();
        let mut latch = Latch::new(false);
        assert!(latch.step(start, true, false));
        assert!(latch.step(ms(start, 1000), true, false));
        assert!(!latch.step(ms(start, 1100), false, false));
        assert!(!latch.is_toggled());

        // Toggled on, holding turns it off meanwhile.
        latch.set(true);
        assert!(!latch.step(ms(start, 2000), true, false));
        assert!(latch.step(ms(start, 3000), false, false));
    }

    #[test]
    fn a_quick_hold_used_with_a_drag_goes_back() {
        let start = Instant::now();
        let mut latch = Latch::new(false);
        assert!(latch.step(start, true, false));
        // The mouse button went down meanwhile: it was a hold.
        assert!(latch.step(ms(start, 50), true, true));
        assert!(!latch.step(ms(start, 120), false, false));
    }
}
