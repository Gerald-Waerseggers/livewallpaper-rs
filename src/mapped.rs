//! A file as a piece of memory: Windows reads only the parts that are looked at, and can let go of them again.

use crate::Result;
use std::ffi::c_void;
use std::fs::File;
use std::ops::{Deref, Range};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{CloseHandle, E_NOTIMPL, HANDLE, S_FALSE, S_OK, STG_E_ACCESSDENIED};
use windows::Win32::System::Com::{
    ISequentialStream_Impl, IStream, IStream_Impl, LOCKTYPE, STATFLAG, STATSTG, STGC, STGTY_STREAM, STREAM_SEEK,
    STREAM_SEEK_CUR, STREAM_SEEK_END,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READONLY, UnmapViewOfFile,
};
use windows::core::{HRESULT, PCWSTR, Ref, implement};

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

impl AsRef<[u8]> for Mapped {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

/// A whole file or a part of one, such as a file in a package.
#[derive(Clone)]
pub struct Contents {
    file: Arc<dyn AsRef<[u8]> + Send + Sync>,
    place: Range<usize>,
}

impl Contents {
    pub fn part(file: &Arc<Mapped>, place: Range<usize>) -> Self {
        Self { file: file.clone(), place }
    }

    /// The form in which Windows wants to read files that are not files of their own.
    pub fn stream(&self) -> IStream {
        Stream { contents: self.clone(), position: Mutex::new(0) }.into()
    }
}

impl From<Mapped> for Contents {
    fn from(file: Mapped) -> Self {
        Self { place: 0..file.len(), file: Arc::new(file) }
    }
}

/// Something that had to be unpacked.
impl From<Vec<u8>> for Contents {
    fn from(data: Vec<u8>) -> Self {
        Self { place: 0..data.len(), file: Arc::new(data) }
    }
}

impl Deref for Contents {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &(*self.file).as_ref()[self.place.clone()]
    }
}

#[implement(IStream)]
struct Stream {
    contents: Contents,
    position: Mutex<usize>,
}

impl ISequentialStream_Impl for Stream_Impl {
    fn Read(&self, target: *mut c_void, wanted: u32, read: *mut u32) -> HRESULT {
        let mut position = self.position.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let rest = self.contents.get(*position..).unwrap_or_default();
        let count = rest.len().min(wanted as usize);
        unsafe {
            std::ptr::copy_nonoverlapping(rest.as_ptr(), target.cast(), count);
            if !read.is_null() {
                *read = count as u32;
            }
        }
        *position += count;
        if count < wanted as usize { S_FALSE } else { S_OK }
    }

    fn Write(&self, _: *const c_void, _: u32, _: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

impl IStream_Impl for Stream_Impl {
    fn Seek(&self, distance: i64, from: STREAM_SEEK, reached: *mut u64) -> windows::core::Result<()> {
        let mut position = self.position.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let start = match from {
            STREAM_SEEK_CUR => *position,
            STREAM_SEEK_END => self.contents.len(),
            _ => 0,
        };
        *position = (start as i64).saturating_add(distance).clamp(0, self.contents.len() as i64) as usize;
        if !reached.is_null() {
            unsafe { *reached = *position as u64 };
        }
        Ok(())
    }

    fn Stat(&self, about: *mut STATSTG, _: &STATFLAG) -> windows::core::Result<()> {
        let size = self.contents.len() as u64;
        unsafe { about.write(STATSTG { r#type: STGTY_STREAM.0 as u32, cbSize: size, ..Default::default() }) };
        Ok(())
    }

    fn SetSize(&self, _: u64) -> windows::core::Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }

    fn CopyTo(&self, _: Ref<IStream>, _: u64, _: *mut u64, _: *mut u64) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Commit(&self, _: &STGC) -> windows::core::Result<()> {
        Ok(())
    }

    fn Revert(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Clone(&self) -> windows::core::Result<IStream> {
        Ok(self.contents.stream())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gives_parts_to_windows() {
        let file = Arc::new(Mapped::open(&Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap());
        let part = Contents::part(&file, 1..8);
        assert_eq!(&*part, b"package");
        let stream = part.stream();
        let (mut data, mut read) = ([0; 5], 0);
        unsafe {
            stream.Seek(-4, STREAM_SEEK_END, None).unwrap();
            assert_eq!(stream.Read(data.as_mut_ptr().cast(), 5, Some(&mut read)), S_FALSE);
            assert_eq!((&data[..read as usize], read), (&b"kage"[..], 4));
            let mut position = 0;
            stream.Seek(100, STREAM_SEEK_CUR, Some(&mut position)).unwrap();
            assert_eq!(position, 7);
        }
    }
}
