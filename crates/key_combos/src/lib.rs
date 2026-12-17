//! Which of the things bound to a key a press of it is for, when some need modifier keys held: with
//! Ctrl held, what's bound to Ctrl + X gets a press of X, and what's bound to X alone doesn't. The
//! game does that among its own bindings (Unreal does, within an input component); this does it
//! between the game's and the mod's, and among the mod's.
//!
//! It's decided when the key goes down and stays so until it's let go: pressing Control while a key
//! is held takes that key from nothing. No game code: the mod's feature `key_combos` tells what's
//! bound and keeps keys from the game.

use std::collections::HashMap;

/// Modifier keys, those held or those a binding needs.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Modifiers(u8);

impl Modifiers {
    pub const NONE: Self = Self(0);

    pub const fn new(shift: bool, ctrl: bool, alt: bool, windows: bool) -> Self {
        Self(shift as u8 | (ctrl as u8) << 1 | (alt as u8) << 2 | (windows as u8) << 3)
    }

    /// Whether a binding needing these is reached with `held` held: others may be held too.
    pub const fn reached_with(self, held: Self) -> bool {
        self.0 & !held.0 == 0
    }

    /// Whether a binding needing these covers one of the same key needing `fewer`: all of those, and
    /// others.
    pub const fn covers(self, fewer: Self) -> bool {
        self.0 != fewer.0 && fewer.0 & !self.0 == 0
    }
}

/// What a key that went down has bound to it, as far as the modifier keys held reach it.
#[derive(Default)]
pub struct Bound {
    /// The mod's that do something now.
    pub ours: Vec<Modifiers>,
    /// The game's that do something now.
    pub games: Vec<Modifiers>,
    /// The game's that do nothing now: the game has them cover others all the same.
    pub games_idle: Vec<Modifiers>,
}

impl Bound {
    /// Whether the press isn't for the game: ours cover everything it has on the key. What
    /// the game has on the very same combination, it keeps.
    fn is_ours(&self) -> bool {
        let mut games = self.games.iter().chain(&self.games_idle).peekable();
        games.peek().is_some() && games.all(|game| self.ours.iter().any(|ours| ours.covers(*game)))
    }
}

struct Press {
    /// Kept from the game, so its release is too.
    ours: bool,
    /// What gets it: anything covered by one of these doesn't.
    first: Vec<Modifiers>,
}

/// The keys held, by virtual key, as decided when they went down.
#[derive(Default)]
pub struct Presses(HashMap<u16, Press>);

impl Presses {
    /// `key` went down. Whether to keep it from the game.
    pub fn pressed(&mut self, key: u16, bound: Bound) -> bool {
        let ours = bound.is_ours();
        let mut first = bound.ours;
        first.extend(bound.games);
        first.retain(|&needs| needs != Modifiers::NONE);
        if first.is_empty() {
            self.0.remove(&key);
            return false;
        }
        self.0.insert(key, Press { ours, first });
        ours
    }

    /// `key`, held, repeats. Whether to keep that from the game.
    pub fn repeated(&self, key: u16) -> bool {
        self.0.get(&key).is_some_and(|press| press.ours)
    }

    /// `key` was let go. Whether to keep that from the game, which didn't see it go down.
    pub fn released(&mut self, key: u16) -> bool {
        self.0.remove(&key).is_some_and(|press| press.ours)
    }

    /// Whether the press of `key` was for something else than a binding needing `needs`.
    pub fn is_covered(&self, key: u16, needs: Modifiers) -> bool {
        self.0
            .get(&key)
            .is_some_and(|press| press.first.iter().any(|first| first.covers(needs)))
    }
}

/// Whether combinations of the key with the virtual key `key` cover it alone: not the mouse's
/// buttons, which the features using them share with the game themselves (dragging with one needs
/// the game's own handling of it), nor the modifier keys.
pub fn is_ordinary(key: u16) -> bool {
    !matches!(key, 0x00..=0x02 | 0x04..=0x06 | 0x10..=0x12 | 0x5B..=0x5C | 0xA0..=0xA5)
}

#[cfg(test)]
mod tests {
    use super::*;

    const X: u16 = 0x58;
    const NONE: Modifiers = Modifiers::NONE;
    const SHIFT: Modifiers = Modifiers::new(true, false, false, false);
    const CTRL: Modifiers = Modifiers::new(false, true, false, false);
    const CTRL_SHIFT: Modifiers = Modifiers::new(true, true, false, false);

    fn bound(ours: &[Modifiers], games: &[Modifiers], games_idle: &[Modifiers]) -> Bound {
        Bound {
            ours: ours.to_vec(),
            games: games.to_vec(),
            games_idle: games_idle.to_vec(),
        }
    }

    #[test]
    fn modifiers() {
        assert!(NONE.reached_with(CTRL) && CTRL.reached_with(CTRL_SHIFT));
        assert!(!CTRL.reached_with(SHIFT) && !CTRL_SHIFT.reached_with(CTRL));
        assert!(CTRL.covers(NONE) && CTRL_SHIFT.covers(CTRL));
        assert!(!CTRL.covers(CTRL) && !CTRL.covers(SHIFT) && !CTRL.covers(CTRL_SHIFT));
    }

    #[test]
    fn our_combination_keeps_the_key_from_the_game() {
        let mut keys = Presses::default();
        assert!(keys.pressed(X, bound(&[CTRL], &[NONE], &[])));
        assert!(keys.repeated(X));
        // Ours on the key alone doesn't get it either; the combination does.
        assert!(keys.is_covered(X, NONE));
        assert!(!keys.is_covered(X, CTRL));
        // The game doesn't see a release of what it didn't see pressed, once.
        assert!(keys.released(X));
        assert!(!keys.released(X) && !keys.repeated(X) && !keys.is_covered(X, NONE));
    }

    #[test]
    fn the_key_alone_goes_to_everyone() {
        let mut keys = Presses::default();
        assert!(!keys.pressed(X, bound(&[], &[NONE], &[])));
        assert!(!keys.is_covered(X, NONE));
        assert!(!keys.released(X));
        // Also if something of ours is on it alone.
        assert!(!keys.pressed(X, bound(&[NONE], &[NONE], &[])));
        assert!(!keys.is_covered(X, NONE));
    }

    #[test]
    fn the_games_combination_covers_ours() {
        let mut keys = Presses::default();
        assert!(!keys.pressed(X, bound(&[NONE], &[CTRL, NONE], &[])));
        assert!(keys.is_covered(X, NONE));
        // Not if it does nothing now: holding Ctrl to snap leaves the keys used meanwhile alone.
        assert!(!keys.pressed(X, bound(&[NONE], &[NONE], &[CTRL])));
        assert!(!keys.is_covered(X, NONE));
    }

    #[test]
    fn the_same_combination_goes_to_both() {
        for (games, idle) in [(&[CTRL, NONE][..], &[][..]), (&[NONE], &[CTRL])] {
            let mut keys = Presses::default();
            assert!(!keys.pressed(X, bound(&[CTRL], games, idle)));
            assert!(!keys.is_covered(X, CTRL));
            assert!(keys.is_covered(X, NONE));
        }
    }

    #[test]
    fn more_modifiers_go_first() {
        let mut keys = Presses::default();
        // Ctrl + Shift + X: the game's, over ours on Ctrl + X.
        assert!(!keys.pressed(X, bound(&[CTRL], &[CTRL_SHIFT, NONE], &[])));
        assert!(keys.is_covered(X, CTRL));
        // Ours, over the game's on both others.
        assert!(keys.pressed(X, bound(&[CTRL_SHIFT], &[CTRL, SHIFT, NONE], &[])));
        // Neither covers the other: the game keeps seeing the key.
        assert!(!keys.pressed(X, bound(&[CTRL], &[SHIFT], &[])));
        assert!(!keys.is_covered(X, CTRL));
    }

    #[test]
    fn a_new_press_decides_again() {
        let mut keys = Presses::default();
        assert!(keys.pressed(X, bound(&[CTRL], &[NONE], &[])));
        // Its release never came (the window lost the focus).
        assert!(!keys.pressed(X, bound(&[], &[NONE], &[])));
        assert!(!keys.repeated(X) && !keys.is_covered(X, NONE) && !keys.released(X));
    }

    #[test]
    fn keys_apart() {
        let mut keys = Presses::default();
        assert!(keys.pressed(X, bound(&[CTRL], &[NONE], &[])));
        // The game has nothing on this one: nothing to keep from it.
        assert!(!keys.pressed(0x5A, bound(&[CTRL], &[], &[])));
        assert!(keys.is_covered(0x5A, NONE));
        assert!(!keys.repeated(0x59) && !keys.is_covered(0x59, NONE));
    }

    #[test]
    fn ordinary_keys() {
        for key in [0x0D, 0x20, 0x30, X, 0x70, 0x60, 0xDD, 0x1B, 0x08, 0x03] {
            assert!(is_ordinary(key), "{key:#x}");
        }
        for key in [
            0x01, 0x02, 0x04, 0x05, 0x06, 0x10, 0x11, 0x12, 0x5B, 0xA0, 0xA5,
        ] {
            assert!(!is_ordinary(key), "{key:#x}");
        }
    }
}
