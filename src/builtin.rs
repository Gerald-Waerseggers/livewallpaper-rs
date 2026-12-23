//! The settings that every wallpaper has, whatever it is made of: how it lies on the screen, how fast and how loud it
//! plays, and its colors.
//!
//! Their names and numbers are the ones of Wallpaper Engine, so that settings can be taken over from there.

use crate::scene::value::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct Builtin {
    pub fit: Fit,
    /// Whether left and right change places.
    pub flipped: bool,
    pub rate: f32,
    /// From 0 to 1.
    pub volume: f32,
    /// Whether the wallpaper follows the mouse.
    pub parallax: bool,
    /// The color of the bars around a wallpaper that does not fill the screen.
    pub bars: [f32; 3],
    pub colors: Colors,
}

/// Changes to the colors of the finished picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Colors {
    /// Factors for the brightness, the contrast and the saturation, and a part of a turn for the hue.
    pub params: [f32; 4],
    /// The name of a table that turns each color into another one, and how much of that is mixed in.
    pub table: String,
    pub amount: f32,
}

/// Which part of a wallpaper a screen of another shape shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub way: Way,
    /// Which end is shown when something is cut off, or where the wallpaper is between two bars.
    pub position: f32,
    /// The same for both directions, for the last two ways.
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Way {
    /// Fills the screen and cuts off what is left.
    #[default]
    Cover,
    /// Shows everything, with bars where there is nothing.
    Whole,
    /// Fills the screen with everything, also when that changes the shape.
    Stretch,
    /// Each point of the wallpaper is one of the screen.
    Center,
    /// The same with a place and a size that the user chooses.
    Free,
}

impl Default for Builtin {
    fn default() -> Self {
        Self::read(&BTreeMap::new())
    }
}

impl Default for Fit {
    fn default() -> Self {
        Self { way: Way::Cover, position: 0.5, x: 0.5, y: 0.5, zoom: 1.0 }
    }
}

impl Builtin {
    pub fn read(properties: &BTreeMap<String, Value>) -> Self {
        let number = |name: &str, default: f32| {
            properties.get(name).filter(|value| !value.is_none()).map_or(default, Value::as_f32)
        };
        let part = |name: &str, default: f32| number(name, default) / 100.0;
        let switch = |name: &str, default: bool| properties.get(name).map_or(default, Value::as_bool);
        let curve = |name: &str, power: f32| (number(name, 50.0).max(0.0) / 50.0).powf(power);
        let way = match number("alignment", 0.0) as i32 {
            1 => Way::Whole,
            2 => Way::Stretch,
            3 => Way::Center,
            4 => Way::Free,
            _ => Way::Cover,
        };
        let changed = switch("wec_e", false);
        let hue = part("wec_hue", 50.0) - 0.5;
        let params = [curve("wec_brs", 2.0), curve("wec_con", 0.5), curve("wec_sa", 0.5), hue];
        Self {
            fit: Fit {
                way,
                position: part("alignmentposition", 50.0),
                x: part("alignmentx", 50.0),
                y: part("alignmenty", 50.0),
                zoom: part("alignmentz", 100.0),
            },
            flipped: switch("alignmentfliph", false),
            rate: part("rate", 100.0).max(0.0),
            volume: part("volume", 50.0).clamp(0.0, 1.0),
            parallax: switch("cameraparallax", true),
            bars: properties.get("schemecolor").map_or([0.0; 3], Value::as_floats),
            colors: Colors {
                params: if changed { params } else { Colors::default().params },
                table: match properties.get("wcc_v") {
                    Some(Value::Text(name)) if part("wcc_amt", 100.0) > 0.0 => name.clone(),
                    _ => String::new(),
                },
                amount: part("wcc_amt", 100.0),
            },
        }
    }
}

impl Default for Colors {
    fn default() -> Self {
        Self { params: [1.0, 1.0, 1.0, 0.0], table: String::new(), amount: 1.0 }
    }
}

impl Colors {
    /// Whether the colors stay as they are.
    pub fn is_neutral(&self) -> bool {
        self.params == [1.0, 1.0, 1.0, 0.0] && self.table.is_empty()
    }
}

impl Fit {
    /// The left, bottom, right and top edge of what the screen shows, in the units of a wallpaper with this size. The
    /// wallpaper itself goes from 0 to its size, and what lies outside of that are bars.
    pub fn edges(&self, [width, height]: [f32; 2], [across, down]: [f32; 2]) -> [f32; 4] {
        // How much is cut off at each side. This is negative where there are bars.
        let (mut left, mut bottom, mut right, mut top) = (0.0, 0.0, 0.0, 0.0);
        let wide = width / height > across / down;
        let sides = (width - height / down * across) / 2.0;
        let ends = (height - width / across * down) / 2.0;
        let (low, high) = (2.0 * self.position, 2.0 * (1.0 - self.position));
        match self.way {
            Way::Cover if wide => (left, right) = (high * sides, low * sides),
            Way::Cover => (bottom, top) = (high * ends, low * ends),
            Way::Whole if wide => (bottom, top) = (high * ends, low * ends),
            Way::Whole => (left, right) = (low * sides, high * sides),
            Way::Stretch => {}
            Way::Center => {
                let (cut, off) = (width - across, height - down);
                (left, right) = (self.x * cut, (1.0 - self.x) * cut);
                (top, bottom) = (self.y * off, (1.0 - self.y) * off);
            }
            Way::Free => {
                let (x, y) = (self.x, self.y);
                left = width - x * (width + across);
                right = width - (1.0 - x) * (width + across);
                top = height - y * (height + down);
                bottom = height - (1.0 - y) * (height + down);
                let more = ((2.0 - self.zoom).powi(4) - 1.0).max(-0.99);
                let (visible, tall) = ((width - left - right) * more, (height - top - bottom) * more);
                (left, right) = (left - x * visible, right - (1.0 - x) * visible);
                (top, bottom) = (top - y * tall, bottom - (1.0 - y) * tall);
            }
        }
        [left, bottom, width - right, height - top]
    }

    /// Whether bars get a color of their own instead of the background of a scene.
    pub fn has_bars(&self) -> bool {
        !matches!(self.way, Way::Cover | Way::Stretch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILM: [f32; 2] = [2000.0, 1000.0];

    fn edges(way: Way, position: f32, size: [f32; 2], screen: [f32; 2]) -> [f32; 4] {
        Fit { way, position, ..Fit::default() }.edges(size, screen)
    }

    #[test]
    fn fills_the_screen() {
        assert_eq!(edges(Way::Cover, 0.5, FILM, [1600.0, 1000.0]), [200.0, 0.0, 1800.0, 1000.0]);
        assert_eq!(edges(Way::Cover, 1.0, FILM, [1600.0, 1000.0]), [0.0, 0.0, 1600.0, 1000.0]);
        assert_eq!(edges(Way::Cover, 0.5, FILM, [4000.0, 1000.0]), [0.0, 250.0, 2000.0, 750.0]);
        assert_eq!(edges(Way::Stretch, 0.5, FILM, [500.0, 1000.0]), [0.0, 0.0, 2000.0, 1000.0]);
    }

    #[test]
    fn shows_everything() {
        assert_eq!(edges(Way::Whole, 0.5, FILM, [1000.0, 1000.0]), [0.0, -500.0, 2000.0, 1500.0]);
        assert_eq!(edges(Way::Whole, 0.0, FILM, [4000.0, 1000.0]), [0.0, 0.0, 4000.0, 1000.0]);
        assert_eq!(edges(Way::Whole, 1.0, FILM, [4000.0, 1000.0]), [-2000.0, 0.0, 2000.0, 1000.0]);
    }

    #[test]
    fn keeps_the_size() {
        assert_eq!(edges(Way::Center, 0.0, FILM, [1000.0, 500.0]), [500.0, 250.0, 1500.0, 750.0]);
        assert_eq!(edges(Way::Free, 0.0, FILM, [1000.0, 500.0]), [500.0, 250.0, 1500.0, 750.0]);
        let near = Fit { way: Way::Free, zoom: 1.5, ..Fit::default() }.edges(FILM, [1000.0, 500.0]);
        assert!((near[2] - near[0] - 62.5).abs() < 0.1, "{near:?}");
    }

    #[test]
    fn reads_the_numbers_of_wallpaper_engine() {
        let text = |value: &str| Value::Text(value.to_owned());
        let properties = BTreeMap::from([
            ("alignment".to_owned(), Value::Number(1.0)),
            ("rate".to_owned(), Value::Number(163.0)),
            ("wec_brs".to_owned(), Value::Number(55.0)),
            ("wcc_v".to_owned(), text("lutx32_coloration")),
            ("wcc_amt".to_owned(), Value::Number(39.0)),
        ]);
        let mut read = Builtin::read(&properties);
        assert_eq!((read.fit.way, read.rate, read.volume), (Way::Whole, 1.63, 0.5));
        assert_eq!((read.colors.table.as_str(), read.colors.amount), ("lutx32_coloration", 0.39));
        // The colors have a switch of their own.
        assert_eq!(read.colors.params, [1.0, 1.0, 1.0, 0.0]);
        let mut properties = properties;
        properties.insert("wec_e".to_owned(), Value::Bool(true));
        read = Builtin::read(&properties);
        assert!((read.colors.params[0] - 1.21).abs() < 1e-5);
        assert!(Builtin::default().colors.is_neutral() && !read.colors.is_neutral());
    }
}
