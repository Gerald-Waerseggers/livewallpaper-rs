//! Gives Windows pictures of the wallpaper, for its lock screen and for the times when this program does not run.

use crate::Result;
use std::path::{Path, PathBuf};
use windows::Storage::StorageFile;
use windows::System::UserProfile::LockScreen;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETDESKWALLPAPER, SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SystemParametersInfoW,
};
use windows::core::HSTRING;

/// The picture that Windows has behind the icons.
pub fn on_desktop() -> Option<PathBuf> {
    let mut path = [0_u16; 1024];
    let to = Some(path.as_mut_ptr().cast());
    unsafe { SystemParametersInfoW(SPI_GETDESKWALLPAPER, path.len() as u32, to, Default::default()) }.ok()?;
    let length = path.iter().position(|&unit| unit == 0)?;
    Some(PathBuf::from(String::from_utf16_lossy(&path[..length]))).filter(|path| path.is_file())
}

pub fn show_on_desktop(picture: &Path) -> Result<()> {
    let path = HSTRING::from(picture);
    let set = unsafe {
        SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, Some(path.as_ptr() as _), SPIF_UPDATEINIFILE | SPIF_SENDCHANGE)
    };
    set.map_err(|error| format!("Windows does not take the picture for the desktop: {error}"))
}

/// The picture that is on the lock screen.
pub fn on_lock_screen() -> Option<PathBuf> {
    let address = with_windows(|| LockScreen::OriginalImageFile()?.AbsoluteUri()).ok()?.to_string();
    crate::show::web::path_of(&address).filter(|path| path.is_file())
}

pub fn show_on_lock_screen(picture: &Path) -> Result<()> {
    let path = HSTRING::from(picture);
    let set = with_windows(move || {
        let file = StorageFile::GetFileFromPathAsync(&path)?.join()?;
        LockScreen::SetImageFileAsync(&file)?.join()
    });
    set.map_err(|error| format!("Windows does not take the picture for the lock screen: {error}"))
}

/// These parts of Windows want to be waited for on a thread without windows.
fn with_windows<T: Send + 'static>(
    work: impl FnOnce() -> windows::core::Result<T> + Send + 'static,
) -> windows::core::Result<T> {
    let work = move || unsafe {
        _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let result = work();
        CoUninitialize();
        result
    };
    std::thread::spawn(work).join().unwrap_or_else(|_| Err(windows::core::Error::empty()))
}

/// A file for the next picture. Its name is a new one each time, because Windows would show the old picture otherwise.
/// The ones before are deleted.
pub fn next_file(folder: &Path) -> Result<PathBuf> {
    let make = || {
        std::fs::create_dir_all(folder)?;
        for file in std::fs::read_dir(folder)?.flatten() {
            let name = file.file_name();
            if name.to_str().is_some_and(|name| name.starts_with("wallpaper-") && name.ends_with(".jpg")) {
                _ = std::fs::remove_file(file.path());
            }
        }
        Ok::<_, std::io::Error>(())
    };
    make().map_err(|error| format!("Could not write to {}: {error}", folder.display()))?;
    let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    Ok(folder.join(format!("wallpaper-{}.jpg", time.as_millis())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_one_picture() {
        let folder = std::env::temp_dir().join(format!("livewallpaper-rs-backdrop-{}", std::process::id()));
        let first = next_file(&folder).unwrap();
        std::fs::write(&first, "picture").unwrap();
        std::fs::write(folder.join("other.jpg"), "something else").unwrap();
        let second = next_file(&folder).unwrap();
        assert!(!first.exists() && second.starts_with(&folder) && folder.join("other.jpg").exists());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn knows_what_windows_shows() {
        // There need not be a picture, but if there is one, it is a file.
        assert!(on_desktop().is_none_or(|path| path.is_absolute()));
        assert!(on_lock_screen().is_none_or(|path| path.is_absolute()));
    }
}
