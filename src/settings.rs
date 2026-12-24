//! The settings, which the settings window writes and the running program follows.
//!
//! They are in `%APPDATA%\livewallpaper-rs\settings.toml`. While the settings window tries something on the desktop,
//! that is in `preview.toml` next to it, and counts for as long as the window holds [`Trial`].

use crate::quality::Quality;
use crate::random::Random;
use crate::scene::value::Value;
use crate::show::leave;
use crate::{Result, audio, media};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FindCloseChangeNotification,
    FindFirstChangeNotificationW, FindNextChangeNotification,
};
use windows::Win32::System::Threading::{
    CreateMutexW, INFINITE, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
};
use windows::core::{HSTRING, Owned};

/// The values that the user gave the properties of a wallpaper.
pub type Values = BTreeMap<String, Value>;

/// A wallpaper is named by its number in the Workshop, or by the path of its folder or file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Settings {
    pub program: Program,
    pub playback: Playback,
    pub quality: Quality,
    pub sound: Sound,
    pub media: Media,
    pub library: Library,
    /// What is shown at the moment.
    pub desktop: Arrangement,
    pub screen_saver: ScreenSaver,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Rule>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hotkeys: Vec<Hotkey>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub playlists: BTreeMap<String, Playlist>,
    /// Other arrangements to choose from.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub profiles: BTreeMap<String, Arrangement>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub wallpapers: BTreeMap<String, Values>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Program {
    /// Whether the lock screen shows a picture of the wallpaper.
    pub lock_screen: bool,
    /// Whether Windows gets a picture of the wallpaper as its own one. It shows it while the program does not run, and
    /// takes its accent color from it if it is told to.
    pub windows_wallpaper: bool,
    /// How well the icons on the desktop can be seen, in percent.
    pub icon_opacity: u8,
    pub priority: Priority,
    /// How a wallpaper that the user chooses takes the place of the one before.
    pub transition: Transition,
}

choices! {
    Priority {
        #[default]
        Normal = "Normal",
        /// Other programs go first when there is not enough time for all.
        Low = "Below normal",
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Transition {
    /// The names of one or more effects, of which one is picked each time. Without any the picture changes at once.
    pub effects: Vec<String>,
    pub seconds: f32,
}

/// When wallpapers have to be quiet, stand still, or go away, and how many pictures they show until then.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Playback {
    /// How many pictures there are at most in a second.
    pub fps: u32,
    /// Another program has the keyboard.
    pub focused: Reaction,
    pub maximized: Reaction,
    pub full_screen: Reaction,
    /// Nothing of the wallpaper can be seen, because windows cover all of it.
    pub covered: Reaction,
    /// Another program plays something.
    pub audio: Reaction,
    /// The displays are switched off, or the user has locked the computer.
    pub asleep: Reaction,
    pub on_battery: Reaction,
    /// Wallpapers go on while the user changes windows with Alt+Tab.
    pub run_while_switching: bool,
    /// Wallpapers stand still when other programs need the memory of the graphics card.
    pub pause_without_memory: bool,
}

choices! {
    /// What wallpapers do while something else goes on.
    Reaction {
        #[default]
        Run = "Keep running",
        Mute = "Mute",
        Pause = "Pause on that display",
        PauseAll = "Pause",
        /// Nothing is shown any more, and all memory is free again.
        Stop = "Stop on that display",
        StopAll = "Stop (free memory)",
    }
}

/// Does something as long as a certain program does something.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Rule {
    /// The name of its file, such as `game.exe`.
    pub program: String,
    pub when: Condition,
    pub then: Action,
    /// The name of the wallpaper, playlist or profile that is shown.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub what: String,
}

choices! {
    Condition {
        #[default]
        Running = "Is running",
        Focused = "Is focused",
        Maximized = "Is maximized",
        FullScreen = "Is full screen",
        Audio = "Is playing audio",
    }
}

choices! {
    Action {
        Run = "Keep running",
        Mute = "Mute",
        #[default]
        Pause = "Pause",
        Stop = "Stop (free memory)",
        Wallpaper = "Load wallpaper",
        Playlist = "Load playlist",
        Profile = "Load profile",
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Sound {
    /// No wallpaper can be heard.
    pub muted: bool,
    /// Whether wallpapers may react to what the computer plays.
    pub listens: bool,
    /// The device to listen to. The one that everything is played with if this is empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub device: String,
    /// How much wallpapers react to it, from 0 to 100. 50 leaves it as it is.
    pub sensitivity: u8,
    /// How loud something has to be before the wallpapers react to it, from 0 to 100.
    pub threshold: u8,
}

/// The song that the computer plays, for wallpapers that show it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Media {
    pub enabled: bool,
    /// Programs whose songs are not shown.
    pub blocked: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Library {
    /// The folder of Wallpaper Engine. If this is empty, the program looks for it by itself.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub wallpaper_engine: String,
    /// Other folders with wallpapers, and single files.
    pub folders: Vec<String>,
    /// The addresses of pages in the internet.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<String>,
    pub favorites: Vec<String>,
}

/// What the displays show.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Arrangement {
    pub layout: Layout,
    /// For all displays that have nothing of their own.
    pub all: Screen,
    /// Displays by their ids, parts of displays, and groups by their names.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub screens: BTreeMap<String, Screen>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<Group>,
}

choices! {
    Layout {
        #[default]
        Separate = "A wallpaper for each display",
        Stretch = "One wallpaper across all displays",
        Clone = "The same wallpaper on all displays",
    }
}

/// Some displays that show one wallpaper together.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Group {
    pub name: String,
    /// Whether the wallpaper lies across them. Otherwise each of them shows all of it.
    pub stretch: bool,
    pub displays: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Screen {
    /// The name of the display, for people who read the file.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Whether it shows something of its own. Otherwise it shows the same as the others that do not.
    #[serde(skip_serializing_if = "is_false")]
    pub own: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub wallpaper: String,
    /// If there is one, it decides on the wallpaper.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub playlist: String,
    #[serde(skip_serializing_if = "is_false")]
    pub muted: bool,
    /// Whether left and right change places.
    #[serde(skip_serializing_if = "is_false")]
    pub flipped: bool,
    /// Where the display is divided, as parts of its width or height from 0 to 1.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub splits: Vec<f32>,
    /// Whether its parts are on top of each other instead of side by side.
    #[serde(skip_serializing_if = "is_false")]
    pub split_down: bool,
}

impl Screen {
    /// The same display, but it shows what the others show.
    pub fn without_own(&self) -> Self {
        Self { own: false, wallpaper: String::new(), playlist: String::new(), ..self.clone() }
    }
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct ScreenSaver {
    /// Whether it shows the same as the desktop.
    pub same: bool,
    pub desktop: Arrangement,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Hotkey {
    /// Such as `Ctrl+Alt+N`.
    pub keys: String,
    pub action: Task,
    /// The name of the wallpaper, playlist or profile that is shown.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub what: String,
}

choices! {
    /// What keys can do.
    Task {
        #[default]
        Pause = "Pause wallpapers",
        Stop = "Stop wallpapers",
        Mute = "Mute wallpapers",
        Next = "Next wallpaper",
        Listen = "Switch reacting to sound on or off",
        Icons = "Hide desktop icons",
        Screenshot = "Take a screenshot",
        Settings = "Open the settings",
        ScreenSaver = "Start the screen saver",
        Wallpaper = "Choose a wallpaper",
        Playlist = "Choose a playlist",
        Profile = "Choose a profile",
        Quit = "Quit",
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Playlist {
    pub items: Vec<String>,
    /// The wallpapers for the night, for [`Change::Daylight`]. The others are for the day.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub night: Vec<String>,
    pub change: Change,
    pub order: Order,
    /// For [`Change::Timer`].
    pub minutes: u32,
    /// When each of the wallpapers starts, for [`Change::Clock`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub times: Vec<Clock>,
    /// When the wallpaper changes within the day and within the night.
    pub within: Within,
    pub daylight: Daylight,
    /// Whether it starts with the first wallpaper each time the program starts.
    pub from_first: bool,
    /// Whether the first wallpaper is only shown when the program starts.
    pub intro: bool,
    /// Whether the wallpaper also changes while everything stands still.
    pub while_paused: bool,
    /// Whether a video makes room for the next wallpaper when it is over.
    pub after_video: bool,
    pub transition: Transition,
}

choices! {
    /// What makes the wallpaper change.
    Change {
        #[default]
        Timer = "On a timer",
        Logon = "When I sign in",
        Clock = "Time of day",
        Weekday = "Day of the week",
        Daylight = "Day and night",
        Never = "Never",
    }
}

choices! {
    Within {
        #[default]
        Never = "Never",
        Logon = "When I sign in",
        Timer = "On a timer",
    }
}

choices! {
    Order {
        #[default]
        Random = "Random",
        Sorted = "Sorted",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Daylight {
    pub by: DaylightSource,
    pub sunrise: Clock,
    pub sunset: Clock,
    /// In degrees to the north and to the east.
    pub latitude: f64,
    pub longitude: f64,
}

choices! {
    /// How the program knows whether it is day.
    DaylightSource {
        #[default]
        Times = "The times below",
        /// It is day as long as Windows has its light theme.
        Theme = "The theme of Windows",
        Place = "The sun at a place",
    }
}

/// A time of the day in minutes, which files have as `07:30`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Clock(pub u16);

impl TryFrom<String> for Clock {
    type Error = String;

    fn try_from(text: String) -> Result<Self> {
        let parse = || {
            let (hours, minutes) = text.trim().split_once(':')?;
            let (hours, minutes): (u16, u16) = (hours.parse().ok()?, minutes.parse().ok()?);
            (hours < 24 && minutes < 60).then_some(Self(hours * 60 + minutes))
        };
        parse().ok_or_else(|| format!("\"{text}\" is not a time such as 07:30"))
    }
}

impl From<Clock> for String {
    fn from(Clock(minutes): Clock) -> Self {
        format!("{:02}:{:02}", minutes / 60, minutes % 60)
    }
}

impl Default for Program {
    fn default() -> Self {
        Self {
            lock_screen: false,
            windows_wallpaper: false,
            icon_opacity: 100,
            priority: Priority::default(),
            transition: Transition::default(),
        }
    }
}

impl Default for Transition {
    fn default() -> Self {
        Self { effects: vec![leave::NAMES[0].to_owned()], seconds: 1.0 }
    }
}

impl Transition {
    /// Picks one of the effects.
    pub fn pick(&self) -> leave::Transition {
        let number = |name: &String| leave::NAMES.iter().position(|known| known.eq_ignore_ascii_case(name));
        let effects: Vec<_> = self.effects.iter().filter_map(number).collect();
        match effects.get(Random::default().below(effects.len())) {
            Some(&effect) => leave::Transition { effect, seconds: self.seconds },
            None => leave::Transition::default(),
        }
    }
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            fps: 30,
            focused: Reaction::Run,
            maximized: Reaction::Pause,
            full_screen: Reaction::PauseAll,
            covered: Reaction::Pause,
            audio: Reaction::Run,
            asleep: Reaction::PauseAll,
            on_battery: Reaction::Run,
            run_while_switching: true,
            pause_without_memory: false,
        }
    }
}

impl Default for Sound {
    fn default() -> Self {
        Self { muted: false, listens: true, device: String::new(), sensitivity: 50, threshold: 0 }
    }
}

impl Sound {
    /// The settings for those who listen.
    pub fn for_listeners(&self) -> audio::Settings {
        audio::Settings {
            device: Some(self.device.clone()).filter(|device| !device.is_empty()),
            volume: if self.listens { f32::from(self.sensitivity) / 50.0 } else { 0.0 },
            threshold: f32::from(self.threshold) / 100.0,
        }
    }
}

impl Default for Media {
    fn default() -> Self {
        Self { enabled: true, blocked: Vec::new() }
    }
}

impl Media {
    pub fn for_listeners(&self) -> media::Settings {
        media::Settings { enabled: self.enabled, blocked: self.blocked.clone() }
    }
}

impl Default for ScreenSaver {
    fn default() -> Self {
        Self { same: true, desktop: Arrangement::default() }
    }
}

impl Default for Playlist {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            night: Vec::new(),
            change: Change::default(),
            order: Order::default(),
            minutes: 60,
            times: Vec::new(),
            within: Within::default(),
            daylight: Daylight::default(),
            from_first: false,
            intro: false,
            while_paused: false,
            after_video: false,
            transition: Transition::default(),
        }
    }
}

impl Default for Daylight {
    fn default() -> Self {
        let (sunrise, sunset) = (Clock(7 * 60), Clock(19 * 60));
        Self { by: DaylightSource::default(), sunrise, sunset, latitude: 50.0, longitude: 5.0 }
    }
}

impl Settings {
    pub fn from_toml(text: &str) -> Result<Self> {
        // Some Windows editors start a file with a byte-order mark.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut settings: Self = toml::from_str(text).map_err(|error| {
            let before = text.bytes().take(error.span().map_or(0, |span| span.start));
            format!("line {}: {}", before.filter(|byte| *byte == b'\n').count() + 1, error.message())
        })?;
        settings.playback.fps = settings.playback.fps.clamp(1, 1000);
        settings.program.icon_opacity = settings.program.icon_opacity.min(100);
        settings.sound.sensitivity = settings.sound.sensitivity.min(100);
        settings.sound.threshold = settings.sound.threshold.min(100);
        let fit = |transition: &mut Transition| {
            transition.seconds = if transition.seconds > 0.0 { transition.seconds.min(30.0) } else { 0.0 };
        };
        fit(&mut settings.program.transition);
        for playlist in settings.playlists.values_mut() {
            playlist.minutes = playlist.minutes.clamp(1, 60 * 24 * 365);
            fit(&mut playlist.transition);
        }
        Ok(settings)
    }

    pub fn to_toml(&self) -> String {
        let settings = toml::to_string(self).expect("all settings can be written as TOML");
        format!(
            "# The settings of livewallpaper-rs, written by its settings window. The program follows this file.\n{settings}"
        )
    }

    /// Reads a file. There need not be one.
    pub fn load(path: &Path) -> Result<Option<Self>> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::from_toml(&text).map(Some).map_err(|problem| format!("{}, {problem}", name(path))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("Could not read {}: {error}", name(path))),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        write(path, &self.to_toml())
    }

    /// Changes a file, for the icon next to the clock and for hotkeys.
    pub fn change(path: &Path, change: impl FnOnce(&mut Self)) -> Result<()> {
        let mut settings = Self::load(path)?.unwrap_or_default();
        change(&mut settings);
        settings.save(path)
    }
}

impl Arrangement {
    /// The entry of a display, or of a part of one, or of a group.
    pub fn screen(&self, name: &str) -> &Screen {
        self.screens.get(name).filter(|screen| screen.own).unwrap_or(&self.all)
    }

    /// All entries that count.
    pub fn all_screens(&self) -> impl Iterator<Item = &Screen> {
        std::iter::once(&self.all).chain(self.screens.values().filter(|screen| screen.own))
    }
}

/// Writes a file, by way of a temporary one, so that nobody ever reads half of it.
pub fn write(path: &Path, text: &str) -> Result<()> {
    let write = || {
        path.parent().map_or(Ok(()), std::fs::create_dir_all)?;
        let new = path.with_extension("new");
        std::fs::write(&new, text)?;
        std::fs::rename(new, path)
    };
    write().map_err(|error| format!("Could not write {}: {error}", name(path)))
}

/// The name of a file, for messages.
fn name(path: &Path) -> std::path::Display<'_> {
    path.file_name().map_or(path, Path::new).display()
}

/// `%APPDATA%\livewallpaper-rs\settings.toml`.
pub fn default_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("livewallpaper-rs").join("settings.toml"))
}

/// The file with the settings that are being tried.
fn preview_path(settings: &Path) -> PathBuf {
    settings.with_file_name("preview.toml")
}

/// The settings that count at the moment, as the running program follows them.
pub struct Source {
    saved: Watch,
    preview: Watch,
    trying: bool,
    /// Tells when a file in the folder changes.
    folder: Option<Changes>,
}

impl Source {
    pub fn new(path: PathBuf) -> Self {
        let folder = path.parent().and_then(|folder| {
            // Windows can only watch a folder that is there.
            std::fs::create_dir_all(folder).ok()?;
            Changes::of(folder)
        });
        Self { preview: Watch::new(preview_path(&path)), saved: Watch::new(path), trying: false, folder }
    }

    /// Whether the settings are only tried.
    pub fn is_trying(&self) -> bool {
        self.trying
    }

    /// The settings, if they changed since the last call. The first call always has them. A problem comes back with
    /// every call until it is solved.
    pub fn changed(&mut self) -> Option<Result<Settings>> {
        // A preview without a trial is left over from a window that crashed.
        let trying = self.preview.path.exists() && Trial::is_on(&self.preview.path);
        let switched = trying != self.trying;
        self.trying = trying;
        let file = if trying { &mut self.preview } else { &mut self.saved };
        if !(file.changed() || switched) {
            return None;
        }
        let settings = Settings::load(&file.path);
        match settings {
            // The trial ended this very moment.
            Ok(None) if trying => return None,
            // Another program may have the file open for a moment.
            Err(_) => file.seen = None,
            _ => {}
        }
        Some(settings.map(Option::unwrap_or_default))
    }

    /// Waits until there may be something new, without using the processor in the meantime.
    pub fn wait(&self) {
        let often = Duration::from_millis(250);
        match &self.folder {
            // Nothing tells when a window crashes during a trial, and after a problem it is worth another look soon.
            Some(folder) if self.trying || self.saved.seen.is_none() => folder.wait(often.as_millis() as u32),
            Some(folder) => folder.wait(INFINITE),
            None => std::thread::sleep(often),
        }
    }
}

/// A file, watched by its time of change and size.
pub struct Watch {
    path: PathBuf,
    seen: Option<Option<(SystemTime, u64)>>,
}

impl Watch {
    pub fn new(path: PathBuf) -> Self {
        Self { path, seen: None }
    }

    /// Whether the file changed, appeared or disappeared since the last call, or this is the first.
    pub fn changed(&mut self) -> bool {
        let stamp = std::fs::metadata(&self.path).ok().and_then(|file| Some((file.modified().ok()?, file.len())));
        self.seen.replace(stamp) != Some(stamp)
    }
}

/// What Windows tells about the files in a folder.
struct Changes(HANDLE);

// The handle can be used from every thread.
unsafe impl Send for Changes {}

impl Changes {
    fn of(folder: &Path) -> Option<Self> {
        let what = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE;
        unsafe { FindFirstChangeNotificationW(&HSTRING::from(folder), false, what) }.ok().map(Self)
    }

    /// Waits for a change since the last call, but no longer than so many milliseconds.
    fn wait(&self, patience: u32) {
        unsafe {
            if WaitForSingleObject(self.0, patience) == WAIT_OBJECT_0 {
                _ = FindNextChangeNotification(self.0);
            }
        }
    }
}

impl Drop for Changes {
    fn drop(&mut self) {
        _ = unsafe { FindCloseChangeNotification(self.0) };
    }
}

/// Settings that are shown on the desktop without being saved. It ends when this is dropped, or when the program that
/// has it ends in whatever way.
pub struct Trial {
    path: PathBuf,
    _lock: Owned<HANDLE>,
}

/// The name of a mutex that exists during a trial with this file.
fn lock_name(preview: &Path) -> HSTRING {
    let path = std::path::absolute(preview).unwrap_or_else(|_| preview.to_owned());
    // A name can be neither as long as a path nor have its backslashes.
    let mut hasher = DefaultHasher::new();
    path.to_string_lossy().to_lowercase().hash(&mut hasher);
    HSTRING::from(format!(r"Local\livewallpaper-rs trial {:x}", hasher.finish()))
}

impl Trial {
    pub fn start(settings: &Settings, path: &Path) -> Result<Self> {
        // The file comes last, because the running program looks when it appears.
        let path = preview_path(path);
        let lock = unsafe { CreateMutexW(None, false, &lock_name(&path)) };
        let lock = lock.map_err(|error| format!("Could not try this on the desktop: {error}"))?;
        let trial = Self { path, _lock: unsafe { Owned::new(lock) } };
        trial.change(settings)?;
        Ok(trial)
    }

    pub fn change(&self, settings: &Settings) -> Result<()> {
        settings.save(&self.path)
    }

    fn is_on(preview: &Path) -> bool {
        let lock = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &lock_name(preview)) };
        lock.is_ok_and(|lock| {
            drop(unsafe { Owned::new(lock) });
            true
        })
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder that is gone again after the test.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("livewallpaper-rs-{name}-{}", std::process::id()));
            _ = std::fs::remove_dir_all(&folder);
            Self(folder)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn survives_being_written() {
        assert_eq!(Settings::from_toml("").unwrap(), Settings::default());
        let mut settings = Settings::default();
        settings.desktop.all.playlist = "Evening".to_owned();
        let screen = Screen { own: true, wallpaper: "1744170047".to_owned(), splits: vec![0.5], ..Screen::default() };
        settings.desktop.screens.insert(r"\\?\DISPLAY#AOC2790#5&1#{e6f0}".to_owned(), screen);
        let playlist = Playlist {
            items: vec!["837126592".to_owned(), r"C:\Videos\sea.mp4".to_owned()],
            times: vec![Clock(450), Clock(1200)],
            change: Change::Clock,
            ..Playlist::default()
        };
        settings.playlists.insert("Evening".to_owned(), playlist);
        settings.profiles.insert("Work".to_owned(), settings.desktop.clone());
        settings.rules.push(Rule { program: "game.exe".to_owned(), then: Action::Stop, ..Rule::default() });
        settings.hotkeys.push(Hotkey { keys: "Ctrl+Alt+N".to_owned(), action: Task::Next, what: String::new() });
        let values = Values::from([("schemecolor".to_owned(), Value::vector([1.0, 0.5, 0.0]))]);
        settings.wallpapers.insert(r"C:\Videos\sea.mp4".to_owned(), values);
        let text = settings.to_toml();
        assert!(text.contains("times = [\"07:30\", \"20:00\"]"), "{text}");
        assert_eq!(Settings::from_toml(&text).unwrap(), settings);
        assert_eq!(Settings::from_toml(&format!("\u{feff}{text}")).unwrap(), settings);
    }

    #[test]
    fn corrects_numbers_and_names_mistakes() {
        let text = "[playback]\nfps = 0\n[program.transition]\nseconds = -1\n[playlists.A]\nminutes = 0\n";
        let settings = Settings::from_toml(text).unwrap();
        assert_eq!((settings.playback.fps, settings.playlists["A"].minutes), (1, 1));
        assert_eq!(settings.program.transition.seconds, 0.0);
        let mistake = Settings::from_toml("[playback]\nfps = 30\nfocused = \"sleep\"\n").unwrap_err();
        assert!(mistake.starts_with("line 3: "), "{mistake}");
        assert!(Settings::from_toml("[playlists.A]\ntimes = [\"25:00\"]\n").is_err());
    }

    #[test]
    fn picks_known_effects() {
        let pick = |effects: &[&str]| {
            Transition { effects: effects.iter().map(|&name| name.to_owned()).collect(), seconds: 2.0 }.pick()
        };
        assert_eq!(pick(&["mosaic", "Unknown"]), leave::Transition { effect: 1, seconds: 2.0 });
        assert!(!pick(&[]).is_visible());
        let picked: std::collections::BTreeSet<_> = (0..100).map(|_| pick(&["Fade", "Door"]).effect).collect();
        assert_eq!(picked.into_iter().collect::<Vec<_>>(), [0, 11]);
    }

    #[test]
    fn follows_the_file_and_trials() {
        let folder = Folder::new("settings");
        let path = folder.0.join("settings.toml");
        let mut source = Source::new(path.clone());
        assert_eq!(source.changed().unwrap().unwrap(), Settings::default());
        assert!(source.changed().is_none());
        Settings::change(&path, |settings| settings.playback.fps = 60).unwrap();
        source.wait();
        assert_eq!(source.changed().unwrap().unwrap().playback.fps, 60);

        let mut other = Settings::default();
        other.playback.fps = 24;
        let trial = Trial::start(&other, &path).unwrap();
        assert_eq!(source.changed().unwrap().unwrap().playback.fps, 24);
        assert!(source.is_trying());
        drop(trial);
        assert_eq!(source.changed().unwrap().unwrap().playback.fps, 60);
        assert!(!source.is_trying() && source.changed().is_none());

        std::fs::write(&path, "fps =").unwrap();
        assert!(source.changed().unwrap().is_err() && source.changed().unwrap().is_err());
    }

    #[test]
    fn knows_whose_wallpaper_counts() {
        let mut desktop = Arrangement::default();
        desktop.all.wallpaper = "1".to_owned();
        let own = Screen { own: true, wallpaper: "2".to_owned(), ..Screen::default() };
        desktop.screens.insert("left".to_owned(), own);
        desktop.screens.insert("right".to_owned(), Screen { flipped: true, ..Screen::default() });
        let wallpaper = |name: &str| desktop.screen(name).wallpaper.clone();
        assert_eq!([wallpaper("left"), wallpaper("right"), wallpaper("new")], ["2", "1", "1"]);
        assert_eq!(desktop.all_screens().count(), 2);
    }
}
