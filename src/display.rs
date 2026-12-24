//! The displays that are on.

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{LUID, POINT, RECT};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Display {
    /// What tells it apart from all others, also after the next start of Windows.
    pub id: String,
    /// As in the settings of Windows. If several have the same name, the others have a number.
    pub name: String,
    /// What programs call it, such as `\\.\DISPLAY1`.
    pub device: String,
    pub is_main: bool,
    pub area: Area,
    /// How many pictures it shows in a second.
    pub refresh: f64,
}

/// A part of the desktop in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

impl Area {
    pub fn contains(&self, point: POINT) -> bool {
        let (x, y) = (point.x - self.left, point.y - self.top);
        (0..self.width).contains(&x) && (0..self.height).contains(&y)
    }

    /// The smallest area that has both of them in it.
    pub fn with(&self, other: &Self) -> Self {
        let (left, top) = (self.left.min(other.left), self.top.min(other.top));
        let right = (self.left + self.width).max(other.left + other.width);
        let bottom = (self.top + self.height).max(other.top + other.height);
        Self { left, top, width: right - left, height: bottom - top }
    }

    /// The width and the height, for the graphics card. It cannot work with nothing at all.
    pub fn size(&self) -> [u32; 2] {
        [self.width, self.height].map(|side| side.max(1) as u32)
    }
}

impl From<RECT> for Area {
    fn from(RECT { left, top, right, bottom }: RECT) -> Self {
        Self { left, top, width: right - left, height: bottom - top }
    }
}

impl From<Area> for RECT {
    fn from(Area { left, top, width, height }: Area) -> Self {
        Self { left, top, right: left + width, bottom: top + height }
    }
}

/// All displays, with the main one first and the others from left to right.
pub fn all() -> Vec<Display> {
    let Some((paths, modes)) = configuration() else { return Vec::new() };
    let mut displays: Vec<Display> = Vec::new();
    for path in &paths {
        let (source, target) = (&path.sourceInfo, &path.targetInfo);
        let device: Option<DISPLAYCONFIG_SOURCE_DEVICE_NAME> =
            ask(DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, source.adapterId, source.id);
        let Some(device) = device.map(|answer| text(&answer.viewGdiDeviceName)) else { continue };
        // Displays that show the same picture count as one.
        if displays.iter().any(|display| display.device == device) {
            continue;
        }
        let names: Option<DISPLAYCONFIG_TARGET_DEVICE_NAME> =
            ask(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, target.adapterId, target.id);
        let names = names.unwrap_or_default();
        let or = |text: String, other: &str| if text.is_empty() { other.to_owned() } else { text };
        let short = device.trim_start_matches(r"\\.\").to_owned();
        let Some(mode) = modes.get(unsafe { source.Anonymous.modeInfoIdx } as usize) else { continue };
        let mode = unsafe { mode.Anonymous.sourceMode };
        let rate = target.refreshRate;
        displays.push(Display {
            id: or(text(&names.monitorDevicePath), &device),
            name: or(text(&names.monitorFriendlyDeviceName), &short),
            // The main display is where the desktop starts.
            is_main: (mode.position.x, mode.position.y) == (0, 0),
            area: Area {
                left: mode.position.x,
                top: mode.position.y,
                width: mode.width as i32,
                height: mode.height as i32,
            },
            refresh: if rate.Denominator > 0 { f64::from(rate.Numerator) / f64::from(rate.Denominator) } else { 60.0 },
            device,
        });
    }
    displays.sort_by_key(|display| (!display.is_main, display.area.left, display.area.top));
    number(&mut displays);
    displays
}

/// Gives displays with the same name numbers.
fn number(displays: &mut [Display]) {
    for index in 1..displays.len() {
        let name = displays[index].name.clone();
        let is_free = |name: &str| displays[..index].iter().all(|display| display.name != name);
        let mut names = std::iter::once(name.clone()).chain((2..).map(|number| format!("{name} ({number})")));
        displays[index].name = names.find(|name| is_free(name)).unwrap_or(name);
    }
}

/// Which displays show what.
fn configuration() -> Option<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    let (mut path_count, mut mode_count) = (0, 0);
    unsafe {
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count).ok().ok()?;
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        let (to_paths, to_modes) = (paths.as_mut_ptr(), modes.as_mut_ptr());
        QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut path_count, to_paths, &mut mode_count, to_modes, None)
            .ok()
            .ok()?;
        paths.truncate(path_count as usize);
        modes.truncate(mode_count as usize);
        Some((paths, modes))
    }
}

/// Asks about a display. The answer must be one of the structures that start with a header.
fn ask<T: Default>(question: DISPLAYCONFIG_DEVICE_INFO_TYPE, adapter: LUID, id: u32) -> Option<T> {
    let mut answer = T::default();
    let size = size_of::<T>() as u32;
    let header = (&raw mut answer).cast();
    unsafe {
        *header = DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: question, size, adapterId: adapter, id };
        (DisplayConfigGetDeviceInfo(header) == 0).then_some(answer)
    }
}

/// The text before the first zero.
fn text(wide: &[u16]) -> String {
    let length = wide.iter().position(|unit| *unit == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..length])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_equal_names() {
        let display = |name: &str| Display {
            id: String::new(),
            name: name.to_owned(),
            device: String::new(),
            is_main: false,
            area: Area::default(),
            refresh: 60.0,
        };
        let mut displays = vec![display("A"), display("B"), display("A"), display("A")];
        number(&mut displays);
        assert_eq!(displays.iter().map(|display| &display.name[..]).collect::<Vec<_>>(), ["A", "B", "A (2)", "A (3)"]);
    }

    #[test]
    fn joins_areas() {
        let left = Area { left: -100, top: 10, width: 100, height: 50 };
        let right = Area { left: 0, top: 0, width: 200, height: 100 };
        assert_eq!(left.with(&right), Area { left: -100, top: 0, width: 300, height: 100 });
        assert!(right.contains(POINT { x: 199, y: 0 }) && !right.contains(POINT { x: 200, y: 0 }));
        assert_eq!(Area::from(RECT::from(left)), left);
    }
}
