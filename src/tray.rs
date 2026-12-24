//! The icon next to the clock. A click opens the settings window, and a right click a menu.

use crate::wish::Wish;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR};

/// What the icon sends to its window.
pub const MESSAGE: u32 = WM_APP;
/// `NIN_KEYSELECT`: the icon was chosen with the keyboard.
const KEY_SELECT: u32 = NIN_SELECT | 1;

pub enum Entry {
    Choice {
        label: String,
        wish: Wish,
        is_checked: bool,
    },
    /// More choices behind one of them.
    More {
        label: String,
        entries: Vec<Entry>,
    },
    Line,
}

/// What somebody does with the icon.
pub enum Touch {
    Click,
    Menu,
}

impl Touch {
    pub fn read(lparam: isize) -> Option<Self> {
        match lparam as u32 & 0xffff {
            NIN_SELECT | KEY_SELECT => Some(Self::Click),
            WM_CONTEXTMENU => Some(Self::Menu),
            _ => None,
        }
    }
}

pub fn show(window: HWND) {
    unsafe {
        let size = [SM_CXSMICON, SM_CYSMICON].map(|side| GetSystemMetrics(side));
        let module = GetModuleHandleW(None).ok().map(Into::into);
        // It is the program's own icon, see build.rs.
        let icon = LoadImageW(module, PCWSTR(1 as _), IMAGE_ICON, size[0], size[1], LR_DEFAULTCOLOR);
        let mut data = data(window);
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = MESSAGE;
        data.hIcon = HICON(icon.unwrap_or_default().0);
        put(&mut data.szTip, "Live wallpapers");
        // Without a taskbar this fails, and once there is one it says so.
        _ = Shell_NotifyIconW(NIM_ADD, &data);
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
    }
}

pub fn hide(window: HWND) {
    _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data(window)) };
}

/// Shows a message for a few seconds.
pub fn say(window: HWND, title: &str, text: &str) {
    let mut data = data(window);
    data.uFlags = NIF_INFO | NIF_SHOWTIP;
    data.dwInfoFlags = NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME;
    put(&mut data.szInfoTitle, title);
    put(&mut data.szInfo, text);
    _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

fn data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: 1, ..Default::default() }
}

/// Copies a text to a place that has a zero at its end.
fn put(to: &mut [u16], text: &str) {
    let last = to.len() - 1;
    for (to, from) in to[..last].iter_mut().zip(text.encode_utf16()) {
        *to = from;
    }
}

/// Shows the menu and waits for what somebody chooses. Messages for windows are handled in the meantime.
pub fn ask(window: HWND, entries: &[Entry]) -> Option<Wish> {
    let mut wishes = Vec::new();
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        fill(menu, entries, &mut wishes);
        _ = SetMenuDefaultItem(menu, 1, 0);
        // Without this the menu stays open when somebody clicks elsewhere.
        _ = SetForegroundWindow(window);
        let mut at = POINT::default();
        _ = GetCursorPos(&mut at);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let chosen = TrackPopupMenu(menu, flags, at.x, at.y, None, window, None);
        // This takes the other menus in it along.
        _ = DestroyMenu(menu);
        wishes.into_iter().nth((chosen.0 as usize).checked_sub(1)?).cloned()
    }
}

/// Adds entries, whose numbers start with 1.
unsafe fn fill<'a>(menu: HMENU, entries: &'a [Entry], wishes: &mut Vec<&'a Wish>) {
    // A single one would underline the next letter.
    let text = |label: &str| HSTRING::from(label.replace('&', "&&"));
    for entry in entries {
        unsafe {
            _ = match entry {
                Entry::Line => AppendMenuW(menu, MF_SEPARATOR, 0, None),
                Entry::Choice { label, wish, is_checked } => {
                    wishes.push(wish);
                    let flags = if *is_checked { MF_STRING | MF_CHECKED } else { MF_STRING };
                    AppendMenuW(menu, flags, wishes.len(), &text(label))
                }
                Entry::More { label, entries } => {
                    let Ok(more) = CreatePopupMenu() else { continue };
                    fill(more, entries, wishes);
                    AppendMenuW(menu, MF_POPUP, more.0 as usize, &text(label))
                }
            };
        }
    }
}
