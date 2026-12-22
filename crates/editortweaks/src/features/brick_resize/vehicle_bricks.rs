//! The vehicle's bricks as constraints see them (`fast_geometry::constraint`): where each is, and
//! which one is of some class at some place. All of them, hidden ones too, where they're stored:
//! a move going on doesn't show here.

use std::collections::HashMap;

use brickrust::ue::coreuobject::UObjectBase;
use fast_geometry::constraint::{BrickPlace, Bricks, Point};

use super::constraints::{self, MadePoint};
use super::geometry::Vec3;
use super::{Game, boxed};
use crate::game::reflection;
use crate::game::weak_object::WeakObject;

pub struct VehicleBricks<'a> {
    game: &'a Game,
    editor: *mut UObjectBase,
}

impl<'a> VehicleBricks<'a> {
    /// # Safety
    /// `editor` must be a live editor, and stay so (with its bricks) while this is used. Game thread
    /// only.
    pub unsafe fn new(game: &'a Game, editor: *mut UObjectBase) -> Self {
        Self { game, editor }
    }

    /// The name of the class of `brick`, if it's live.
    pub fn class_of(&self, brick: &WeakObject) -> Option<String> {
        let object = brick.get_live()?;
        // SAFETY: a live object; its class lives as long as it does.
        unsafe {
            Some(reflection::name_text(reflection::struct_name(
                reflection::class_of(object.cast()),
            )))
        }
    }

    /// The point `at` relative to `brick`, if it's live.
    pub fn point_on(&self, brick: &WeakObject, at: Vec3) -> Option<MadePoint> {
        let place = self.place(brick)?;
        Some(Point::relative(at, self.class_of(brick)?, *brick, &place))
    }
}

impl Bricks<WeakObject> for VehicleBricks<'_> {
    fn place(&self, brick: &WeakObject) -> Option<BrickPlace> {
        let object = brick.get_live()?;
        // SAFETY: a live brick, on the game thread (see `new`).
        let (frame, bounds, _) = unsafe { boxed(self.game, object) }?;
        Some(constraints::brick_place(&frame, &bounds))
    }

    fn find(
        &self,
        class: &str,
        fits: &dyn Fn(&BrickPlace) -> bool,
    ) -> Option<(WeakObject, BrickPlace)> {
        // Whether each class met is the one: names are slow to read.
        let mut wanted = HashMap::new();
        // SAFETY: a live editor (see `new`); its objects are live (entries may be null).
        unsafe {
            self.game
                .bricks
                .editor_objects(self.editor)
                .iter()
                .copied()
                .filter(|&object| !object.is_null() && self.game.bricks.is_brick(object))
                .filter(|&object| {
                    let of = reflection::class_of(object.cast());
                    *wanted.entry(of).or_insert_with(|| {
                        reflection::name_text(reflection::struct_name(of)) == class
                    })
                })
                .find_map(|object| {
                    let (frame, bounds, _) = boxed(self.game, object)?;
                    let place = constraints::brick_place(&frame, &bounds);
                    fits(&place).then(|| (WeakObject::new(object), place))
                })
        }
    }
}
