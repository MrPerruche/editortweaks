//! The vehicle browser as a picker for a list of vehicles: what the server's vehicle whitelist
//! (and any other property holding an array of vehicles) opens. The vehicles picked are an array in
//! the popup's parameters (`UUGCBrowserPopupParams`, not reflected), each a whole row
//! (`FUGCFileInfo`); every change is told to who opened it through a delegate, which gets the array.
//!
//! `UUGCBrowserWidget::ClearItems()` (reflected; BRMK 0x3ABA60, game 0xEC6120) touches all of it in
//! a few instructions ([`CLEAR_ITEMS`]): it calls the function getting the parameters (null unless
//! they're of that class), checks that they hold an array, empties it, calls `UpdateButtons()` and
//! executes the delegate. The mode the browser was opened in and the most vehicles it lets pick
//! are read from `UpdateButtons()`' code ([`MODE`], [`LIMIT`]), checked to be the function
//! `ClearItems` calls. [`Picker::add`] and [`Picker::remove`] change the array as
//! `AddOrRemoveSelectedItem(bool bAdd)` (BRMK 0x3A8900, game 0xEC36E0) does, for several vehicles
//! at once: the delegate runs once. Found 2026-12-16; see `docs/re/vehicle-whitelist.md`.

use brickrust::ue::coreuobject::UObjectBase;

use crate::framework::sig::{self, CodeShape, FunctionSig, SigMatch};
use crate::game::reflection;
use crate::game::ugc_browser::ResultArray;
use crate::game::ugc_item::Rows;

/// The start of `UUGCBrowserWidget::ClearItems()`, up to the delegate's call.
const CLEAR_ITEMS: CodeShape = CodeShape {
    name: "UUGCBrowserWidget::ClearItems",
    shape: "48 89 5c 24 10 57 48 83 ec 20 48 8b f9 e8 ?? ?? ?? ?? 48 8b d8 48 85 c0 74 ?? 80 b8 ?? ?? ?? ?? 00 48 89 74 24 30 74 ?? 83 b8 ?? ?? ?? ?? 00 74 ?? 33 d2 48 8d 48 ?? e8 ?? ?? ?? ?? 48 8b cf e8 ?? ?? ?? ?? 83 bb ?? ?? ?? ?? 00 74 16 48 8b 8b ?? ?? ?? ?? 48 85 c9 74 0a 48 8b 01 48 8d 53 ?? ff 50 ??",
};
// Where `CLEAR_ITEMS` holds what's read from it.
/// `call` of the function getting the parameters.
const PARAMS_CALL: usize = 0x0D;
/// Whether the parameters hold an array (`cmp byte [params + x], 0`).
const IS_SET: usize = 0x1C;
/// The array's count (`cmp dword [params + x], 0`).
const COUNT: usize = 0x2A;
/// The array (`lea rcx, [params + x]`, one byte), to empty it.
const ARRAY: usize = 0x36;
/// `call` of `UpdateButtons()`.
const UPDATE_BUTTONS_CALL: usize = 0x3F;
/// The delegate's size (`cmp dword [params + x], 0`: 0 when unbound).
const DELEGATE_SIZE: usize = 0x46;
/// The delegate's instance (`mov rcx, [params + x]`).
const DELEGATE: usize = 0x50;
/// The array again (`lea rdx, [params + x]`, one byte): the delegate's argument.
const ARGUMENT: usize = 0x5F;
/// The instance's `Execute` (`call [vtable + x]`, one byte).
const EXECUTE: usize = 0x62;

/// `UUGCBrowserWidget::UpdateButtons()`, by its start: the browser's mode (`EUGCBrowserMode`)
/// compared with 2, 1 and 3.
const MODE: FunctionSig = FunctionSig {
    name: "UUGCBrowserWidget::UpdateButtons (mode)",
    pattern: "0f b6 8b ?? ?? ?? ?? 80 f9 02 0f 84 ?? ?? ?? ?? 80 f9 01 0f 84 ?? ?? ?? ?? 80 f9 03 75",
};
/// Where [`MODE`]'s match holds the mode's offset in the browser.
const MODE_AT: usize = 3;

/// `UpdateButtons()`, where it hides its Select button: the most vehicles to pick (0: any number)
/// against the array's count.
const LIMIT: FunctionSig = FunctionSig {
    name: "UUGCBrowserWidget::UpdateButtons (limit)",
    pattern: "41 8b 87 ?? ?? ?? ?? 85 c0 74 09 41 39 87 ?? ?? ?? ?? 7d 0c 41 0f b6 d5",
};
/// Where [`LIMIT`]'s match holds the limit's and the count's offsets in the parameters.
const LIMIT_AT: usize = 3;
const LIMIT_COUNT_AT: usize = 14;

/// The parameters are a small object: offsets beyond this are misread code.
const LARGEST_OFFSET: usize = 0x1000;

/// The popup's parameters, or null (`UUGCBrowserWidget`'s getter).
type ParamsFn = unsafe extern "C" fn(browser: *mut UObjectBase) -> *mut u8;
/// The delegate instance's `Execute(const TArray<FUGCFileInfo>&)`.
type ExecuteFn = unsafe extern "C" fn(instance: *mut u8, items: *const ResultArray);

/// Where the picker's parts are (after engine init).
pub struct Picker {
    params: ParamsFn,
    is_set: usize,
    array: usize,
    limit: usize,
    delegate: usize,
    delegate_size: usize,
    /// Byte offset of `Execute` in the delegate instance's virtual table.
    execute: usize,
    /// The mode's offset in the browser, and `EUGCBrowserMode`'s `ArrayProperty`, `Spawn` and
    /// `Open`.
    mode: usize,
    array_mode: u8,
    spawn_mode: u8,
    open_mode: u8,
}

/// The vehicles picked in an open picker, only valid while the game doesn't run.
pub struct Picked {
    params: *mut u8,
    array: *mut ResultArray,
    /// The most vehicles to pick, if there's a limit.
    pub limit: Option<usize>,
}

impl Picker {
    pub fn find() -> Result<Self, String> {
        let class =
            reflection::find_class("UGCBrowserWidget").ok_or("class UGCBrowserWidget not found")?;
        let clear =
            reflection::parameterless_native(reflection::find_function(class, "ClearItems")?)
                .map_err(|reason| format!("ClearItems: {reason}"))?;
        if !CLEAR_ITEMS.matches(clear) {
            return Err(format!("{} isn't as expected", CLEAR_ITEMS.name));
        }
        // SAFETY: every offset lies within the shape matched.
        let wide = |at: usize| unsafe { clear.add(at).cast::<u32>().read_unaligned() } as usize;
        // SAFETY: as above.
        let narrow = |at: usize| usize::from(unsafe { clear.add(at).read() });
        let here = SigMatch {
            address: clear,
            function: clear,
        };
        // SAFETY: both calls lie within the shape matched.
        let (params, update_buttons) = unsafe {
            (
                here.call_target(PARAMS_CALL),
                here.call_target(UPDATE_BUTTONS_CALL),
            )
        };
        let params = params.ok_or("ClearItems gets no parameters")?;
        let update_buttons = update_buttons.ok_or("ClearItems doesn't update the buttons")?;
        let (mode, limit) = (MODE.locate()?, LIMIT.locate()?);
        if mode.function != update_buttons || limit.function != update_buttons {
            return Err("the mode or the limit isn't read in UpdateButtons".into());
        }
        // SAFETY: the offsets lie within the matched patterns.
        let (mode, limit, limit_count) = unsafe {
            let read = |address: *const u8| address.cast::<u32>().read_unaligned() as usize;
            (
                read(mode.address.add(MODE_AT)),
                read(limit.address.add(LIMIT_AT)),
                read(limit.address.add(LIMIT_COUNT_AT)),
            )
        };
        let mode_value = |entry: &str| {
            u8::try_from(reflection::enum_value("EUGCBrowserMode", entry)?)
                .map_err(|_| "EUGCBrowserMode isn't one byte".to_string())
        };
        let array = narrow(ARRAY);
        let found = Self {
            // SAFETY: the function `ClearItems` calls with its browser, using what it returns as
            // the parameters; a function's start (checked by `call_target`).
            params: unsafe { core::mem::transmute::<*const u8, ParamsFn>(params) },
            is_set: wide(IS_SET),
            array,
            limit,
            delegate: wide(DELEGATE),
            delegate_size: wide(DELEGATE_SIZE),
            execute: narrow(EXECUTE),
            mode,
            array_mode: mode_value("EUGCBrowserMode::ArrayProperty")?,
            spawn_mode: mode_value("EUGCBrowserMode::Spawn")?,
            open_mode: mode_value("EUGCBrowserMode::Open")?,
        };
        // One array, read the same way everywhere: a `TArray`'s count is at +8.
        let offsets = [
            found.is_set,
            limit,
            found.delegate,
            found.delegate_size,
            mode,
        ];
        if narrow(ARGUMENT) != array
            || wide(COUNT) != array + core::mem::offset_of!(ResultArray, num)
            || limit_count != wide(COUNT)
            || !found.execute.is_multiple_of(size_of::<usize>())
            || offsets.iter().any(|&offset| offset >= LARGEST_OFFSET)
        {
            return Err("the picked vehicles aren't laid out as expected".into());
        }
        Ok(found)
    }

    /// Whether `browser` was opened to spawn or open vehicles: the only modes where the game has
    /// its buttons managing them (Duplicate, Delete, ...). The others import, save over, upload or
    /// pick one.
    ///
    /// # Safety
    /// `browser` must be a live vehicle browser. Game thread only.
    pub unsafe fn manages_vehicles(&self, browser: *const UObjectBase) -> bool {
        // SAFETY: per the contract; read where the game's own code reads it.
        let mode = unsafe { browser.cast::<u8>().add(self.mode).read() };
        mode == self.spawn_mode || mode == self.open_mode
    }

    /// The vehicles picked in `browser`, if it was opened to pick several.
    ///
    /// # Safety
    /// `browser` must be a live vehicle browser; the result is only valid until the game runs
    /// again. Game thread only.
    pub unsafe fn picked(&self, browser: *mut UObjectBase) -> Option<Picked> {
        // SAFETY: per the contract; the getter gives the browser's live parameters or null, read
        // at the offsets the game's own code reads them at.
        unsafe {
            if browser.cast::<u8>().add(self.mode).read() != self.array_mode {
                return None;
            }
            let params = (self.params)(browser);
            if params.is_null() || params.add(self.is_set).read() == 0 {
                return None;
            }
            let limit = params.add(self.limit).cast::<i32>().read();
            Some(Picked {
                params,
                array: params.add(self.array).cast(),
                limit: usize::try_from(limit).ok().filter(|&limit| limit > 0),
            })
        }
    }

    /// Adds copies of the vehicles `added` to `picked` (as given: no check for the limit, or for
    /// ones already there) and tells who opened the picker.
    ///
    /// # Safety
    /// `picked` must be just read from the open browser, `added` live rows of the game's or ours,
    /// and `rows` their struct. Game thread only.
    pub unsafe fn add(
        &self,
        picked: Picked,
        rows: &Rows,
        added: &[*const u8],
    ) -> Result<(), String> {
        // SAFETY: per the contract.
        unsafe {
            let result = rows.append(picked.array, added);
            self.changed(&picked);
            result
        }
    }

    /// Removes the vehicles `unwanted` says from `picked` and tells who opened the picker.
    ///
    /// # Safety
    /// As for [`Self::add`].
    pub unsafe fn remove(
        &self,
        picked: Picked,
        rows: &Rows,
        unwanted: impl Fn(*const u8) -> bool,
    ) -> Result<(), String> {
        // SAFETY: per the contract.
        unsafe {
            let result = rows.remove(picked.array, unwanted);
            self.changed(&picked);
            result
        }
    }

    /// Executes the delegate of who opened the picker, as `ClearItems` does.
    ///
    /// # Safety
    /// As for [`Self::add`].
    unsafe fn changed(&self, picked: &Picked) {
        // SAFETY: per the contract; the same checks and call as the game's own code.
        unsafe {
            let bound = picked.params.add(self.delegate_size).cast::<i32>().read();
            let instance = picked.params.add(self.delegate).cast::<*mut u8>().read();
            if bound == 0 || instance.is_null() {
                return;
            }
            let vtable = instance.cast::<*const u8>().read();
            let execute = vtable.add(self.execute).cast::<*const u8>().read();
            if sig::is_code(execute) {
                core::mem::transmute::<*const u8, ExecuteFn>(execute)(instance, picked.array);
            }
        }
    }
}

impl Picked {
    /// The rows of the vehicles picked.
    ///
    /// # Safety
    /// `self` must still be valid (see [`Picker::picked`]), and `rows` the rows' struct.
    pub unsafe fn rows(&self, rows: &Rows) -> Vec<*const u8> {
        // SAFETY: per the contract.
        unsafe { (*self.array).rows(rows.size) }
    }
}
