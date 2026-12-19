//! A folder's vehicles picked at once where the menu picks a list of vehicles (the server's
//! vehicle whitelist): the buttons Select all and Unselect all for the selected folder (`buttons`), next
//! to the game's own for the selected vehicle and the whole list. Only in Subscriptions: the game
//! doesn't offer local vehicles there. The game's limit (50 vehicles) holds.

use std::collections::HashSet;
use std::sync::OnceLock;

use brickrust::ue::coreuobject::UObjectBase;
use vehicle_folders::{Category, FolderPath, to_add};

use super::{ITEMS, subscribed, with_state};
use crate::game::ugc_item::Rows;
use crate::game::ugc_picker::{Picked, Picker};
use crate::prelude::*;

static PICKER: OnceLock<Picker> = OnceLock::new();

/// Any sort lists every vehicle: by title, as the game adds none in an order of its own.
const SORT_BY_TITLE: u8 = 0;

/// Finds what picking takes (after engine init).
pub fn start() -> Result<(), String> {
    let _ = PICKER.set(Picker::find()?);
    Ok(())
}

/// Whether `browser` is where vehicles are managed (the menus spawning and opening them), not one
/// to import, save or pick a vehicle. Also if that can't be told (logged at start).
///
/// # Safety
/// `browser` must be the live browser. Game thread only.
pub unsafe fn manages_vehicles(browser: *const UObjectBase) -> bool {
    PICKER
        .get()
        // SAFETY: per the contract.
        .is_none_or(|picker| unsafe { picker.manages_vehicles(browser) })
}

/// What can be done with a folder's vehicles.
#[derive(Clone, Copy, Default)]
pub struct Offer {
    /// Some aren't picked yet, and there's room.
    pub add: bool,
    /// Some are picked.
    pub clear: bool,
}

/// The picker open in the browser, the vehicles picked in it, and a folder's.
struct Open {
    picker: &'static Picker,
    rows: &'static Rows,
    picked: Picked,
    picked_ids: Vec<u64>,
    /// The folder's vehicles (its subfolders' too): their ids and kept rows (`subscribed`).
    folder_ids: Vec<u64>,
    folder_rows: Vec<*const u8>,
}

impl Open {
    /// `None` if the browser doesn't pick a list of vehicles, or doesn't show Subscriptions.
    ///
    /// # Safety
    /// `browser` must be the live browser, and the result used before the game runs again. Game
    /// thread only.
    unsafe fn read(browser: *mut UObjectBase, folder: &FolderPath) -> Option<Self> {
        let picker = PICKER.get()?;
        let rows = &ITEMS.get()?.rows;
        if with_state(|state| state.shown) != Category::Subscribed {
            return None;
        }
        // SAFETY: per the contract; the rows picked are the game's live ones.
        let (picked, picked_ids) = unsafe {
            let picked = picker.picked(browser)?;
            let ids = picked
                .rows(rows)
                .into_iter()
                // One without an id (a local vehicle) still takes a place: 0 is no item's id.
                .map(|row| subscribed::workshop_id(row).unwrap_or(0))
                .collect();
            (picked, ids)
        };
        let listed = subscribed::subscribed(SORT_BY_TITLE).ok()?.listed;
        let (folder_ids, folder_rows) = with_state(|state| {
            listed
                .into_iter()
                .filter(|(id, _)| state.tree().is_in(&id.to_string(), folder))
                .unzip()
        });
        Some(Self {
            picker,
            rows,
            picked,
            picked_ids,
            folder_ids,
            folder_rows,
        })
    }

    /// The folder's vehicles to add.
    fn missing(&self) -> Vec<*const u8> {
        to_add(&self.folder_ids, &self.picked_ids, self.picked.limit)
            .into_iter()
            .map(|index| self.folder_rows[index])
            .collect()
    }
}

/// What can be done with `folder`'s vehicles in `browser`: nothing unless it picks a list.
///
/// # Safety
/// `browser` must be the live browser. Game thread only.
pub unsafe fn offer(browser: *mut UObjectBase, folder: &FolderPath) -> Offer {
    // SAFETY: per the contract.
    let Some(open) = (unsafe { Open::read(browser, folder) }) else {
        return Offer::default();
    };
    Offer {
        add: !open.missing().is_empty(),
        clear: open
            .folder_ids
            .iter()
            .any(|id| open.picked_ids.contains(id)),
    }
}

/// Picks `folder`'s vehicles, as many as the limit leaves room for.
///
/// # Safety
/// As for [`offer`].
pub unsafe fn select_all(browser: *mut UObjectBase, folder: &FolderPath) {
    // SAFETY: per the contract; the rows added are kept for the session, and nothing of the
    // game runs between reading the picked vehicles and changing them.
    let (result, added, total) = unsafe {
        let Some(open) = Open::read(browser, folder) else {
            return;
        };
        let missing = open.missing();
        let total = open.folder_ids.len();
        (
            open.picker.add(open.picked, open.rows, &missing),
            missing.len(),
            total,
        )
    };
    match result {
        Ok(()) => log!("vehicle folders: picked {added} of {total} vehicles in '{folder}'"),
        Err(reason) => log!("vehicle folders: '{folder}' not picked: {reason}"),
    }
}

/// Unpicks `folder`'s vehicles.
///
/// # Safety
/// As for [`offer`].
pub unsafe fn unselect_all(browser: *mut UObjectBase, folder: &FolderPath) {
    // SAFETY: as in `select_all`; the rows asked about are the game's live ones.
    let result = unsafe {
        let Some(open) = Open::read(browser, folder) else {
            return;
        };
        let ids: HashSet<u64> = open.folder_ids.into_iter().collect();
        open.picker.remove(open.picked, open.rows, |row| {
            subscribed::workshop_id(row).is_some_and(|id| ids.contains(&id))
        })
    };
    match result {
        Ok(()) => log!("vehicle folders: unpicked the vehicles in '{folder}'"),
        Err(reason) => log!("vehicle folders: '{folder}' not unpicked: {reason}"),
    }
}
