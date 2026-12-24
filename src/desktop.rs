//! Where the desktop has room for wallpapers: behind the icons, but in front of the picture of Windows.
//!
//! The desktop is a window called Progman with the icons in it. A message that nobody has documented, but that many
//! programs rely on, makes it prepare for a change of the picture. From then on there is a window behind the icons
//! that others can put their own windows into. In newer versions of Windows it is inside Progman, right behind the
//! icons, and in older ones it is a separate window behind the one that has the icons.

use crate::display::Area;
use std::cell::Cell;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::MapWindowPoints;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

/// Asks the desktop to make room.
const MAKE_ROOM: u32 = 0x052c;
const ICONS: PCWSTR = w!("SHELLDLL_DefView");
const WORKER: PCWSTR = w!("WorkerW");

/// The window that wallpapers go into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Desktop {
    parent: HWND,
}

impl Desktop {
    /// Finds the place, and waits for a moment if it has to be made first.
    pub fn find() -> Option<Self> {
        let end = Instant::now() + Duration::from_secs(3);
        loop {
            let progman = unsafe { FindWindowW(w!("Progman"), None) }.ok();
            if let Some(parent) = progman.and_then(room) {
                return Some(Self { parent });
            }
            if let Some(progman) = progman {
                let (wait, mut answer) = (1000, 0);
                unsafe {
                    SendMessageTimeoutW(
                        progman,
                        MAKE_ROOM,
                        WPARAM(0xd),
                        LPARAM(1),
                        SMTO_ABORTIFHUNG,
                        wait,
                        Some(&mut answer),
                    );
                }
                if let Some(parent) = room(progman) {
                    return Some(Self { parent });
                }
            }
            if Instant::now() > end {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn window(&self) -> HWND {
        self.parent
    }

    /// Whether the place is still there. It goes away when the Explorer does.
    pub fn exists(&self) -> bool {
        unsafe { IsWindow(Some(self.parent)) }.as_bool()
    }

    /// Where a part of the screen is inside of the window.
    pub fn local(&self, area: Area) -> Area {
        let mut corner = [POINT { x: area.left, y: area.top }];
        unsafe { MapWindowPoints(None, Some(self.parent), &mut corner) };
        Area { left: corner[0].x, top: corner[0].y, ..area }
    }
}

/// The window behind the icons, if there is one already.
fn room(progman: HWND) -> Option<HWND> {
    let child = |parent: HWND, class: PCWSTR| unsafe { FindWindowExW(Some(parent), None, class, None) }.ok();
    if child(progman, ICONS).is_some()
        && let Some(worker) = child(progman, WORKER)
    {
        return Some(worker);
    }
    // The older way: the window that has the icons, and the next one behind it.
    let found = Cell::new(None);
    unsafe extern "system" fn visit(window: HWND, found: LPARAM) -> windows::core::BOOL {
        let found = unsafe { &*(found.0 as *const Cell<Option<HWND>>) };
        if unsafe { FindWindowExW(Some(window), None, ICONS, None) }.is_ok() {
            found.set(unsafe { FindWindowExW(None, Some(window), WORKER, None) }.ok());
        }
        found.get().is_none().into()
    }
    _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw const found as isize)) };
    found.get()
}

/// The window that has the icons in it.
pub fn icons() -> Option<HWND> {
    let list = |parent: HWND| unsafe {
        let view = FindWindowExW(Some(parent), None, ICONS, None).ok()?;
        FindWindowExW(Some(view), None, w!("SysListView32"), None).ok()
    };
    let progman = unsafe { FindWindowW(w!("Progman"), None) }.ok();
    progman.and_then(list).or_else(|| {
        // The older way has them in one of several windows like this.
        let mut last = None;
        loop {
            last = Some(unsafe { FindWindowExW(None, last, WORKER, None) }.ok()?);
            if let Some(icons) = last.and_then(list) {
                return Some(icons);
            }
        }
    })
}

/// Whether a window belongs to the desktop, so that a click on it is meant for the wallpaper.
pub fn is_desktop(window: HWND) -> bool {
    let root = unsafe { GetAncestor(window, GA_ROOT) };
    let mut name = [0; 16];
    let length = unsafe { GetClassNameW(root, &mut name) }.max(0) as usize;
    let name = String::from_utf16_lossy(&name[..length]);
    name == "Progman" || (name == "WorkerW" && unsafe { FindWindowExW(Some(root), None, ICONS, None) }.is_ok())
}
