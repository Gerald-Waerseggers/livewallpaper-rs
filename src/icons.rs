//! The icons on the desktop: how well they can be seen, and whether at all.
//!
//! They are in a window of the Explorer. When the Explorer starts anew, so does that window.

use crate::desktop;
use windows::Win32::Foundation::COLORREF;
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, LWA_ALPHA, SW_HIDE, SW_SHOWNA, SetLayeredWindowAttributes, SetWindowLongPtrW,
    ShowWindowAsync, WS_EX_LAYERED,
};

/// Lets go of the icons when it is dropped.
pub struct Icons {
    /// In percent.
    opacity: u8,
    is_hidden: bool,
}

impl Default for Icons {
    fn default() -> Self {
        Self { opacity: 100, is_hidden: false }
    }
}

impl Icons {
    pub fn set_opacity(&mut self, opacity: u8) {
        if std::mem::replace(&mut self.opacity, opacity) != opacity {
            self.fade();
        }
    }

    pub fn is_hidden(&self) -> bool {
        self.is_hidden
    }

    pub fn hide(&mut self, is_hidden: bool) {
        if std::mem::replace(&mut self.is_hidden, is_hidden) != is_hidden
            && let Some(icons) = desktop::icons()
        {
            _ = unsafe { ShowWindowAsync(icons, if is_hidden { SW_HIDE } else { SW_SHOWNA }) };
        }
    }

    /// Does the same to the icons of a new Explorer.
    pub fn repeat(&mut self) {
        if self.opacity < 100 {
            self.fade();
        }
        if std::mem::take(&mut self.is_hidden) {
            self.hide(true);
        }
    }

    fn fade(&self) {
        let Some(icons) = desktop::icons() else { return };
        unsafe {
            let style = GetWindowLongPtrW(icons, GWL_EXSTYLE);
            let layered = WS_EX_LAYERED.0 as isize;
            if self.opacity == 100 {
                SetWindowLongPtrW(icons, GWL_EXSTYLE, style & !layered);
            } else {
                SetWindowLongPtrW(icons, GWL_EXSTYLE, style | layered);
                let alpha = (u32::from(self.opacity) * 255 / 100) as u8;
                _ = SetLayeredWindowAttributes(icons, COLORREF(0), alpha, LWA_ALPHA);
            }
        }
    }
}

impl Drop for Icons {
    fn drop(&mut self) {
        self.set_opacity(100);
        self.hide(false);
    }
}
