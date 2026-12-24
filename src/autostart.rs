//! Whether the program starts when the user signs in to Windows.

use crate::Result;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::{HSTRING, PCWSTR, w};

/// The programs that Windows starts for this user.
const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
/// Which of them the user switched off in the Task Manager or the settings of Windows.
const APPROVED: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
const NAME: PCWSTR = w!("livewallpaper-rs");

pub fn is_on() -> bool {
    let mut approval = [0u8; 12];
    let mut size = approval.len() as u32;
    unsafe {
        let is_listed = RegGetValueW(HKEY_CURRENT_USER, RUN, NAME, RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS;
        let data = Some(approval.as_mut_ptr().cast());
        _ = RegGetValueW(HKEY_CURRENT_USER, APPROVED, NAME, RRF_RT_REG_BINARY, None, data, Some(&mut size));
        // An odd number means that it is switched off.
        is_listed && approval[0] % 2 == 0
    }
}

/// Has Windows start the program that is next to this one, or not.
pub fn set(on: bool) -> Result<()> {
    let program = std::env::current_exe().map_err(|error| error.to_string())?.with_file_name("livewallpaper-rs.exe");
    let command = HSTRING::from(format!("\"{}\"", program.display()));
    let forget = |list: PCWSTR| match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, list, NAME) } {
        ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
        result => result,
    };
    let done: WIN32_ERROR = if on {
        // With the zero at its end.
        let size = (command.len() as u32 + 1) * 2;
        let data = Some(command.as_ptr().cast());
        let written = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN, NAME, REG_SZ.0, data, size) };
        if written == ERROR_SUCCESS { forget(APPROVED) } else { written }
    } else {
        forget(RUN)
    };
    done.ok().map_err(|error| format!("Could not change what starts with Windows: {error}"))
}
