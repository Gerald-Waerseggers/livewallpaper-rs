//! What the program remembers until the next time. The settings window reads it too, to know what is shown.

use crate::playlist::Position;
use crate::{Result, settings};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// How many wallpapers the list of the last ones has.
const RECENT: usize = 10;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct State {
    pub paused: bool,
    pub stopped: bool,
    /// The wallpaper that is being loaded. If this is still there at the next start, the program crashed with it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub loading: String,
    /// The pictures that Windows had on the desktop and the lock screen before it got the ones of wallpapers.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub old_desktop: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub old_lock_screen: String,
    /// What the user has chosen, with the last one first.
    pub recent: Vec<String>,
    /// What is shown, by the entries in the settings. The one of all displays is called `all`.
    pub shown: BTreeMap<String, String>,
    /// Why some wallpapers cannot be shown.
    pub problems: BTreeMap<String, String>,
    pub positions: Vec<Position>,
}

/// What [`State::shown`] calls the entry of all displays.
pub const ALL: &str = "all";

/// The folder for everything that the program keeps. Copies with other settings have a folder of their own, next to
/// the file with the settings.
pub fn folder(settings: Option<&Path>) -> Option<PathBuf> {
    match settings {
        Some(path) if settings::default_path().as_deref() != Some(path) => Some(path.with_extension("data")),
        _ => Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("livewallpaper-rs")),
    }
}

/// The file with the state, inside of that folder.
pub fn file(settings: Option<&Path>) -> Option<PathBuf> {
    folder(settings).map(|folder| folder.join("state.toml"))
}

impl State {
    /// Reads the file. If there is none, or it is damaged, everything starts anew.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|text| toml::from_str(&text).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = toml::to_string(self).map_err(|error| error.to_string())?;
        settings::write(path, &format!("# What livewallpaper-rs remembers. It writes this file itself.\n{text}"))
    }

    /// Where a playlist is, and whether it was there before.
    pub fn position(&mut self, entry: &str, playlist: &str) -> (&mut Position, bool) {
        let known = self.positions.iter().position(|position| position.entry == entry && position.playlist == playlist);
        let index = known.unwrap_or_else(|| {
            let (entry, playlist) = (entry.to_owned(), playlist.to_owned());
            self.positions.push(Position { entry, playlist, ..Position::default() });
            self.positions.len() - 1
        });
        (&mut self.positions[index], known.is_some())
    }

    /// Puts a wallpaper at the start of the list of the last ones.
    pub fn remember(&mut self, name: &str) {
        self.recent.retain(|known| known != name);
        self.recent.insert(0, name.to_owned());
        self.recent.truncate(RECENT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_being_written() {
        let path = std::env::temp_dir().join(format!("livewallpaper-rs-state-{}.toml", std::process::id()));
        assert_eq!(State::load(&path), State::default());
        let mut state = State { loading: "1".to_owned(), ..State::default() };
        for number in 0..12 {
            state.remember(&number.to_string());
        }
        state.remember("5");
        assert_eq!((state.recent.len(), &state.recent[..3]), (10, &["5", "11", "10"].map(str::to_owned)[..]));
        state.position("", "Evening").0.wallpaper = "7".to_owned();
        let (position, is_known) = state.position("", "Evening");
        assert_eq!((position.wallpaper.as_str(), is_known), ("7", true));
        assert!(!state.position(r"\\?\DISPLAY#1", "Evening").1);
        state.shown.insert(ALL.to_owned(), "7".to_owned());
        state.save(&path).unwrap();
        assert_eq!(State::load(&path), state);
        std::fs::remove_file(path).unwrap();
    }
}
