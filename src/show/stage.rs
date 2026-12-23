//! The windows that a wallpaper is shown in, and how its picture gets there.
//!
//! The picture goes straight from the graphics card to the part of Windows that puts all windows together. It can be
//! in several windows at once, larger or smaller, or turned around, without any more work for the wallpaper.

use crate::Result;
use crate::desktop::{self, Desktop};
use crate::display::Area;
use crate::scene::render::mouse::Pointer;
use std::cell::Cell;
use std::sync::Once;
use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, IUnknown, PCWSTR, w};
use windows_numerics::Matrix3x2;

const CLASS: PCWSTR = w!("livewallpaper-rs.show");

/// Where a wallpaper is shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub kind: SpotKind,
    pub area: Area,
    /// Whether left and right change places.
    pub flipped: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpotKind {
    /// On the desktop, behind the icons.
    Desktop,
    /// In a window like the ones of other programs, with this title. `active` windows take the keyboard.
    Window { title: String, border: bool, active: bool },
    /// In front of everything, as a screen saver.
    Front,
    /// Inside of the window of another program, such as the preview of screen savers.
    Inside(isize),
}

pub struct Stage {
    compositor: IDCompositionDevice,
    panes: Vec<Pane>,
    /// The size of the picture.
    size: [u32; 2],
    /// Whether left and right change places in all windows.
    flipped: Cell<bool>,
}

struct Pane {
    window: HWND,
    spot: Spot,
    /// Windows shows nothing any more as soon as this one is gone.
    _target: IDCompositionTarget,
    visual: IDCompositionVisual,
    /// What the window procedure has to say.
    news: Box<News>,
}

#[derive(Default)]
struct News {
    resized: Cell<bool>,
    closed: Cell<bool>,
}

impl Stage {
    /// Makes the windows without showing them.
    pub fn open(spots: &[Spot], size: [u32; 2]) -> Result<Self> {
        let failed = |error: windows::core::Error| format!("cannot open a window for the wallpaper: {error}");
        let compositor: IDCompositionDevice =
            unsafe { DCompositionCreateDevice2(None::<&IUnknown>) }.map_err(failed)?;
        let desktop = match spots.iter().any(|spot| spot.kind == SpotKind::Desktop) {
            true => Some(Desktop::find().ok_or("the desktop has no room for a wallpaper")?),
            false => None,
        };
        let mut stage = Self { compositor, panes: Vec::new(), size, flipped: Cell::new(false) };
        for spot in spots {
            let news = Box::new(News::default());
            let window = open_window(spot, desktop, &news).map_err(failed)?;
            let result = (|| unsafe {
                let target = stage.compositor.CreateTargetForHwnd(window, true)?;
                let visual = stage.compositor.CreateVisual()?;
                target.SetRoot(&visual)?;
                Ok((target, visual))
            })();
            let (target, visual) = result.inspect_err(|_| _ = unsafe { DestroyWindow(window) }).map_err(failed)?;
            stage.panes.push(Pane { window, spot: spot.clone(), _target: target, visual, news });
        }
        stage.arrange()?;
        Ok(stage)
    }

    pub fn flip(&self, flipped: bool) -> Result<()> {
        if self.flipped.replace(flipped) != flipped { self.arrange() } else { Ok(()) }
    }

    fn is_flipped(&self, pane: &Pane) -> bool {
        pane.spot.flipped != self.flipped.get()
    }

    /// Fits the picture into each of the windows.
    fn arrange(&self) -> Result<()> {
        let arrange = || {
            for pane in &self.panes {
                let [width, height] = pane.size().map(|side| side as f32);
                let [across, down] = [width / self.size[0] as f32, height / self.size[1] as f32];
                let (across, start) = if self.is_flipped(pane) { (-across, width) } else { (across, 0.0) };
                let matrix = Matrix3x2 { M11: across, M12: 0.0, M21: 0.0, M22: down, M31: start, M32: 0.0 };
                unsafe {
                    pane.visual.SetTransform2(&matrix)?;
                    pane.visual.SetBitmapInterpolationMode(DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR)?;
                }
            }
            unsafe { self.compositor.Commit() }
        };
        arrange().map_err(lost)
    }

    /// Shows something in all of the windows, such as a swap chain.
    pub fn set_content(&self, content: Option<&IUnknown>) -> Result<()> {
        let set = || {
            for pane in &self.panes {
                unsafe { pane.visual.SetContent(content)? };
            }
            unsafe { self.compositor.Commit() }
        };
        set().map_err(lost)
    }

    /// Shows what another part of Windows or another program draws, by the handle that it gave.
    pub fn set_surface(&self, handle: HANDLE) -> Result<()> {
        self.set_content(Some(&unsafe { self.compositor.CreateSurfaceFromHandle(handle) }.map_err(lost)?))
    }

    pub fn commit(&self) -> Result<()> {
        unsafe { self.compositor.Commit() }.map_err(lost)
    }

    /// The place in the first window that a web page can draw to.
    pub fn visual(&self) -> &IDCompositionVisual {
        &self.panes[0].visual
    }

    /// The first window.
    pub fn window(&self) -> HWND {
        self.panes[0].window
    }

    /// Shows the windows, now that there is a picture in them.
    pub fn show(&self) {
        for pane in &self.panes {
            let active = matches!(pane.spot.kind, SpotKind::Window { active: true, .. } | SpotKind::Front);
            _ = unsafe { ShowWindow(pane.window, if active { SW_SHOW } else { SW_SHOWNOACTIVATE }) };
        }
    }

    /// Follows changes of the windows. Says whether they are all still there.
    pub fn follow(&self) -> bool {
        if self.panes.iter().any(|pane| pane.news.resized.take()) {
            _ = self.arrange();
        }
        self.panes.iter().all(|pane| !pane.news.closed.get())
    }

    /// Where the mouse is on the wallpaper, and whether it was pressed there.
    pub fn pointer(&self) -> Pointer {
        let mut cursor = POINT::default();
        if unsafe { GetCursorPos(&mut cursor) }.is_err() {
            return Pointer::default();
        }
        let on = |pane: &&Pane| Area::from(pane.rect()).contains(cursor);
        let pane = self.panes.iter().find(on).unwrap_or(&self.panes[0]);
        let mut local = cursor;
        _ = unsafe { ScreenToClient(pane.window, &mut local) };
        let [width, height] = pane.size().map(|side| side as f32);
        let x = (local.x as f32 / width).clamp(0.0, 1.0);
        let x = if self.is_flipped(pane) { 1.0 - x } else { x };
        let down = unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON.0)) } < 0;
        Pointer { place: [x, (local.y as f32 / height).clamp(0.0, 1.0)], pressed: down && self.is_free(cursor) }
    }

    /// Whether nothing is in front of the wallpaper at a place, apart from the icons.
    fn is_free(&self, cursor: POINT) -> bool {
        let window = unsafe { WindowFromPoint(cursor) };
        self.panes.iter().any(|pane| match pane.spot.kind {
            SpotKind::Desktop => desktop::is_desktop(window) && Area::from(pane.rect()).contains(cursor),
            _ => window == pane.window,
        })
    }
}

fn lost(error: windows::core::Error) -> String {
    format!("the wallpaper cannot be shown any more: {error}")
}

impl Drop for Stage {
    fn drop(&mut self) {
        for pane in &self.panes {
            unsafe {
                SetWindowLongPtrW(pane.window, GWLP_USERDATA, 0);
                _ = DestroyWindow(pane.window);
            }
        }
    }
}

impl Pane {
    fn size(&self) -> [u32; 2] {
        let mut rect = RECT::default();
        _ = unsafe { GetClientRect(self.window, &mut rect) };
        Area::from(rect).size()
    }

    fn rect(&self) -> RECT {
        let mut rect = RECT::default();
        _ = unsafe { GetWindowRect(self.window, &mut rect) };
        rect
    }
}

fn open_window(spot: &Spot, desktop: Option<Desktop>, news: &News) -> windows::core::Result<HWND> {
    static REGISTERED: Once = Once::new();
    let instance = unsafe { GetModuleHandleW(None)? }.into();
    REGISTERED.call_once(|| {
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_procedure),
            hInstance: instance,
            lpszClassName: CLASS,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            ..Default::default()
        };
        unsafe { RegisterClassW(&class) };
    });
    let mut area = spot.area;
    let mut title = HSTRING::from("livewallpaper-rs");
    // The window itself has no picture, as everything comes from the graphics card.
    let (mut extended, style, parent) = (WS_EX_NOREDIRECTIONBITMAP, WS_CLIPCHILDREN | WS_CLIPSIBLINGS, None::<HWND>);
    let (style, parent) = match &spot.kind {
        SpotKind::Desktop => {
            extended |= WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_NOPARENTNOTIFY;
            area = desktop.map_or(area, |desktop| desktop.local(area));
            (style | WS_CHILD, desktop.map(|desktop| desktop.window()))
        }
        SpotKind::Inside(window) => (style | WS_CHILD, Some(HWND(*window as _))),
        SpotKind::Front => {
            extended |= WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
            (style | WS_POPUP, parent)
        }
        SpotKind::Window { title: name, border, .. } => {
            title = name.into();
            let style = if *border { style | WS_OVERLAPPEDWINDOW } else { style | WS_POPUP };
            let mut rect = area.into();
            unsafe { AdjustWindowRectEx(&mut rect, style, false, extended)? };
            area = rect.into();
            (style, parent)
        }
    };
    unsafe {
        let Area { left, top, width, height } = area;
        let window = CreateWindowExW(
            extended,
            CLASS,
            &title,
            style,
            left,
            top,
            width,
            height,
            parent,
            None,
            Some(instance),
            Some((&raw const *news).cast()),
        )?;
        if spot.kind == SpotKind::Desktop {
            SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA)?;
            // The wallpaper before this one stays in front until it disappears by itself.
            SetWindowPos(window, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)?;
        }
        Ok(window)
    }
}

unsafe extern "system" fn window_procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if message == WM_NCCREATE {
            let create = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        let news = (GetWindowLongPtrW(window, GWLP_USERDATA) as *const News).as_ref();
        match (message, news) {
            (WM_SIZE, Some(news)) => news.resized.set(true),
            (WM_CLOSE | WM_DESTROY, Some(news)) => news.closed.set(true),
            (WM_MOUSEACTIVATE, _) if GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE.0 != 0 => {
                return LRESULT(MA_NOACTIVATE as isize);
            }
            (WM_ERASEBKGND, _) => return LRESULT(1),
            _ => return DefWindowProcW(window, message, wparam, lparam),
        }
    }
    LRESULT(0)
}
