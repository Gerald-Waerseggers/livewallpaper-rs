//! Decides what is shown where, and has it shown.
//!
//! The settings say what each display shows. Playlists change that from time to time, and rules decide whether the
//! wallpapers have to be quiet, stand still or go away. A new wallpaper is loaded behind the one that is shown, and
//! only takes its place once its first picture is there.

use crate::arrangement::{self, Place};
use crate::display::Display;
use crate::library::{self, Library};
use crate::playlist::{Cause, Now};
use crate::project::{Kind, Project};
use crate::quality::Quality;
use crate::random::Random;
use crate::rules::{self, Activity, Situation};
use crate::settings::{Action, Arrangement, Settings, Transition, Values};
use crate::show::stage::SpotKind;
use crate::show::{Command, Folders, News, Options, Order, Show, leave};
use crate::state::{ALL, State};
use crate::{Result, log};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::POINT;

/// How long to wait before a wallpaper that does not work is tried again. This gets longer each time.
const PATIENCE: Duration = Duration::from_secs(5);
const MOST_PATIENCE: Duration = Duration::from_secs(300);

/// A show as far as it matters here.
pub trait Performance {
    fn send(&self, command: Command);
    fn is_over(&self) -> bool;
}

impl Performance for Show {
    fn send(&self, command: Command) {
        Show::send(self, command);
    }

    fn is_over(&self) -> bool {
        Show::is_over(self)
    }
}

/// Starts a show. The number comes back with everything that it has to say.
pub type Start = Box<dyn FnMut(Order, u64) -> Result<Box<dyn Performance>>>;

pub struct Conductor {
    settings: Settings,
    library: Library,
    displays: Vec<Display>,
    slots: Vec<Slot>,
    /// Shows that are about to end.
    leaving: Vec<Box<dyn Performance>>,
    pub state: State,
    /// What other programs do.
    situation: Situation,
    failures: HashMap<String, Failure>,
    projects: HashMap<String, Project>,
    start: Start,
    next_number: u64,
    random: Random,
    folders: Folders,
    /// Whether it is about the desktop or about something else, such as a screen saver.
    kind: SpotKind,
}

/// A place on the screen with what is there.
struct Slot {
    place: Place,
    shown: Option<Act>,
    coming: Option<Act>,
    activity: Activity,
}

/// A wallpaper that is shown or loaded, and what it was told.
struct Act {
    number: u64,
    name: String,
    place: Place,
    values: Values,
    quality: Quality,
    options: Told,
    /// How it takes the place of the one before.
    transition: leave::Transition,
    performance: Box<dyn Performance>,
    started: Instant,
}

/// The options that can change while a wallpaper is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Told {
    fps: u32,
    muted: bool,
    paused: bool,
    repeat: bool,
}

struct Failure {
    count: u32,
    until: Instant,
}

/// Which wallpaper an entry of the settings shows, and what comes with it.
struct Choice {
    name: String,
    transition: Transition,
    repeat: bool,
}

impl Conductor {
    pub fn new(
        settings: Settings,
        state: State,
        folders: Folders,
        displays: Vec<Display>,
        kind: SpotKind,
        start: Start,
    ) -> Self {
        let library = Library::find(&settings.library);
        let mut conductor = Self {
            settings: Settings::default(),
            library,
            displays,
            slots: Vec::new(),
            leaving: Vec::new(),
            state,
            situation: Situation::default(),
            failures: HashMap::new(),
            projects: HashMap::new(),
            start,
            next_number: 0,
            random: Random::default(),
            folders,
            kind,
        };
        let crashed = std::mem::take(&mut conductor.state.loading);
        conductor.adopt(settings);
        if !crashed.is_empty() {
            let problem = "the program ended unexpectedly while it was being loaded";
            conductor.fail(&crashed, problem.to_owned());
            if let Some(failure) = conductor.failures.get_mut(&crashed) {
                failure.until += MOST_PATIENCE;
            }
        }
        conductor.update(Cause::Start);
        conductor
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn library(&self) -> &Library {
        &self.library
    }

    /// The parts of the screen that show something.
    pub fn areas(&self) -> Vec<crate::display::Area> {
        self.displays.iter().map(|display| display.area).collect()
    }

    pub fn displays(&self) -> &[Display] {
        &self.displays
    }

    /// The entry of the settings that decides what is shown at a place on the screen.
    pub fn entry_at(&self, point: POINT) -> Option<&str> {
        let is_there = |slot: &&Slot| slot.place.spots.iter().any(|spot| spot.area.contains(point));
        self.slots.iter().find(is_there).map(|slot| slot.place.entry.as_str())
    }

    /// Whether anything can be seen.
    pub fn shows_something(&self) -> bool {
        self.slots.iter().any(|slot| slot.shown.is_some())
    }

    /// What a wallpaper is called.
    pub fn title(&mut self, name: &str) -> String {
        let title = self.project(name).map(|project| project.title.clone()).unwrap_or_default();
        if title.is_empty() { name.to_owned() } else { title }
    }

    /// Takes over other settings.
    pub fn change(&mut self, settings: Settings) {
        // Whoever changes something about the wallpapers wants to see whether they work now.
        let old = &self.settings;
        let is_new = settings.desktop != old.desktop
            || settings.wallpapers != old.wallpapers
            || settings.playlists != old.playlists
            || settings.library != old.library
            || settings.quality != old.quality;
        if is_new {
            self.failures.clear();
            self.state.problems.clear();
        }
        let known: Vec<_> = old.desktop.all_screens().map(|screen| screen.wallpaper.clone()).collect();
        for screen in settings.desktop.all_screens() {
            if !screen.wallpaper.is_empty() && screen.playlist.is_empty() && !known.contains(&screen.wallpaper) {
                self.state.remember(&screen.wallpaper);
            }
        }
        self.adopt(settings);
        self.update(Cause::Time);
    }

    fn adopt(&mut self, settings: Settings) {
        if settings.library != self.settings.library || self.projects.is_empty() {
            self.library = Library::find(&settings.library);
            self.projects.clear();
        }
        self.folders.assets = self.library.assets().unwrap_or_default();
        self.settings = settings;
        let playlists = &self.settings.playlists;
        self.state.positions.retain(|position| playlists.contains_key(&position.playlist));
        for act in self.slots.iter_mut().flat_map(|slot| slot.shown.iter_mut().chain(&mut slot.coming)) {
            if let Some(project) = self.projects.get(&act.name) {
                act.set(library::values(project, &self.settings, &act.name));
            }
        }
    }

    /// Takes note of what other programs do.
    pub fn observe(&mut self, situation: Situation) {
        self.situation = situation;
        self.update(Cause::Time);
    }

    /// Takes over other displays. After a new start of the desktop, `anew` says that all windows are gone.
    pub fn rearrange(&mut self, displays: Vec<Display>, anew: bool) {
        self.displays = displays;
        if anew {
            for slot in &mut self.slots {
                self.leaving.extend(slot.clear());
            }
        }
        self.failures.clear();
        self.update(Cause::Time);
    }

    pub fn pause(&mut self, paused: bool) {
        (self.state.paused, self.state.stopped) = (paused, false);
        self.update(Cause::Time);
    }

    pub fn stop(&mut self, stopped: bool) {
        (self.state.stopped, self.state.paused) = (stopped, false);
        self.update(Cause::Time);
    }

    /// Goes on to the next wallpaper of all playlists.
    pub fn next(&mut self) {
        self.update(Cause::Wish);
    }

    /// Saves a picture of the wallpaper on the main display.
    pub fn save_picture(&self, file: PathBuf) -> bool {
        let main = self.displays.iter().find(|display| display.is_main).or(self.displays.first());
        let is_main = |slot: &&Slot| {
            main.is_some_and(|main| slot.place.spots.iter().any(|spot| spot.area.with(&main.area) == spot.area))
        };
        let slot = self.slots.iter().find(is_main).or(self.slots.first());
        let act = slot.and_then(|slot| slot.shown.as_ref());
        if let Some(act) = act {
            act.performance.send(Command::Save(file));
        }
        act.is_some()
    }

    /// Ends everything, and waits for it, but not for long.
    pub fn end(&mut self) {
        for slot in &mut self.slots {
            self.leaving.extend(slot.clear());
        }
        let end = Instant::now() + Duration::from_secs(2);
        while !self.leaving.iter().all(|show| show.is_over()) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.sweep();
        // One that hangs must not hold up the end of the program.
        std::mem::forget(std::mem::take(&mut self.leaving));
    }

    /// Lets go of shows that are over.
    pub fn sweep(&mut self) {
        self.leaving.retain(|show| !show.is_over());
    }

    /// Whether there is still something to let go of.
    pub fn is_sweeping(&self) -> bool {
        !self.leaving.is_empty()
    }

    /// Listens to what a show has to say. Returns whether another wallpaper can be seen now.
    pub fn hear(&mut self, number: u64, news: News) -> bool {
        let has = |act: &Option<Act>| act.as_ref().is_some_and(|act| act.number == number);
        let Some(index) = self.slots.iter().position(|slot| has(&slot.shown) || has(&slot.coming)) else {
            return false;
        };
        let slot = &mut self.slots[index];
        let is_coming = has(&slot.coming);
        let name = [&slot.coming, &slot.shown].into_iter().flatten().find(|act| act.number == number);
        let name = name.map(|act| act.name.clone()).unwrap_or_default();
        match news {
            News::Ready if is_coming => {
                let act = slot.coming.take();
                let transition = act.as_ref().map(|act| act.transition).unwrap_or_default();
                if let Some(old) = std::mem::replace(&mut slot.shown, act) {
                    let can_be_seen = slot.activity < Activity::Pause;
                    let transition = if can_be_seen { transition } else { leave::Transition::default() };
                    old.performance.send(Command::Leave(transition));
                    self.leaving.push(old.performance);
                }
                self.finish_loading(&name);
                self.state.problems.remove(&name);
                self.note_shown();
                return true;
            }
            News::Ready => {}
            News::Failed(problem) => {
                let act = if is_coming { slot.coming.take() } else { slot.shown.take() };
                // One that has worked for a while deserves another chance soon.
                if act.as_ref().is_some_and(|act| !is_coming && act.started.elapsed() > Duration::from_secs(60)) {
                    self.failures.remove(&name);
                }
                self.leaving.extend(act.map(|act| act.performance));
                self.finish_loading(&name);
                self.fail(&name, problem);
                self.update(Cause::Time);
            }
            News::Closed => {
                // The desktop is gone, and will be there again soon.
                let act = if is_coming { slot.coming.take() } else { slot.shown.take() };
                self.leaving.extend(act.map(|act| act.performance));
                self.finish_loading(&name);
                self.failures.insert(name, Failure { count: 0, until: Instant::now() + PATIENCE });
            }
            News::Finished => {
                let entry = slot.place.entry.clone();
                self.update_with(Cause::Time, Some((&entry, Cause::End)));
            }
            News::Problem(problem) => log(&format!("{}: {problem}", self.title(&name))),
            News::Saved(_) => {}
        }
        false
    }

    fn fail(&mut self, name: &str, problem: String) {
        let failure = self.failures.entry(name.to_owned()).or_insert(Failure { count: 0, until: Instant::now() });
        let patience = PATIENCE * 4_u32.pow(failure.count.min(4));
        failure.count += 1;
        failure.until = Instant::now() + patience.min(MOST_PATIENCE);
        if self.state.problems.get(name) != Some(&problem) {
            let title = self.title(name);
            log(&format!("{title} cannot be shown: {problem}"));
            self.state.problems.insert(name.to_owned(), problem);
        }
    }

    fn finish_loading(&mut self, name: &str) {
        if self.state.loading == name {
            self.state.loading.clear();
        }
    }

    fn is_failing(&self, name: &str) -> bool {
        self.failures.get(name).is_some_and(|failure| Instant::now() < failure.until)
    }

    /// The description of a wallpaper, which is only read once.
    fn project(&mut self, name: &str) -> Result<&Project> {
        if !self.projects.contains_key(name) {
            self.projects.insert(name.to_owned(), self.library.open(name)?);
        }
        Ok(&self.projects[name])
    }

    /// What the displays show at the moment, if no rule wants something else.
    fn arrangement(&self, show: Option<&(Action, String)>) -> Arrangement {
        let desktop = &self.settings.desktop;
        let everywhere = |screen| Arrangement {
            layout: desktop.layout,
            all: screen,
            // The displays keep what does not depend on the wallpaper.
            screens: desktop.screens.iter().map(|(id, screen)| (id.clone(), screen.without_own())).collect(),
            groups: desktop.groups.clone(),
        };
        match show {
            Some((Action::Wallpaper, name)) => {
                everywhere(crate::settings::Screen { wallpaper: name.clone(), ..crate::settings::Screen::default() })
            }
            Some((Action::Playlist, name)) => {
                everywhere(crate::settings::Screen { playlist: name.clone(), ..crate::settings::Screen::default() })
            }
            Some((Action::Profile, name)) => self.settings.profiles.get(name).unwrap_or(desktop).clone(),
            _ => desktop.clone(),
        }
    }

    /// Picks the wallpaper for an entry of the settings.
    fn choose(&mut self, arrangement: &Arrangement, entry: &str, cause: Cause, is_paused: bool) -> Option<Choice> {
        let screen = arrangement.screen(entry);
        let Some(list) = self.settings.playlists.get(&screen.playlist).filter(|list| !list.is_empty()) else {
            let transition = self.settings.program.transition.clone();
            let name = screen.wallpaper.clone();
            return (!name.is_empty()).then_some(Choice { name, transition, repeat: true });
        };
        let (list, now) = (list.clone(), Now::read(&list.daylight));
        let entry = if arrangement.screens.get(entry).is_some_and(|screen| screen.own) { entry } else { "" };
        let is_usable = |conductor: &Self, name: &str| conductor.library.has(name) && !conductor.is_failing(name);
        let (position, is_known) = self.state.position(entry, &screen.playlist);
        let mut position = position.clone();
        let cause = if is_known { cause } else { Cause::Start };
        if !(cause == Cause::Time && is_paused && !list.while_paused && !position.wallpaper.is_empty()) {
            list.go_on(&mut position, cause, &now, &mut self.random);
        }
        // What is not there any more, or does not work, is left out.
        let count = list.items.len() + list.night.len();
        for _ in 0..count {
            if is_usable(self, &position.wallpaper) {
                break;
            }
            list.go_on(&mut position, Cause::Wish, &now, &mut self.random);
        }
        let name = position.wallpaper.clone();
        *self.state.position(entry, &screen.playlist).0 = position;
        (!name.is_empty()).then_some(Choice {
            name,
            transition: list.transition,
            repeat: !list.after_video || count < 2,
        })
    }

    fn update(&mut self, cause: Cause) {
        self.update_with(cause, None);
    }

    /// Compares what is shown with what should be shown, and changes what is different. `special` has another cause for
    /// one of the entries.
    fn update_with(&mut self, cause: Cause, special: Option<(&str, Cause)>) {
        self.sweep();
        // A rule may want something else to be shown, and that can also change which places there are.
        let show = rules::judge(&self.settings, &[], &self.situation).show;
        let arrangement = self.arrangement(show.as_ref());
        let places = arrangement::places(&arrangement, &self.displays, &self.kind);
        let verdict = rules::judge(&self.settings, &places, &self.situation);
        self.arrange(places);

        let mut choices: BTreeMap<String, Option<Choice>> = BTreeMap::new();
        for index in 0..self.slots.len() {
            let wanted = if self.state.stopped {
                Activity::Stop
            } else if self.state.paused {
                Activity::Pause
            } else {
                Activity::Run
            };
            let activity = verdict.activities[index].max(wanted);
            let slot = &mut self.slots[index];
            slot.activity = activity;
            let entry = slot.place.entry.clone();
            if !choices.contains_key(&entry) {
                let cause = special.filter(|(name, _)| *name == entry).map_or(cause, |(_, cause)| cause);
                let choice = self.choose(&arrangement, &entry, cause, activity >= Activity::Pause);
                choices.insert(entry.clone(), choice);
            }
            let slot = &mut self.slots[index];
            let Some(Some(choice)) = choices.get(&entry).filter(|_| activity < Activity::Stop) else {
                self.leaving.extend(slot.clear());
                continue;
            };
            let told = Told {
                fps: self.settings.playback.fps,
                // What stands still cannot be heard anyway.
                muted: self.settings.sound.muted || slot.place.muted || activity == Activity::Mute,
                paused: activity >= Activity::Pause,
                repeat: choice.repeat,
            };
            let quality = self.settings.quality;
            let fits = |act: &Act| act.name == choice.name && act.quality == quality && act.place == slot.place;
            if slot.shown.as_ref().is_some_and(fits) {
                self.leaving.extend(slot.coming.take().map(Act::stop));
            } else if !slot.coming.as_ref().is_some_and(fits) {
                self.leaving.extend(slot.coming.take().map(Act::stop));
                self.begin(index, choice, told);
            }
            let slot = &mut self.slots[index];
            for act in slot.shown.iter_mut().chain(&mut slot.coming) {
                act.tell(told);
            }
        }
        self.note_shown();
    }

    /// Makes the slots fit the places. What is shown stays where it is until there is something better.
    fn arrange(&mut self, places: Vec<Place>) {
        if self.slots.len() == places.len() && self.slots.iter().zip(&places).all(|(slot, place)| slot.place == *place)
        {
            return;
        }
        let mut old = std::mem::take(&mut self.slots);
        for place in places {
            let same = old.iter().position(|slot| slot.place == place);
            let near = same.or_else(|| old.iter().position(|slot| slot.place.entry == place.entry));
            let (shown, coming) =
                near.map(|index| old.remove(index)).map_or((None, None), |slot| (slot.shown, slot.coming));
            self.slots.push(Slot { place, shown, coming, activity: Activity::default() });
        }
        for mut slot in old {
            self.leaving.extend(slot.clear());
        }
    }

    /// Starts to load a wallpaper.
    fn begin(&mut self, index: usize, choice: &Choice, told: Told) {
        let name = &choice.name;
        if self.is_failing(name) {
            return;
        }
        let place = self.slots[index].place.clone();
        let result = self.open(name, &place, told);
        match result {
            Ok((number, performance, values)) => {
                self.state.loading.clone_from(name);
                let act = Act {
                    number,
                    name: name.clone(),
                    place,
                    values,
                    quality: self.settings.quality,
                    options: told,
                    transition: choice.transition.pick(),
                    performance,
                    started: Instant::now(),
                };
                self.slots[index].coming = Some(act);
            }
            Err(problem) => self.fail(name, problem),
        }
    }

    fn open(&mut self, name: &str, place: &Place, told: Told) -> Result<(u64, Box<dyn Performance>, Values)> {
        let project = self.project(name)?.clone();
        if project.kind == Kind::Scene && self.folders.assets.as_os_str().is_empty() {
            return Err("scenes need the files of Wallpaper Engine, which was not found".to_owned());
        }
        let values = library::values(&project, &self.settings, name);
        let order = Order {
            project,
            values: values.clone(),
            spots: place.spots.clone(),
            refresh: place.refresh,
            options: Options {
                fps: f64::from(told.fps),
                muted: told.muted,
                paused: told.paused,
                repeat: told.repeat,
                quality: self.settings.quality,
            },
            folders: self.folders.clone(),
        };
        self.next_number += 1;
        Ok((self.next_number, (self.start)(order, self.next_number)?, values))
    }

    /// Writes down what can be seen, for the settings window.
    fn note_shown(&mut self) {
        let entry = |slot: &Slot| if slot.place.entry.is_empty() { ALL.to_owned() } else { slot.place.entry.clone() };
        let shown = self.slots.iter().filter_map(|slot| Some((entry(slot), slot.shown.as_ref()?.name.clone())));
        self.state.shown = shown.collect();
    }
}

impl Slot {
    /// Ends everything that is there.
    fn clear(&mut self) -> impl Iterator<Item = Box<dyn Performance>> + use<> {
        self.shown.take().into_iter().chain(self.coming.take()).map(Act::stop)
    }
}

impl Act {
    fn stop(self) -> Box<dyn Performance> {
        self.performance.send(Command::Stop);
        self.performance
    }

    /// Changes the values that are different.
    fn set(&mut self, values: Values) {
        let changed: Values = values
            .iter()
            .filter(|(name, value)| self.values.get(*name) != Some(value))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        if !changed.is_empty() {
            self.performance.send(Command::Set(changed));
        }
        self.values = values;
    }

    fn tell(&mut self, options: Told) {
        let last = std::mem::replace(&mut self.options, options);
        if last.fps != options.fps {
            self.performance.send(Command::Fps(f64::from(options.fps)));
        }
        if last.muted != options.muted {
            self.performance.send(Command::Mute(options.muted));
        }
        if last.repeat != options.repeat {
            self.performance.send(Command::Repeat(options.repeat));
        }
        if last.paused != options.paused {
            self.performance.send(Command::Pause(options.paused));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::Area;
    use crate::rules::{Size, Window};
    use crate::scene::value::Value;
    use crate::settings::{Change, Order as Sorting, Playlist, Screen};
    use std::cell::RefCell;
    use std::path::Path;
    use std::rc::Rc;

    /// Everything that was started and said.
    #[derive(Default)]
    struct Script(RefCell<Vec<String>>);

    struct Actor(Rc<Script>, u64);

    impl Performance for Actor {
        fn send(&self, command: Command) {
            let said = match command {
                Command::Set(values) => format!("set {}", values.keys().cloned().collect::<Vec<_>>().join(",")),
                Command::Pause(paused) => format!("pause {paused}"),
                Command::Mute(muted) => format!("mute {muted}"),
                Command::Repeat(repeat) => format!("repeat {repeat}"),
                Command::Fps(fps) => format!("fps {fps}"),
                Command::Leave(transition) => format!("leave {}", transition.seconds),
                Command::Save(_) => "save".to_owned(),
                Command::Stop => "stop".to_owned(),
            };
            self.0.0.borrow_mut().push(format!("{}: {said}", self.1));
        }

        fn is_over(&self) -> bool {
            true
        }
    }

    impl Script {
        /// What happened since the last time.
        fn take(&self) -> Vec<String> {
            self.0.take()
        }
    }

    /// Some films in a folder of their own.
    struct Films(PathBuf);

    impl Films {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("livewallpaper-rs-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            for name in ["a", "b", "c"] {
                std::fs::write(folder.join(name).with_extension("mp4"), "").unwrap();
            }
            Self(folder)
        }

        fn name(&self, name: &str) -> String {
            self.0.join(name).with_extension("mp4").to_string_lossy().into_owned()
        }

        fn settings(&self, wallpaper: &str) -> Settings {
            let mut settings = Settings::default();
            settings.desktop.all.wallpaper = self.name(wallpaper);
            settings
        }
    }

    impl Drop for Films {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn display(id: &str, left: i32) -> Display {
        let area = Area { left, top: 0, width: 1920, height: 1080 };
        let (name, device) = (id.to_owned(), id.to_owned());
        Display { id: id.to_owned(), name, device, is_main: left == 0, area, refresh: 60.0 }
    }

    fn conductor(settings: Settings, state: State, displays: Vec<Display>) -> (Conductor, Rc<Script>) {
        let script = Rc::new(Script::default());
        let for_shows = script.clone();
        let start: Start = Box::new(move |order, number| {
            let file = order.project.file.unwrap_or_default();
            let name = file.file_stem().map(Path::new).unwrap_or(Path::new("")).display().to_string();
            for_shows.0.borrow_mut().push(format!("{number}: start {name} in {}", order.spots.len()));
            Ok(Box::new(Actor(for_shows.clone(), number)))
        });
        (Conductor::new(settings, state, Folders::default(), displays, SpotKind::Desktop, start), script)
    }

    #[test]
    fn changes_the_wallpaper_when_the_next_one_is_there() {
        let films = Films::new("change");
        let (mut conductor, script) = conductor(films.settings("a"), State::default(), vec![display("one", 0)]);
        assert_eq!(script.take(), ["1: start a in 1"]);
        assert_eq!(conductor.state.loading, films.name("a"));
        assert!(conductor.hear(1, News::Ready));
        assert_eq!((conductor.state.loading.as_str(), &conductor.state.shown[ALL]), ("", &films.name("a")));

        let mut settings = films.settings("b");
        settings.playback.fps = 60;
        conductor.change(settings.clone());
        assert_eq!(script.take(), ["2: start b in 1", "1: fps 60"]);
        // The user has another idea before it is loaded.
        settings.desktop.all.wallpaper = films.name("c");
        conductor.change(settings.clone());
        assert_eq!(script.take(), ["2: stop", "3: start c in 1"]);
        assert!(!conductor.hear(2, News::Ready));
        assert!(conductor.hear(3, News::Ready));
        assert_eq!(script.take(), ["1: leave 1"]);

        let values = Values::from([("volume".to_owned(), Value::Number(10.0))]);
        settings.wallpapers.insert(films.name("c"), values);
        conductor.change(settings.clone());
        assert_eq!(script.take(), ["3: set volume"]);
        settings.wallpapers.clear();
        conductor.change(settings);
        assert_eq!(script.take(), ["3: set volume"]);
        conductor.end();
        assert_eq!(script.take(), ["3: stop"]);
    }

    #[test]
    fn goes_through_playlists() {
        let films = Films::new("list");
        let mut settings = Settings::default();
        settings.desktop.all.playlist = "Films".to_owned();
        let items = ["a", "gone", "b"].map(|name| films.name(name)).to_vec();
        let list =
            Playlist { items, order: Sorting::Sorted, change: Change::Never, after_video: true, ..Playlist::default() };
        settings.playlists.insert("Films".to_owned(), list);
        let (mut conductor, script) = conductor(settings.clone(), State::default(), vec![display("one", 0)]);
        assert_eq!(script.take(), ["1: start a in 1"]);
        conductor.hear(1, News::Ready);
        conductor.hear(1, News::Finished);
        assert_eq!(script.take(), ["2: start b in 1"]);
        // It does not work, so the next one has its turn, which is the one that is still there.
        conductor.hear(2, News::Failed("broken".to_owned()));
        assert_eq!(script.take(), Vec::<String>::new());
        assert!(conductor.state.problems[&films.name("b")].contains("broken"));
        conductor.next();
        assert_eq!(script.take(), Vec::<String>::new());
        // After a change of the settings it gets another chance.
        settings.playlists.get_mut("Films").unwrap().after_video = false;
        conductor.change(settings);
        assert_eq!(script.take(), ["1: repeat true"]);
        conductor.next();
        assert_eq!(script.take(), ["3: start b in 1"]);
    }

    #[test]
    fn makes_room_for_other_programs() {
        let films = Films::new("room");
        let mut settings = films.settings("a");
        settings
            .desktop
            .screens
            .insert("two".to_owned(), Screen { own: true, wallpaper: films.name("b"), ..Screen::default() });
        let displays = vec![display("one", 0), display("two", 1920)];
        let (mut conductor, script) = conductor(settings.clone(), State::default(), displays.clone());
        assert_eq!(script.take(), ["1: start a in 1", "2: start b in 1"]);
        conductor.hear(1, News::Ready);
        conductor.hear(2, News::Ready);
        let window = |area, size| Window { process: 1, area, size, is_focused: false, is_solid: true };
        let windows = vec![window(displays[1].area, Size::Maximized)];
        conductor.observe(Situation { windows, ..Situation::default() });
        assert_eq!(script.take(), ["2: pause true"]);
        settings.playback.maximized = crate::settings::Reaction::Stop;
        conductor.change(settings);
        assert_eq!(script.take(), ["2: stop"]);
        conductor.observe(Situation::default());
        assert_eq!(script.take(), ["3: start b in 1"]);
        conductor.hear(3, News::Ready);
        conductor.pause(true);
        assert_eq!(script.take(), ["1: pause true", "3: pause true"]);
        conductor.stop(true);
        assert_eq!(script.take(), ["1: stop", "3: stop"]);
        conductor.pause(false);
        assert_eq!(script.take(), ["4: start a in 1", "5: start b in 1"]);
    }

    #[test]
    fn follows_the_displays() {
        let films = Films::new("displays");
        let (mut conductor, script) = conductor(films.settings("a"), State::default(), vec![display("one", 0)]);
        conductor.hear(1, News::Ready);
        script.take();
        let both = vec![display("one", 0), display("two", 1920)];
        conductor.rearrange(both.clone(), false);
        assert_eq!(script.take(), ["2: start a in 2"]);
        conductor.hear(2, News::Ready);
        assert_eq!(script.take(), ["1: leave 1"]);
        conductor.rearrange(both, true);
        assert_eq!(script.take(), ["2: stop", "3: start a in 2"]);
        conductor.rearrange(Vec::new(), false);
        assert_eq!(script.take(), ["3: stop"]);
    }

    #[test]
    fn leaves_out_what_crashed_the_program() {
        let films = Films::new("crash");
        let state = State { loading: films.name("a"), ..State::default() };
        let (conductor, script) = conductor(films.settings("a"), state, vec![display("one", 0)]);
        assert!(script.take().is_empty() && conductor.state.loading.is_empty());
        assert_eq!(conductor.state.problems.len(), 1);
    }

    #[test]
    fn shows_what_a_rule_wants() {
        use crate::settings::{Condition, Rule};
        let films = Films::new("rule");
        let mut settings = films.settings("a");
        let rule = |then, what| Rule { program: "game".to_owned(), when: Condition::Running, then, what };
        settings.rules.push(rule(Action::Wallpaper, films.name("b")));
        let (mut conductor, script) = conductor(settings, State::default(), vec![display("one", 0)]);
        conductor.hear(1, News::Ready);
        script.take();
        let running = std::collections::HashSet::from(["game.exe".to_owned()]);
        conductor.observe(Situation { running, ..Situation::default() });
        assert_eq!(script.take(), ["2: start b in 1"]);
        conductor.observe(Situation::default());
        assert_eq!(script.take(), ["2: stop"]);
    }
}
