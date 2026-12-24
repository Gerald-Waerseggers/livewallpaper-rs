//! Takes over what the user has set in Wallpaper Engine, which keeps it in `config.json` in its folder.

use crate::hotkeys::Keys;
use crate::library::{Library, is_page};
use crate::scene::files::parse_json;
use crate::scene::value::Value;
use crate::settings::*;
use crate::show::leave;
use crate::{Result, settings};
use serde_json::Value as Json;
use std::collections::BTreeMap;
use std::path::Path;

/// The name of the playlist that has no name.
const UNNAMED: &str = "Playlist";

/// Reads the settings of Wallpaper Engine for the user of this computer.
pub fn read(library: &Library) -> Result<Settings> {
    let engine = library.engine.as_ref().ok_or("Wallpaper Engine is not on this computer.")?;
    let data = std::fs::read(engine.join("config.json"));
    let data = data.map_err(|error| format!("Could not read the settings of Wallpaper Engine: {error}"))?;
    let json = parse_json(&data).map_err(|error| format!("The settings of Wallpaper Engine are damaged: {error}"))?;
    let user = std::env::var("USERNAME").unwrap_or_default();
    // Without its name, the user is the one who has settings.
    let has_settings = |json: &&Json| json["general"].is_object();
    let user = json.get(&user).filter(has_settings).or_else(|| json.as_object()?.values().find(has_settings));
    let mut settings = convert(user.ok_or("Wallpaper Engine has no settings yet.")?, library);
    if library.engine != Library::find(&settings::Library::default()).engine {
        settings.library.wallpaper_engine = engine.to_string_lossy().into_owned();
    }
    Ok(settings)
}

struct Reader<'a> {
    library: &'a Library,
    /// The displays by the numbers that Wallpaper Engine gave them.
    displays: BTreeMap<u64, Vec<String>>,
    playlists: BTreeMap<String, Playlist>,
}

fn convert(user: &Json, library: &Library) -> Settings {
    let general = &user["general"];
    let (options, browser) = (&general["user"], &general["browser"]);
    let mut displays: BTreeMap<u64, Vec<String>> = BTreeMap::new();
    for (id, place) in options["monitormap"].as_object().into_iter().flatten() {
        let number = place["location"].as_u64().unwrap_or_default();
        displays.entry(number).or_default().push(id.replace('/', r"\"));
    }
    let mut reader = Reader { library, displays, playlists: BTreeMap::new() };
    for json in list(&browser["playlists"]) {
        reader.playlist(json, &general["geolocation"]);
    }
    let mut result = Settings::default();
    let desktop = reader.arrangement(&general["wallpaperconfig"], &general["geolocation"]);
    result.desktop = desktop;
    let saver = &general["wallpaperconfigscreensaver"];
    result.screen_saver.same = saver["sameaswallpaper"].as_bool().unwrap_or(true);
    result.screen_saver.desktop = reader.arrangement(saver, &general["geolocation"]);
    for json in list(&browser["profiles"]) {
        let name = json["name"].as_str().filter(|name| !name.is_empty()).unwrap_or("Profile").to_owned();
        let profile = reader.arrangement(json, &general["geolocation"]);
        result.profiles.insert(name, profile);
    }
    result.playlists = reader.playlists;
    result.wallpapers = values(&user["wproperties"], library);
    for json in list(&browser["localfiles"]) {
        let name = json.as_str().or_else(|| json["file"].as_str()).unwrap_or_default();
        if is_page(name) {
            result.library.pages.push(name.to_owned());
        } else if !name.is_empty() {
            result.library.folders.push(name.replace('/', r"\"));
        }
    }
    read_options(options, library, &mut result);
    let shared = [&general["shared"]["hotkeys"], &user["shared"]["hotkeys"], &general["hotkeys"]];
    result.hotkeys = shared.into_iter().flat_map(list).filter_map(|json| hotkey(json, library)).collect();
    result
}

fn list(json: &Json) -> impl Iterator<Item = &Json> {
    json.as_array().into_iter().flatten()
}

fn read_options(options: &Json, library: &Library, settings: &mut Settings) {
    let switch = |name: &str, other: bool| options[name].as_bool().unwrap_or(other);
    let number = |name: &str| Value::from_json(&options[name]).number();
    let text = |name: &str| options[name].as_str().unwrap_or_default();
    let playback = &mut settings.playback;
    playback.fps = number("fps").map_or(playback.fps, |fps| (fps as u32).clamp(1, 1000));
    // These depend on where the windows are, so they can be about one display only.
    let one = |name: &str, other| reaction(text(name), Reaction::Pause).unwrap_or(other);
    let all = |name: &str, other| reaction(text(name), Reaction::PauseAll).unwrap_or(other);
    playback.focused = one("playbackfocus", playback.focused);
    playback.maximized = one("playbackmaximized", playback.maximized);
    playback.full_screen = one("playbackfullscreen", playback.full_screen);
    playback.audio = all("playbackaudio", playback.audio);
    playback.asleep = all("playbacksleep", playback.asleep);
    playback.on_battery = all("playbackonbattery", playback.on_battery);
    playback.run_while_switching = switch("unpauseaero", playback.run_while_switching);
    playback.pause_without_memory = switch("pausevram", playback.pause_without_memory);

    let program = &mut settings.program;
    program.icon_opacity = number("iconopacity").map_or(100, |percent| percent.clamp(0.0, 100.0) as u8);
    program.lock_screen = switch("overridelockscreen", false);
    program.windows_wallpaper = switch("overridewallpaper", false);
    if text("processpriority").starts_with("below") {
        program.priority = Priority::Low;
    }
    if !options["browsetransition"]["transition"].is_null() {
        program.transition = transition(&options["browsetransition"]);
    }

    let sound = &mut settings.sound;
    let percent = |name: &str, other: u8| number(name).map_or(other, |value| value.clamp(0.0, 100.0) as u8);
    sound.muted = !switch("videoaudiooutput", true);
    sound.sensitivity = percent("audioinputvolume", sound.sensitivity);
    sound.threshold = percent("audioinputthreshold", sound.threshold);
    if !matches!(text("audioinputdevice"), "" | "default") {
        sound.device = text("audioinputdevice").to_owned();
    }
    settings.media.enabled = switch("mediaintegration", true);
    let blocked = list(&options["mediablocklist"]);
    let name = |json: &Json| json.as_str().or_else(|| json["executable"].as_str()).map(str::to_owned);
    settings.media.blocked = blocked.filter_map(name).collect();
    settings.rules = list(&options["apprules"]).filter_map(|json| rule(json, library)).collect();
}

/// `pause` is what it means to pause.
fn reaction(name: &str, pause: Reaction) -> Option<Reaction> {
    Some(match name {
        "run" => Reaction::Run,
        "mute" => Reaction::Mute,
        "pause" => pause,
        "pauseall" => Reaction::PauseAll,
        "stop" | "stopall" => Reaction::StopAll,
        _ => return None,
    })
}

fn rule(json: &Json, library: &Library) -> Option<Rule> {
    let text = |name: &str| json[name].as_str().unwrap_or_default();
    let program = text("executable").rsplit(['/', '\\']).next().filter(|name| !name.is_empty())?.to_owned();
    let when = match text("condition") {
        "running" => Condition::Running,
        "focused" => Condition::Focused,
        "maximized" => Condition::Maximized,
        "fullscreen" => Condition::FullScreen,
        "playingaudio" => Condition::Audio,
        _ => return None,
    };
    let (then, what) = match text("action") {
        "run" => (Action::Run, String::new()),
        "mute" => (Action::Mute, String::new()),
        "pause" | "pauseall" => (Action::Pause, String::new()),
        "stop" | "stopall" => (Action::Stop, String::new()),
        "loadwallpaper" => (Action::Wallpaper, name(text("file"), library)),
        "loadplaylist" => (Action::Playlist, text("file").to_owned()),
        "loadprofile" => (Action::Profile, text("file").to_owned()),
        _ => return None,
    };
    Some(Rule { program, when, then, what })
}

fn hotkey(json: &Json, library: &Library) -> Option<Hotkey> {
    let mut keys = Keys::default();
    for key in list(&json["keys"]) {
        match Value::from_json(key).number()? as u16 {
            0x10 | 0xa0 | 0xa1 => keys.shift = true,
            0x11 | 0xa2 | 0xa3 => keys.ctrl = true,
            0x12 | 0xa4 | 0xa5 => keys.alt = true,
            0x5b | 0x5c => keys.windows = true,
            key => keys.key = key,
        }
    }
    let value = json["value"].as_str().unwrap_or_default();
    let (action, what) = match json["action"].as_str()? {
        "pause" => (Task::Pause, String::new()),
        "stop" => (Task::Stop, String::new()),
        "mute" => (Task::Mute, String::new()),
        "nextwallpaper" => (Task::Next, String::new()),
        "togglerecord" => (Task::Listen, String::new()),
        "toggleicons" => (Task::Icons, String::new()),
        "screenshot" => (Task::Screenshot, String::new()),
        "windowbrowser" | "windowsettings" => (Task::Settings, String::new()),
        "screensaver" => (Task::ScreenSaver, String::new()),
        "wallpaper" => (Task::Wallpaper, name(value, library)),
        "playlist" => (Task::Playlist, value.to_owned()),
        "profile" => (Task::Profile, value.to_owned()),
        _ => return None,
    };
    keys.is_usable().then(|| Hotkey { keys: keys.to_string(), action, what })
}

/// What a wallpaper is called here.
fn name(file: &str, library: &Library) -> String {
    // The other engine for web pages has a mark in front of the address.
    let file = file.strip_prefix("edge://").unwrap_or(file);
    if is_page(file) || file.is_empty() { file.to_owned() } else { library.name(Path::new(file)) }
}

fn values(json: &Json, library: &Library) -> BTreeMap<String, Values> {
    let mut all = BTreeMap::new();
    for (file, displays) in json.as_object().into_iter().flatten() {
        // Here the values are the same on all displays. The first one is the main display.
        let first = displays.as_object().and_then(|displays| displays.values().find(|json| json.is_object()));
        let values = first.and_then(Json::as_object).into_iter().flatten();
        let values = values.map(|(name, json)| (name.clone(), Value::from_json(json)));
        let values: Values = values.filter(|(_, value)| !value.is_none()).collect();
        if !values.is_empty() {
            all.insert(name(file, library), values);
        }
    }
    all
}

fn transition(json: &Json) -> Transition {
    let effect = |json: &Json| {
        let number = Value::from_json(json).number().or_else(|| json.as_str()?.parse().ok())?;
        leave::NAMES.get(number as usize).filter(|_| number >= 0.0).map(|name| (*name).to_owned())
    };
    let effects = match json["transition"].as_str() {
        Some("random") => match json["transitionpool"].as_array() {
            Some(pool) => pool.iter().filter_map(effect).collect(),
            None => leave::NAMES.map(str::to_owned).to_vec(),
        },
        Some(_) => effect(&json["transition"]).into_iter().collect(),
        None if json["transition"] == true => vec![leave::NAMES[0].to_owned()],
        None => Vec::new(),
    };
    let time = Value::from_json(&json["transitiontime"]).number().unwrap_or(1000.0);
    Transition { effects, seconds: (time / 1000.0).clamp(0.0, 30.0) as f32 }
}

impl Reader<'_> {
    fn arrangement(&mut self, json: &Json, place: &Json) -> Arrangement {
        let layout = match json["layout"].as_u64() {
            Some(1) => Layout::Stretch,
            Some(2) => Layout::Clone,
            _ => Layout::Separate,
        };
        let mut result = Arrangement { layout, ..Arrangement::default() };
        for (location, json) in json["selectedwallpapers"].as_object().into_iter().flatten() {
            let number = location.strip_prefix("Monitor").and_then(|number| number.parse::<u64>().ok());
            let playlist = Some(&json["playlist"]).filter(|json| list(&json["items"]).nth(1).is_some());
            let playlist = playlist.map(|json| self.playlist(json, place)).unwrap_or_default();
            let wallpaper = match playlist.is_empty() {
                true => name(json["file"].as_str().unwrap_or_default(), self.library),
                false => String::new(),
            };
            let screen = Screen { wallpaper, playlist, ..Screen::default() };
            match number {
                // What the main display shows is right for all that nobody has thought of.
                Some(0) => result.all = screen,
                Some(number) => {
                    for id in self.displays.get(&number).into_iter().flatten() {
                        result.screens.insert(id.clone(), Screen { own: true, ..screen.clone() });
                    }
                }
                None => {}
            }
        }
        result
    }

    /// Takes over a playlist, and says what it is called here.
    fn playlist(&mut self, json: &Json, place: &Json) -> String {
        let settings = &json["settings"];
        let text = |name: &str| settings[name].as_str().unwrap_or_default();
        let switch = |name: &str| settings[name].as_bool().unwrap_or_default();
        let number = |name: &str, other: f64| Value::from_json(&settings[name]).number().unwrap_or(other);
        let minute = |name: &str, other: f64| Clock((number(name, other).max(0.0) as u16) % (24 * 60));
        let mut playlist = Playlist {
            change: match text("mode") {
                "logon" => Change::Logon,
                "daytime" => Change::Clock,
                "dayofweek" => Change::Weekday,
                "daynight" => Change::Daylight,
                "never" => Change::Never,
                _ => Change::Timer,
            },
            order: if text("order") == "sorted" { Order::Sorted } else { Order::Random },
            minutes: number("delay", 60.0).max(1.0) as u32,
            within: match text("daynighttiming") {
                "logon" => Within::Logon,
                "never" => Within::Never,
                _ => Within::Timer,
            },
            daylight: Daylight {
                by: match text("daynightsource") {
                    "theme" => DaylightSource::Theme,
                    "location" => DaylightSource::Place,
                    _ => DaylightSource::Times,
                },
                sunrise: minute("sunrise", 420.0),
                sunset: minute("sunset", 1200.0),
                latitude: Value::from_json(&place["latitude"]).number().unwrap_or(Daylight::default().latitude),
                longitude: Value::from_json(&place["longitude"]).number().unwrap_or(Daylight::default().longitude),
            },
            from_first: switch("beginfirst"),
            intro: switch("beginfirst") && switch("playintro"),
            while_paused: switch("updateonpause"),
            after_video: switch("videosequence"),
            transition: transition(settings),
            ..Playlist::default()
        };
        let mut ends = Vec::new();
        for item in list(&json["items"]) {
            let file = item.as_str().or_else(|| item["file"].as_str()).unwrap_or_default();
            if file.is_empty() {
                continue;
            }
            let is_night = playlist.change == Change::Daylight && item["tag"] == "night";
            let group = if is_night { &mut playlist.night } else { &mut playlist.items };
            group.push(name(file, self.library));
            ends.push(item["daytimeend"].as_f64());
        }
        if playlist.change == Change::Clock {
            playlist.times = starts(&ends);
        }
        let wish = json["name"].as_str().filter(|name| !name.is_empty()).unwrap_or(UNNAMED);
        let mut name = wish.to_owned();
        for number in 2.. {
            match self.playlists.get(&name) {
                Some(known) if *known != playlist => name = format!("{wish} {number}"),
                _ => break,
            }
        }
        self.playlists.insert(name.clone(), playlist);
        name
    }
}

/// When the wallpapers of a day start. The file has when they end, as parts of the day, but only for some of them. The
/// others share the time in between.
fn starts(ends: &[Option<f64>]) -> Vec<Clock> {
    let mut starts = Vec::new();
    let mut from = 0.0;
    for (index, end) in ends.iter().enumerate() {
        let end = end.or((index + 1 == ends.len()).then_some(1.0));
        if let Some(end) = end {
            let count = index + 1 - starts.len();
            let step = (end - from) / count as f64;
            let part = |number: usize| ((from + step * number as f64) * 1440.0).round().clamp(0.0, 1439.0);
            starts.extend((0..count).map(|number| Clock(part(number) as u16)));
            from = end;
        }
    }
    starts
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn takes_over_the_settings() {
        let user = json!({
            "general": {
                "user": {
                    "fps": 25, "playbackfocus": "mute", "playbackmaximized": "pauseall", "playbackfullscreen": "stop",
                    "playbacksleep": "pause", "iconopacity": 40, "overridelockscreen": true, "audioinputvolume": 70,
                    "processpriority": "belownormal", "mediablocklist": ["music.exe"],
                    "browsetransition": { "transition": "random", "transitionpool": ["3", "18"], "transitiontime": 500 },
                    "monitormap": { "//?/DISPLAY#A#1": { "location": 1 }, "//?/DISPLAY#B#1": { "location": 0 } },
                    "apprules": [
                        { "executable": "C:/Games/game.exe", "condition": "fullscreen", "action": "stopall" },
                        { "executable": "code.exe", "condition": "focused", "action": "loadplaylist", "file": "Calm" },
                        { "condition": "focused", "action": "run" },
                    ],
                },
                "browser": {
                    "playlists": [{ "name": "Calm", "items": ["D:/a.mp4", { "file": "D:/b.mp4", "tag": "night" }],
                        "settings": { "mode": "daynight", "daynightsource": "location", "sunrise": 400 } }],
                    "localfiles": ["D:/a.mp4", { "file": "https://example.com/", "name": "Example" }],
                },
                "geolocation": { "latitude": 51.0, "longitude": 4.5 },
                "shared": { "hotkeys": [
                    { "action": "pause", "keys": [17, 18, 80] },
                    { "action": "wallpaper", "keys": [16, 112], "value": "D:/a.mp4" },
                    { "action": "stop", "keys": [] },
                ] },
                "wallpaperconfig": { "layout": 2, "selectedwallpapers": {
                    "Monitor0": { "file": "D:/a.mp4", "playlist": { "name": "", "items": ["D:/a.mp4", "D:/c.mp4"],
                        "settings": { "mode": "timer", "delay": 90, "order": "sorted", "transition": "-2" } } },
                    "Monitor1": { "file": "D:/b.mp4" },
                } },
            },
            "wproperties": { "D:/a.mp4": { "Monitor0": { "volume": 20, "wcc_v": "tower", "schemecolor": "1 0 0" } } },
        });
        let settings = convert(&user, &Library::default());
        let playback = &settings.playback;
        assert_eq!((playback.fps, playback.focused, playback.on_battery), (25, Reaction::Mute, Reaction::Run));
        assert_eq!((playback.maximized, playback.full_screen), (Reaction::PauseAll, Reaction::StopAll));
        assert_eq!(playback.asleep, Reaction::PauseAll);
        let program = &settings.program;
        assert_eq!((program.icon_opacity, program.lock_screen, program.priority), (40, true, Priority::Low));
        assert_eq!(program.transition.effects, ["Horizontal slide", "Fade to black"]);
        assert_eq!(
            (settings.sound.sensitivity, settings.media.blocked.as_slice()),
            (70, &["music.exe".to_owned()][..])
        );
        let rule =
            |program: &str, when, then, what: &str| Rule { program: program.into(), when, then, what: what.into() };
        let game = rule("game.exe", Condition::FullScreen, Action::Stop, "");
        assert_eq!(settings.rules, [game, rule("code.exe", Condition::Focused, Action::Playlist, "Calm")]);
        let hotkey = |keys: &str, action, what: &str| Hotkey { keys: keys.into(), action, what: what.into() };
        let wallpaper = hotkey("Shift+F1", Task::Wallpaper, r"D:\a.mp4");
        assert_eq!(settings.hotkeys, [hotkey("Ctrl+Alt+P", Task::Pause, ""), wallpaper]);

        let desktop = &settings.desktop;
        assert_eq!((desktop.layout, desktop.all.playlist.as_str()), (Layout::Clone, UNNAMED));
        assert_eq!(desktop.screens[r"\\?\DISPLAY#A#1"].wallpaper, r"D:\b.mp4");
        assert_eq!(desktop.screens.len(), 1);
        let list = &settings.playlists[UNNAMED];
        assert_eq!((list.minutes, list.order, list.transition.effects.len()), (90, Order::Sorted, 0));
        let calm = &settings.playlists["Calm"];
        assert_eq!(
            (calm.items.as_slice(), calm.night.as_slice()),
            (&[r"D:\a.mp4".into()][..], &[r"D:\b.mp4".into()][..])
        );
        assert_eq!((calm.daylight.latitude, calm.daylight.sunrise), (51.0, Clock(400)));
        assert_eq!(settings.wallpapers[r"D:\a.mp4"]["volume"], Value::Number(20.0));
        assert_eq!(settings.library.pages, ["https://example.com/"]);
        assert_eq!(Settings::from_toml(&settings.to_toml()), Ok(settings));
    }

    #[test]
    fn divides_the_day() {
        assert_eq!(starts(&[None, None, None, None]), [0, 360, 720, 1080].map(Clock));
        assert_eq!(starts(&[Some(0.5), None, None]), [0, 720, 1080].map(Clock));
        assert_eq!(starts(&[]), []);
    }
}
