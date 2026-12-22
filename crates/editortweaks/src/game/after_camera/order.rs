//! Which of the editor's ticks and the camera's updates is when to show (see [`super`]). No game
//! code: `T` is the tick waiting.

/// What to do at an update of a camera.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Update<T> {
    /// The editor's camera is where it is this frame: show what this tick left.
    Show(T),
    /// The editor's camera was updated without an editor ticking: it was left.
    NoEditor,
    /// Nothing: another player's camera, or the tick didn't wait for it.
    Nothing,
}

pub struct Order<T> {
    waiting: Option<T>,
    /// Updates come after the ticks.
    follows: bool,
    /// The camera last known to be the editor's.
    camera: Option<usize>,
    /// The editor ticked since that camera's last update.
    ticked: bool,
}

impl<T: Copy> Order<T> {
    pub const fn new() -> Self {
        Self {
            waiting: None,
            follows: false,
            camera: None,
            ticked: false,
        }
    }

    /// The editor ticked: the tick to show right away, if no update is expected.
    pub fn tick(&mut self, tick: T) -> Option<T> {
        if self.waiting.replace(tick).is_some() {
            // None came after the last tick (the game is paused).
            self.follows = false;
        }
        self.ticked = true;
        if self.follows {
            None
        } else {
            self.waiting.take()
        }
    }

    /// The tick waiting for an update.
    pub fn waiting(&self) -> Option<T> {
        self.waiting
    }

    /// `camera` was updated; `is_editors`: it's that of the editor whose tick is waiting.
    pub fn update(&mut self, camera: usize, is_editors: bool) -> Update<T> {
        if is_editors && let Some(tick) = self.waiting.take() {
            self.camera = Some(camera);
            self.follows = true;
            self.ticked = false;
            return Update::Show(tick);
        }
        if self.waiting.is_none() {
            // Ticks may wait again.
            self.follows = true;
        }
        if self.camera != Some(camera) || core::mem::take(&mut self.ticked) {
            return Update::Nothing;
        }
        self.waiting = None;
        Update::NoEditor
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINE: usize = 1;
    const OTHER: usize = 2;

    /// An order that saw a frame: its tick shown right away, then the camera's update.
    fn started() -> Order<u32> {
        let mut order = Order::new();
        assert_eq!(order.tick(0), Some(0));
        assert_eq!(order.update(MINE, false), Update::Nothing);
        assert_eq!(order.tick(1), None);
        assert_eq!(order.update(MINE, true), Update::Show(1));
        order
    }

    #[test]
    fn each_tick_shows_once_after_its_camera() {
        let mut order = started();
        for tick in 2..10 {
            assert_eq!(order.tick(tick), None);
            assert_eq!(order.update(MINE, true), Update::Show(tick));
        }
    }

    #[test]
    fn with_no_updates_ticks_show_right_away() {
        let mut order = Order::new();
        for tick in 0..5 {
            assert_eq!(order.tick(tick), Some(tick));
        }
    }

    #[test]
    fn paused_ticks_show_right_away_until_updates_are_back() {
        let mut order = started();
        // The first one waits in vain.
        assert_eq!(order.tick(2), None);
        for tick in 3..6 {
            assert_eq!(order.tick(tick), Some(tick));
        }
        // Back: not taken as the editor left.
        assert_eq!(order.update(MINE, false), Update::Nothing);
        assert_eq!(order.tick(6), None);
        assert_eq!(order.update(MINE, true), Update::Show(6));
    }

    #[test]
    fn other_players_cameras_change_nothing() {
        let mut order = started();
        for tick in 2..10 {
            assert_eq!(order.update(OTHER, false), Update::Nothing);
            assert_eq!(order.tick(tick), None);
            assert_eq!(order.update(OTHER, false), Update::Nothing);
            assert_eq!(order.update(MINE, true), Update::Show(tick));
            assert_eq!(order.update(OTHER, false), Update::Nothing);
        }
    }

    #[test]
    fn the_editor_left_is_told_from_the_next_update() {
        let mut order = started();
        assert_eq!(order.update(OTHER, false), Update::Nothing);
        assert_eq!(order.update(MINE, false), Update::NoEditor);
        assert_eq!(order.update(MINE, false), Update::NoEditor);
        // And back in one.
        assert_eq!(order.tick(5), None);
        assert_eq!(order.update(MINE, true), Update::Show(5));
    }

    #[test]
    fn an_editor_gone_after_its_tick_is_told_too() {
        let mut order = started();
        assert_eq!(order.tick(2), None);
        // Its tick waits, but the editor is no longer there.
        assert_eq!(order.update(MINE, false), Update::Nothing);
        assert_eq!(order.update(MINE, false), Update::NoEditor);
        assert_eq!(order.waiting(), None);
    }

    #[test]
    fn a_new_camera_is_taken_over() {
        let mut order = started();
        assert_eq!(order.tick(2), None);
        assert_eq!(order.update(OTHER, true), Update::Show(2));
        assert_eq!(order.update(MINE, false), Update::Nothing);
        assert_eq!(order.update(OTHER, false), Update::NoEditor);
    }
}
