//! The Windows clipboard: files put on it as Explorer's Copy does (`CF_HDROP`), to paste them into
//! Explorer, Discord or a browser's upload.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows_sys::Win32::Foundation::{GlobalFree, HANDLE};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock,
};

use super::window;

/// The standard clipboard format of a list of files.
const CF_HDROP: u32 = 15;

/// `DROPFILES`: the header of a `CF_HDROP` block, followed by the paths.
#[repr(C)]
struct DropFiles {
    /// Where the paths start, from the block's start.
    files: u32,
    point: [i32; 2],
    non_client: i32,
    /// The paths are UTF-16.
    wide: i32,
}

/// Puts `files` on the clipboard, replacing what was there. They must exist when pasted: the
/// clipboard only holds their paths.
pub fn put_files(files: &[&Path]) -> Result<(), String> {
    // Each path ends with a NUL, the list with another.
    let mut paths: Vec<u16> = Vec::new();
    for file in files {
        paths.extend(file.as_os_str().encode_wide());
        paths.push(0);
    }
    paths.push(0);
    let header = size_of::<DropFiles>();
    let size = header + paths.len() * size_of::<u16>();
    // The clipboard needs an owner window, or emptying it leaves it unable to take data.
    let owner = window::find_game_window().ok_or("the game's window wasn't found")?;

    // SAFETY: plain Win32 calls; the block is written within its size while locked, and either
    // handed to the clipboard (which then owns it) or freed.
    unsafe {
        let block = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, size);
        if block.is_null() {
            return Err("no memory for the clipboard".into());
        }
        let data = GlobalLock(block).cast::<u8>();
        if data.is_null() {
            GlobalFree(block);
            return Err("the clipboard's memory couldn't be locked".into());
        }
        data.cast::<DropFiles>().write_unaligned(DropFiles {
            files: header as u32,
            point: [0, 0],
            non_client: 0,
            wide: 1,
        });
        core::ptr::copy_nonoverlapping(paths.as_ptr(), data.add(header).cast(), paths.len());
        GlobalUnlock(block);

        if OpenClipboard(owner) == 0 {
            GlobalFree(block);
            return Err("the clipboard is in use by another program".into());
        }
        EmptyClipboard();
        let taken = !SetClipboardData(CF_HDROP, block as HANDLE).is_null();
        CloseClipboard();
        if !taken {
            GlobalFree(block);
            return Err("the clipboard refused the file".into());
        }
    }
    Ok(())
}
