//! How much work the graphics card may do for the looks of a wallpaper.

use std::str::FromStr;

/// The glow around bright things, which Wallpaper Engine calls post-processing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Glow {
    Off,
    #[default]
    Simple,
    /// Scenes that are made for it can have colors that are brighter than white, with a wide glow around them.
    Full,
}

impl FromStr for Glow {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        match name {
            "off" => Ok(Self::Off),
            "simple" => Ok(Self::Simple),
            "full" => Ok(Self::Full),
            _ => Err(format!("there is no glow \"{name}\"")),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Quality {
    pub glow: Glow,
}
