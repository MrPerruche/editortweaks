//! Which mode is on.

/// What a mode is told, in order (see [`Switch::tick`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event<M> {
    /// The mode is back after an operation of the game's (moving bricks, placing one, picking one
    /// for a property), which may have selected bricks.
    Resumed(M),
    /// The mode is off from now on.
    Left(M),
    /// The mode is on from now on.
    Entered(M),
}

/// Which mode is on. The game's operations (moving bricks, say) aren't modes here: they interrupt
/// the one that's on, which comes back after them. A switch asked for meanwhile waits for that.
pub struct Switch<M> {
    /// The mode every editor opens in.
    first: M,
    current: M,
    wanted: Option<M>,
    /// No operation of the game's was running at the last tick.
    idle: bool,
}

impl<M: Copy + PartialEq> Switch<M> {
    pub const fn new(first: M) -> Self {
        Self {
            first,
            current: first,
            wanted: None,
            idle: true,
        }
    }

    /// The mode that's on (also during an operation: the one it interrupted).
    pub fn current(&self) -> M {
        self.current
    }

    /// Asks for `mode` from the next tick it can be on. The last one asked for counts.
    pub fn ask(&mut self, mode: M) {
        self.wanted = Some(mode);
    }

    /// Another editor opened: it starts in the first mode, whatever was on or asked for in the last
    /// one. That one is gone, so nothing is told.
    pub fn opened(&mut self) {
        *self = Self::new(self.first);
    }

    /// A frame of the editor, `idle` if no operation of the game's is running: what to tell the
    /// modes, in order.
    pub fn tick(&mut self, idle: bool) -> Vec<Event<M>> {
        let mut events = Vec::new();
        let resumed = idle && !self.idle;
        self.idle = idle;
        if !idle {
            return events;
        }
        if resumed {
            events.push(Event::Resumed(self.current));
        }
        if let Some(wanted) = self.wanted.take()
            && wanted != self.current
        {
            events.push(Event::Left(self.current));
            self.current = wanted;
            events.push(Event::Entered(wanted));
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Mode {
        Select,
        Engineering,
        Paint,
    }
    use Event::{Entered, Left, Resumed};
    use Mode::{Engineering, Paint, Select};

    #[test]
    fn starts_in_the_first_mode_and_says_nothing() {
        let mut switch = Switch::new(Select);
        assert_eq!(switch.current(), Select);
        assert_eq!(switch.tick(true), []);
        assert_eq!(switch.tick(true), []);
    }

    #[test]
    fn switches_at_the_next_tick_once() {
        let mut switch = Switch::new(Select);
        switch.ask(Engineering);
        assert_eq!(switch.current(), Select, "not before the tick");
        assert_eq!(switch.tick(true), [Left(Select), Entered(Engineering)]);
        assert_eq!(switch.current(), Engineering);
        assert_eq!(switch.tick(true), []);
    }

    #[test]
    fn asking_for_the_mode_that_is_on_changes_nothing() {
        let mut switch = Switch::new(Select);
        switch.ask(Select);
        assert_eq!(switch.tick(true), []);
        // Nor is it remembered.
        switch.ask(Engineering);
        assert_eq!(switch.tick(true), [Left(Select), Entered(Engineering)]);
        assert_eq!(switch.tick(true), []);
    }

    #[test]
    fn the_last_mode_asked_for_counts() {
        let mut switch = Switch::new(Select);
        switch.ask(Engineering);
        switch.ask(Paint);
        assert_eq!(switch.tick(true), [Left(Select), Entered(Paint)]);
        switch.ask(Engineering);
        switch.ask(Paint);
        assert_eq!(switch.tick(true), [], "back to the one that's on");
    }

    #[test]
    fn a_move_interrupts_the_mode_and_brings_it_back() {
        let mut switch = Switch::new(Select);
        switch.ask(Engineering);
        switch.tick(true);
        assert_eq!(switch.tick(false), []);
        assert_eq!(switch.tick(false), []);
        assert_eq!(switch.current(), Engineering, "still on, interrupted");
        assert_eq!(switch.tick(true), [Resumed(Engineering)]);
        assert_eq!(switch.tick(true), []);
    }

    #[test]
    fn a_switch_asked_for_during_a_move_waits_for_its_end() {
        let mut switch = Switch::new(Select);
        switch.tick(false);
        switch.ask(Engineering);
        assert_eq!(switch.tick(false), []);
        assert_eq!(switch.current(), Select);
        assert_eq!(
            switch.tick(true),
            [Resumed(Select), Left(Select), Entered(Engineering)]
        );
    }

    #[test]
    fn a_new_editor_starts_over() {
        let mut switch = Switch::new(Select);
        switch.ask(Engineering);
        switch.tick(true);
        switch.ask(Paint);
        switch.tick(false);
        switch.opened();
        assert_eq!(switch.current(), Select);
        // Nothing asked for in the last editor, and no operation of its to come back from.
        assert_eq!(switch.tick(true), []);
        assert_eq!(switch.current(), Select);
    }
}
