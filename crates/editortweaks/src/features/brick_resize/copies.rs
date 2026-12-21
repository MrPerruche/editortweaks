//! Making copies of bricks, for Bridge and Copy/Array (`docs/fast-edit-mode.md`): as coop receives
//! bricks, the bricks to copy are saved once as a vehicle of their own, then loaded back once per
//! copy, added to the vehicle, then each new brick resized and placed where it was asked, all one
//! editor operation (one undo step; in a coop session, sent as any new bricks). With mirror mode on,
//! each new brick gets a counterpart at its mirror image (unless that's where a brick made or
//! copied already is: on the mirror plane, or a group copied with both sides), which the game
//! pairs with it.
//!
//! A load puts each new brick where its source was, so the new bricks are told apart by their
//! places: each goes to the source at the same place and rotation (sources at the very same place
//! are alike there, so either fits).

use std::collections::HashSet;

use brickrust::ue::coreuobject::UObjectBase;

use super::Game;
use super::geometry::{Frame, Vec3};
use crate::features::precise_moves;
use crate::game::brick_editor;
use crate::game::weak_object::WeakObject;
use crate::math::{self, Quat};
use crate::prelude::*;

/// A brick to copy.
#[derive(Clone)]
pub struct Source {
    pub object: WeakObject,
    /// Where it is (its spawn place, in the vehicle).
    pub frame: Frame,
    /// The middle of its box in its own space, and half its size.
    pub middle: Vec3,
    pub half: Vec3,
    /// Its `BrickSize`, if it's scalable: its box scales with it.
    pub size: Option<Vec3>,
}

/// Where a copy of a source goes.
#[derive(Clone, Copy, Debug)]
pub struct Target {
    /// Where its box's middle goes (in the vehicle).
    pub middle: Vec3,
    pub rotation: Quat,
    /// The size it's asked for (scalable sources only; `None` keeps the source's).
    pub size: Option<Vec3>,
}

/// Copies to make: of `sources`, each entry of `copies` one copy of all of them (a target per
/// source, in their order).
pub struct Batch {
    pub sources: Vec<Source>,
    pub copies: Vec<Vec<Target>>,
    /// What for, in the log ("bridge", "array").
    pub what: &'static str,
}

/// How far apart (cm) a new brick's mirror image must be from every brick made or copied for mirror
/// mode to make it.
const MIRROR_APART_CM: f64 = 1.0;

/// Makes `batch`'s copies (see the module's doc): the new bricks, mirrored counterparts last, or
/// `None` if nothing was made (logged).
///
/// # Safety
/// `editor` must be the live editor ticking. Game thread only, holding no lock of this feature:
/// the load tells the editor and other features about the new bricks.
pub unsafe fn make(
    game: &Game,
    editor: *mut UObjectBase,
    batch: &Batch,
) -> Option<Vec<WeakObject>> {
    let Some(archive) = &game.archive else {
        log!(
            "can't make the {}: the game's vehicle archive wasn't found",
            batch.what
        );
        return None;
    };
    let sources: Vec<*mut UObjectBase> = batch
        .sources
        .iter()
        .map(|source| source.object.get_live())
        .collect::<Option<_>>()?;
    if sources.is_empty() || batch.copies.is_empty() {
        return None;
    }
    // SAFETY: per the contract; the sources are live bricks of the editor's vehicle, and every
    // object the editor lists is live until the operation ends.
    unsafe {
        let component = game.bricks.interface(editor);
        if component.is_null() {
            return None;
        }
        let saved = match archive.save(component, &sources) {
            Ok(saved) => saved,
            Err(reason) => {
                log!("can't make the {}: {reason}", batch.what);
                return None;
            }
        };
        let mut before: HashSet<*mut UObjectBase> =
            game.bricks.editor_objects(editor).iter().copied().collect();
        if !game.spawn.known() {
            game.spawn.learn(before.iter().copied());
        }
        let mut made: Vec<*mut UObjectBase> = Vec::new();
        let mut outcome = Ok(());
        game.editor.operation(editor, super::CHANGED, || {
            outcome = (|| {
                // Where every brick made or copied is, for mirror mode.
                let mut places: Vec<Vec3> = batch
                    .sources
                    .iter()
                    .map(|source| source.frame.origin)
                    .collect();
                let mut placed = Vec::new();
                for targets in &batch.copies {
                    archive.load(component, &saved, true, true)?;
                    let new = new_objects(game, editor, &mut before);
                    if new.len() != sources.len() {
                        return Err(format!(
                            "{} new objects instead of {}",
                            new.len(),
                            sources.len()
                        ));
                    }
                    for (object, index) in matched(game, &new, &batch.sources) {
                        let (Some(source), Some(target)) =
                            (batch.sources.get(index), targets.get(index))
                        else {
                            continue;
                        };
                        let (location, rotation) = place(game, object, source, target)?;
                        places.push(math::widen(location));
                        placed.push((object, location, rotation));
                        made.push(object);
                    }
                }
                if let Some(mirror) = &game.mirror
                    && let Some(axis) = mirror.axis()
                {
                    for (object, location, rotation) in placed {
                        let (mirrored, turned) =
                            precise_moves::mirrored(mirror, object, location, rotation, axis);
                        let at = math::widen(mirrored);
                        let taken = places
                            .iter()
                            .any(|&place| math::length(math::sub(place, at)) <= MIRROR_APART_CM);
                        if taken {
                            continue;
                        }
                        let saved = archive.save(component, &[object])?;
                        archive.load(component, &saved, true, true)?;
                        let new = new_objects(game, editor, &mut before);
                        let &[counterpart] = new.as_slice() else {
                            return Err(format!("{} mirrored objects instead of 1", new.len()));
                        };
                        if game.sizes.is_scalable(counterpart) {
                            let kept = game.sizes.size(object);
                            let size = game
                                .mirrored_sizes
                                .as_ref()
                                .and_then(|sizes| sizes.of_counterpart(counterpart, kept))
                                .unwrap_or(kept);
                            game.sizes.resize(counterpart, size, false);
                        }
                        game.spawn.set(counterpart, mirrored, turned);
                        places.push(at);
                        made.push(counterpart);
                    }
                }
                Ok(())
            })();
            // A load leaves the operation marked unmodified (as from undo): it changed things,
            // even if something went wrong after (the new bricks are undone with the rest).
            game.editor
                .clear_open_bits(editor, brick_editor::UNMODIFIED);
        });
        if let Err(reason) = outcome {
            log!("can't make the {}: {reason}", batch.what);
            if made.is_empty() {
                return None;
            }
        }
        Some(
            made.into_iter()
                .map(|object| WeakObject::new(object))
                .collect(),
        )
    }
}

/// The editor's objects not in `before`, added to it.
///
/// # Safety
/// `editor` must be the live editor. Game thread only.
unsafe fn new_objects(
    game: &Game,
    editor: *mut UObjectBase,
    before: &mut HashSet<*mut UObjectBase>,
) -> Vec<*mut UObjectBase> {
    // SAFETY: per the contract.
    let objects = unsafe { game.bricks.editor_objects(editor) };
    let new: Vec<_> = objects
        .iter()
        .copied()
        .filter(|object| !object.is_null() && !before.contains(object))
        .collect();
    before.extend(new.iter().copied());
    new
}

/// Each of `new` (just loaded, where their sources are) with the index of its source: the nearest
/// in place and rotation not taken yet.
///
/// # Safety
/// `new` must be live editor objects. Game thread only.
unsafe fn matched(
    game: &Game,
    new: &[*mut UObjectBase],
    sources: &[Source],
) -> Vec<(*mut UObjectBase, usize)> {
    let mut taken = vec![false; sources.len()];
    let mut pairs = Vec::with_capacity(new.len());
    for (order, &object) in new.iter().enumerate() {
        // SAFETY: per the contract.
        let frame = unsafe { game.spawn.read(object) }
            .map(|(location, rotation)| Frame::of_place(location, rotation));
        let nearest = (0..sources.len())
            .filter(|&index| !taken[index])
            .min_by(|&a, &b| {
                let apart = |index: usize| match &frame {
                    Some(frame) => {
                        let source = &sources[index].frame;
                        math::length(math::sub(source.origin, frame.origin))
                            + source.rotation.distance(frame.rotation)
                    }
                    // No place to tell by: by order.
                    None => (index as f64 - order as f64).abs(),
                };
                apart(a).total_cmp(&apart(b))
            });
        if let Some(index) = nearest {
            taken[index] = true;
            pairs.push((object, index));
        }
    }
    pairs
}

/// Resizes and places `object`, a new copy of `source`, at `target`: where it went (location,
/// rotation as the editor places it).
///
/// # Safety
/// `object` must be a live brick of the editor's. Game thread only, in an editor operation.
unsafe fn place(
    game: &Game,
    object: *mut UObjectBase,
    source: &Source,
    target: &Target,
) -> Result<([f32; 3], [f32; 3]), String> {
    // SAFETY: per the contract.
    unsafe {
        let mut middle = source.middle;
        if let (Some(size), Some(source_size)) = (target.size, source.size)
            && game.sizes.is_scalable(object)
        {
            let kept = game
                .sizes
                .resize(object, math::narrow(size), false)
                .map_or(size, math::widen);
            // Its box's middle scales with its size, from the source's.
            middle = core::array::from_fn(|axis| {
                if source_size[axis] != 0.0 {
                    middle[axis] * kept[axis] / source_size[axis]
                } else {
                    middle[axis]
                }
            });
        }
        let location = math::sub(target.middle, target.rotation.rotate(middle));
        let rotation = target.rotation.to_rotator();
        let (location, rotation) = (math::narrow(location), math::narrow(rotation));
        if !game.spawn.set(object, location, rotation) {
            return Err("bricks' places weren't found".into());
        }
        Ok((location, rotation))
    }
}
