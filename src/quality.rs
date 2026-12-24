//! How much work the graphics card may do for the looks of a wallpaper.

use serde::{Deserialize, Serialize};

choices! {
    /// The glow around bright things, which Wallpaper Engine calls post-processing.
    Glow {
        Off = "Off",
        #[default]
        Simple = "Simple",
        /// Scenes that are made for it can have colors that are brighter than white, with a wide glow around them.
        Full = "Full",
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Quality {
    pub glow: Glow,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_names() {
        assert_eq!("full".parse(), Ok(Glow::Full));
        assert!("bright".parse::<Glow>().is_err());
        assert_eq!(Glow::ALL.iter().map(|glow| glow.label()).collect::<Vec<_>>(), ["Off", "Simple", "Full"]);
    }
}
