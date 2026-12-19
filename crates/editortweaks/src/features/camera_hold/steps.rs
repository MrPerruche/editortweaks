//! How many cameras to step for third person, or back from it. No game code.

/// The camera a seat shows (`USeatBrick::ESeatCameraMode`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    ThirdPerson,
    FirstPerson,
    /// A camera brick.
    Brick,
}

/// The steps for the game's `CycleCamera`, from the seat's `view`: to third person, or from it back
/// to the camera before. `last` is the seat's camera brick (the one before third person while in
/// it, 0 for none) and `cameras` the bricks it can use.
///
/// The game numbers a seat's cameras: its camera bricks, third person, then first person if someone
/// sits there, and steps around them. A current brick it can't use any more counts as number -1.
pub fn to_third_person_or_back(view: View, last: u16, cameras: &[u16]) -> i32 {
    let number = |brick: u16| cameras.iter().position(|&camera| camera == brick);
    let third_person = cameras.len() as i32;
    match view {
        View::ThirdPerson => match number(last) {
            Some(brick) => brick as i32 - third_person,
            // First person before, or the brick is gone: the next one is first person, or the first
            // brick if nobody sits there.
            None => 1,
        },
        View::FirstPerson => -1,
        View::Brick => third_person - number(last).map_or(-1, |brick| brick as i32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A seat as the game's `CycleCamera` and `SetCamera` treat it.
    #[derive(Clone, Debug)]
    struct Seat {
        view: View,
        last: u16,
        cameras: Vec<u16>,
        occupied: bool,
    }

    impl Seat {
        fn cycle(&mut self, steps: i32) {
            let bricks = self.cameras.len() as i32;
            let now = match self.view {
                View::ThirdPerson => bricks,
                View::FirstPerson => bricks + 1,
                View::Brick => self
                    .cameras
                    .iter()
                    .position(|&camera| camera == self.last)
                    .map_or(-1, |at| at as i32),
            };
            let count = bricks + if self.occupied { 2 } else { 1 };
            let mut next = (now + steps) % count;
            if next < 0 {
                next += count;
            }
            if next == bricks {
                // `SetCamera` keeps the brick for third person.
                self.view = View::ThirdPerson;
            } else if next == bricks + 1 {
                (self.view, self.last) = (View::FirstPerson, 0);
            } else {
                (self.view, self.last) = (View::Brick, self.cameras[next as usize]);
            }
        }

        fn hold(&mut self) {
            self.cycle(to_third_person_or_back(self.view, self.last, &self.cameras));
        }

        fn shown(&self) -> (View, u16) {
            let brick = if self.view == View::Brick {
                self.last
            } else {
                0
            };
            (self.view, brick)
        }
    }

    /// Every seat with up to 5 cameras, on each of its views.
    fn seats() -> Vec<Seat> {
        let mut seats = Vec::new();
        for count in 0..=5u16 {
            let cameras: Vec<u16> = (0..count).map(|index| 40 - index * 7).collect();
            for occupied in [false, true] {
                let seat = |view, last| Seat {
                    view,
                    last,
                    cameras: cameras.clone(),
                    occupied,
                };
                seats.push(seat(View::ThirdPerson, 0));
                if occupied {
                    seats.push(seat(View::FirstPerson, 0));
                }
                for &camera in &cameras {
                    seats.push(seat(View::Brick, camera));
                    seats.push(seat(View::ThirdPerson, camera));
                }
            }
        }
        seats
    }

    #[test]
    fn holding_goes_to_third_person_then_back() {
        for start in seats().iter().filter(|seat| seat.view != View::ThirdPerson) {
            let mut seat = start.clone();
            for _ in 0..3 {
                seat.hold();
                assert_eq!(seat.view, View::ThirdPerson, "{start:?}");
                seat.hold();
                assert_eq!(seat.shown(), start.shown(), "{start:?}");
            }
        }
    }

    #[test]
    fn holding_in_third_person_leaves_it_whenever_there_is_another_camera() {
        for start in seats().iter().filter(|seat| seat.view == View::ThirdPerson) {
            let mut seat = start.clone();
            seat.hold();
            let expected = match (start.last, start.occupied, start.cameras.first()) {
                (0, true, _) => (View::FirstPerson, 0),
                (0, false, Some(&first)) => (View::Brick, first),
                (0, false, None) => (View::ThirdPerson, 0),
                (last, _, _) => (View::Brick, last),
            };
            assert_eq!(seat.shown(), expected, "{start:?}");
        }
    }

    #[test]
    fn a_camera_destroyed_while_in_third_person_gives_first_person() {
        for start in seats() {
            if start.view != View::ThirdPerson || start.last == 0 || !start.occupied {
                continue;
            }
            let mut seat = start.clone();
            seat.cameras.retain(|&camera| camera != start.last);
            seat.hold();
            assert_eq!(seat.shown(), (View::FirstPerson, 0), "{start:?}");
        }
    }

    #[test]
    fn a_camera_destroyed_while_shown_still_gives_third_person() {
        for start in seats().iter().filter(|seat| seat.view == View::Brick) {
            let mut seat = start.clone();
            seat.cameras.retain(|&camera| camera != start.last);
            seat.hold();
            assert_eq!(seat.view, View::ThirdPerson, "{start:?}");
        }
    }
}
