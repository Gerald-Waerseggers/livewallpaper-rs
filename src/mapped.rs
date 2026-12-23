//! A file as a piece of memory: Windows reads only the parts that are looked at, and can let go of them again.

use crate::Result;
use std::fs::File;
use std::ops::Deref;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READONLY, UnmapViewOfFile,
};
use windows::core::PCWSTR;

pub struct Mapped {
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    size: usize,
}

// The view is read-only and stays where it is until it is dropped.
unsafe impl Send for Mapped {}
unsafe impl Sync for Mapped {}

impl Mapped {
    pub fn open(path: &Path) -> Result<Self> {
        let failed = |error: &dyn std::fmt::Display| format!("{} cannot be read: {error}", path.display());
        let file = File::open(path).map_err(|error| failed(&error))?;
        let size = file.metadata().map_err(|error| failed(&error))?.len() as usize;
        if size == 0 {
            // Windows does not map an empty file.
            return Ok(Self { view: MEMORY_MAPPED_VIEW_ADDRESS::default(), size });
        }
        let mapping =
            unsafe { CreateFileMappingW(HANDLE(file.as_raw_handle()), None, PAGE_READONLY, 0, 0, PCWSTR::null()) }
                .map_err(|error| failed(&error))?;
        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0) };
        let error = windows::core::Error::from_thread();
        // The view keeps the mapping, and the mapping keeps the file.
        let _ = unsafe { CloseHandle(mapping) };
        if view.Value.is_null() {
            return Err(failed(&error));
        }
        Ok(Self { view, size })
    }
}

impl Deref for Mapped {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        if self.view.Value.is_null() {
            return &[];
        }
        unsafe { std::slice::from_raw_parts(self.view.Value.cast(), self.size) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        if !self.view.Value.is_null() {
            let _ = unsafe { UnmapViewOfFile(self.view) };
        }
    }
}
