//! Memory shared with another program of the player's, by name: one makes it, the other opens it.

use core::ffi::c_void;
use core::sync::atomic::AtomicU32;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Memory::{
    FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW,
    UnmapViewOfFile,
};

/// Shared memory another program made, while this is kept.
pub struct SharedMemory {
    mapping: HANDLE,
    view: *mut u8,
    size: usize,
}

impl SharedMemory {
    /// The first `size` bytes of the shared memory called `name`, if it exists and has that many.
    pub fn open(name: &str, size: usize) -> Option<Self> {
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: the name ends with a null; the handle is checked, and closed if mapping it fails
        // (as it does with fewer than `size` bytes).
        unsafe {
            let access = FILE_MAP_READ | FILE_MAP_WRITE;
            let mapping = OpenFileMappingW(access, 0, name.as_ptr());
            if mapping.is_null() {
                return None;
            }
            let view = MapViewOfFile(mapping, access, 0, 0, size)
                .Value
                .cast::<u8>();
            if view.is_null() {
                CloseHandle(mapping);
                return None;
            }
            Some(Self {
                mapping,
                view,
                size,
            })
        }
    }

    /// The number at `offset` (a multiple of 4), which the other program may change at any time.
    pub fn number(&self, offset: usize) -> &AtomicU32 {
        assert!(offset.is_multiple_of(4) && offset + 4 <= self.size);
        // SAFETY: within the view, which is mapped while `self` lives, and aligned (views start at
        // a page); shared memory is only accessed atomically or through `write`.
        unsafe { &*self.view.add(offset).cast::<AtomicU32>() }
    }

    /// Writes `bytes` at `offset`. Whether they fit: else nothing is written.
    pub fn write(&self, offset: usize, bytes: &[u8]) -> bool {
        if bytes.len() > self.size.saturating_sub(offset) {
            return false;
        }
        // SAFETY: within the view, mapped for writing; the other program copes with reading it half
        // written (it checks a number that's odd meanwhile).
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), self.view.add(offset), bytes.len());
        }
        true
    }
}

impl Drop for SharedMemory {
    fn drop(&mut self) {
        let view = MEMORY_MAPPED_VIEW_ADDRESS {
            Value: self.view.cast::<c_void>(),
        };
        // SAFETY: the view and the handle are ours, not used after.
        unsafe {
            UnmapViewOfFile(view);
            CloseHandle(self.mapping);
        }
    }
}
