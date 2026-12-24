//! The running program: a hidden window that hears about everything that matters, and has the [`Conductor`] react.
//!
//! The wallpapers have threads of their own. Everything else happens on this one, one thing after the other. Windows
//! may tell the window about something while the program is still busy with something else, so what happens is put in
//! a queue first.

use crate::conductor::{Conductor, Start};
use crate::display;
use crate::hotkeys::Hotkeys;
use crate::icons::Icons;
use crate::rules::{Eyes, Known};
use crate::settings::{Priority, Settings, Source, Task};
use crate::show::stage::SpotKind;
use crate::show::{Folders, News, Show};
use crate::state::{self, State};
use crate::tray::{self, Entry, Touch};
use crate::wish::Wish;
use crate::{Result, audio, backdrop, local_time, log, media};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{POWERBROADCAST_SETTING, RegisterPowerSettingNotification};
use windows::Win32::System::RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification};
use windows::Win32::System::SystemServices::{GUID_ACDC_POWER_SOURCE, GUID_CONSOLE_DISPLAY_STATE};
use windows::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, NORMAL_PRIORITY_CLASS, OpenProcess, PROCESS_SYNCHRONIZE,
    SetPriorityClass, WaitForSingleObject,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::Shell::{FOLDERID_Pictures, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Owned, PCWSTR, w};

const CLASS: PCWSTR = w!("livewallpaper-rs");

/// The message that says that a wallpaper has something to say, or that there are other settings.
const NEWS: u32 = WM_APP + 1;

// The timers.
/// To look at what other programs do, and what time it is.
const LOOK: usize = 1;
/// The same, but once and soon, because another program has just done something.
const SOON: usize = 2;
/// The displays are different, and there are no more changes for a moment.
const DISPLAYS: usize = 3;
/// A new wallpaper has been there for long enough to take its picture.
const PICTURE: usize = 4;

/// How often to look, in milliseconds. While nobody can see anything, that is less often.
const OFTEN: u32 = 500;
const RARELY: u32 = 3000;

enum Event {
    News,
    Look,
    Displays,
    Picture,
    /// The Explorer has started anew.
    Taskbar,
    Hotkey(usize),
    Wish(Wish),
    /// The displays were switched on or off.
    Asleep(bool),
    Locked(bool),
    Battery(bool),
    End,
}

struct Host {
    window: HWND,
    /// The file with the settings, if there can be one.
    file: Option<PathBuf>,
    /// The folder for everything else.
    folder: Option<PathBuf>,
    /// What the file with the state has.
    saved: State,
    conductor: Conductor,
    eyes: Eyes,
    known: Known,
    hotkeys: Hotkeys,
    icons: Icons,
    /// The wallpaper that Windows has the last picture of.
    pictured: String,
    news: Receiver<(u64, News)>,
    changes: Receiver<Settings>,
}

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
    static QUEUE: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
    static WINDOW: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static NEW_TASKBAR: Cell<u32> = const { Cell::new(0) };
}

/// Shows wallpapers until somebody ends the program. `wish` is what it does first.
pub fn run(file: Option<PathBuf>, wish: Option<Wish>) -> Result<()> {
    let failed = |error: windows::core::Error| format!("Could not start: {error}");
    let window = open_window().map_err(failed)?;
    let host = Host::new(window, file);
    HOST.with(|place| *place.borrow_mut() = Some(host));
    unsafe {
        // Windows tells right away how these are.
        for setting in [GUID_CONSOLE_DISPLAY_STATE, GUID_ACDC_POWER_SOURCE] {
            _ = RegisterPowerSettingNotification(window.into(), &setting, DEVICE_NOTIFY_WINDOW_HANDLE);
        }
        _ = WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION);
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        _ = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, None, Some(notice), 0, 0, flags);
        tray::show(window);
        handle(Event::Look);
        wish.into_iter().for_each(|wish| handle(Event::Wish(wish)));

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

fn open_window() -> windows::core::Result<HWND> {
    unsafe {
        _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        NEW_TASKBAR.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_procedure),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        let (extended, plain) = (WINDOW_EX_STYLE::default(), WINDOW_STYLE::default());
        let window = CreateWindowExW(extended, CLASS, CLASS, plain, 0, 0, 0, 0, None, None, Some(instance), None)?;
        WINDOW.set(window);
        Ok(window)
    }
}

/// Deals with something, and with everything that comes up in the meantime.
fn handle(event: Event) {
    QUEUE.with(|queue| queue.borrow_mut().push_back(event));
    HOST.with(|host| {
        // If the program is busy, it comes back to the queue by itself.
        let Ok(mut host) = host.try_borrow_mut() else { return };
        while let Some(event) = QUEUE.with(|queue| queue.borrow_mut().pop_front()) {
            let is_end = matches!(event, Event::End);
            if let Some(host) = &mut *host {
                host.react(event);
                host.keep();
            }
            if is_end {
                *host = None;
            }
        }
    });
}

unsafe extern "system" fn window_procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        NEWS => handle(Event::News),
        WM_TIMER => {
            if wparam.0 != LOOK {
                _ = unsafe { KillTimer(Some(window), wparam.0) };
            }
            match wparam.0 {
                DISPLAYS => handle(Event::Displays),
                PICTURE => handle(Event::Picture),
                _ => handle(Event::Look),
            }
        }
        WM_HOTKEY => handle(Event::Hotkey(wparam.0)),
        WM_COPYDATA => {
            let wish = unsafe { Wish::receive(lparam) };
            let is_known = wish.is_some();
            wish.into_iter().for_each(|wish| handle(Event::Wish(wish)));
            return LRESULT(is_known.into());
        }
        tray::MESSAGE => match Touch::read(lparam.0) {
            Some(Touch::Click) => handle(Event::Wish(Wish::new(Task::Settings, ""))),
            Some(Touch::Menu) => {
                let entries = HOST.with(|host| host.try_borrow_mut().ok()?.as_mut().map(Host::menu));
                if let Some(wish) = entries.and_then(|entries| tray::ask(window, &entries)) {
                    handle(Event::Wish(wish));
                }
            }
            None => {}
        },
        WM_DISPLAYCHANGE => _ = unsafe { SetTimer(Some(window), DISPLAYS, 700, None) },
        WM_POWERBROADCAST => {
            if wparam.0 as u32 == PBT_POWERSETTINGCHANGE
                && let Some(setting) = unsafe { (lparam.0 as *const POWERBROADCAST_SETTING).as_ref() }
            {
                match setting.PowerSetting {
                    // 0 stands for off, and 2 for dark.
                    GUID_CONSOLE_DISPLAY_STATE => handle(Event::Asleep(setting.Data[0] == 0)),
                    GUID_ACDC_POWER_SOURCE => handle(Event::Battery(setting.Data[0] != 0)),
                    _ => {}
                }
            }
            return LRESULT(1);
        }
        WM_WTSSESSION_CHANGE => match wparam.0 as u32 {
            WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => handle(Event::Locked(true)),
            WTS_SESSION_UNLOCK | WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT => handle(Event::Locked(false)),
            _ => {}
        },
        // The PC shuts down or the user signs out. Windows ends the program once this returns.
        WM_ENDSESSION if wparam.0 != 0 => handle(Event::End),
        WM_CLOSE => {
            handle(Event::End);
            _ = unsafe { DestroyWindow(window) };
        }
        WM_DESTROY => {
            tray::hide(window);
            unsafe { PostQuitMessage(0) };
        }
        _ if message == NEW_TASKBAR.get() => handle(Event::Taskbar),
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    LRESULT(0)
}

/// Hears about other programs.
unsafe extern "system" fn notice(_: HWINEVENTHOOK, event: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    let matters = matches!(
        event,
        EVENT_SYSTEM_FOREGROUND
            | EVENT_SYSTEM_MOVESIZEEND
            | EVENT_SYSTEM_SWITCHSTART
            | EVENT_SYSTEM_SWITCHEND
            | EVENT_SYSTEM_MINIMIZESTART
            | EVENT_SYSTEM_MINIMIZEEND
    );
    if matters {
        // Often there are several at once.
        _ = unsafe { SetTimer(Some(WINDOW.get()), SOON, 50, None) };
    }
}

impl Host {
    fn new(window: HWND, file: Option<PathBuf>) -> Self {
        let address = window.0 as isize;
        let wake = move || _ = unsafe { PostMessageW(Some(HWND(address as _)), NEWS, WPARAM(0), LPARAM(0)) };
        let (tell, news) = channel();
        let start: Start = Box::new(move |order, number| {
            let tell = tell.clone();
            let show = Show::start(order, move |news| {
                if tell.send((number, news)).is_ok() {
                    wake();
                }
            })?;
            Ok(Box::new(show))
        });

        let (sender, changes) = channel();
        let mut source = file.clone().map(Source::new);
        let settings = match source.as_mut().and_then(Source::changed) {
            Some(Ok(settings)) => settings,
            Some(Err(problem)) => {
                log(&format!("{problem}. Using the default settings."));
                Settings::default()
            }
            None => Settings::default(),
        };
        if let Some(source) = source {
            let work = move || follow(source, |settings| sender.send(settings).is_ok().then(wake).is_some());
            std::thread::spawn(work);
        }

        let folder = state::folder(file.as_deref());
        let state = state::file(file.as_deref()).map(|file| State::load(&file)).unwrap_or_default();
        let in_folder = |name: &str| folder.as_ref().map(|folder| folder.join(name));
        let folders = Folders { cache: in_folder("shaders"), storage: in_folder("storage"), ..Folders::default() };
        let conductor =
            Conductor::new(settings.clone(), state.clone(), folders, display::all(), SpotKind::Desktop, start);
        let mut host = Self {
            window,
            file,
            folder,
            saved: state,
            conductor,
            eyes: Eyes::default(),
            known: Known::default(),
            hotkeys: Hotkeys::new(window),
            icons: Icons::default(),
            pictured: String::new(),
            news,
            changes,
        };
        host.set_up(&settings);
        host.keep();
        host.look_often();
        host
    }

    /// Does everything that the settings say, apart from the wallpapers.
    fn set_up(&mut self, settings: &Settings) {
        audio::set(settings.sound.for_listeners());
        media::set(settings.media.for_listeners());
        for problem in self.hotkeys.set(&settings.hotkeys) {
            log(&problem);
        }
        self.icons.set_opacity(settings.program.icon_opacity);
        let class = match settings.program.priority {
            Priority::Normal => NORMAL_PRIORITY_CLASS,
            Priority::Low => BELOW_NORMAL_PRIORITY_CLASS,
        };
        _ = unsafe { SetPriorityClass(GetCurrentProcess(), class) };
        self.lend_pictures(settings);
    }

    /// Takes over other settings.
    fn change(&mut self, settings: Settings) {
        let old = self.conductor.settings();
        if settings == *old {
            return;
        }
        if settings.sound != old.sound
            || settings.media != old.media
            || settings.hotkeys != old.hotkeys
            || settings.program != old.program
        {
            self.set_up(&settings);
        }
        self.conductor.change(settings);
    }

    /// Changes the settings here and in the file.
    fn edit(&mut self, change: impl Fn(&mut Settings)) {
        let mut settings = self.conductor.settings().clone();
        change(&mut settings);
        self.change(settings);
        if let Some(Err(problem)) = self.file.as_ref().map(|file| Settings::change(file, change)) {
            log(&problem);
        }
    }

    fn react(&mut self, event: Event) {
        match event {
            Event::News => {
                while let Ok((number, news)) = self.news.try_recv() {
                    if let News::Saved(file) = &news {
                        self.use_picture(file);
                    }
                    if self.conductor.hear(number, news) {
                        // Many scenes begin with something that is over after a while.
                        _ = unsafe { SetTimer(Some(self.window), PICTURE, 5000, None) };
                    }
                }
                if let Some(settings) = self.changes.try_iter().last() {
                    self.change(settings);
                }
            }
            Event::Look => {
                let areas = self.conductor.areas();
                let settings = self.conductor.settings();
                let situation = self.eyes.look(settings, &areas, self.known, Instant::now());
                self.conductor.observe(situation);
            }
            Event::Displays => {
                let displays = display::all();
                if self.conductor.displays() != displays {
                    self.conductor.rearrange(displays, false);
                }
            }
            Event::Picture => self.take_picture(),
            Event::Taskbar => {
                tray::show(self.window);
                self.icons.repeat();
                self.conductor.rearrange(display::all(), true);
            }
            Event::Hotkey(number) => {
                let wish = self.conductor.settings().hotkeys.get(number).map(Wish::from);
                wish.into_iter().for_each(|wish| self.grant(wish));
            }
            Event::Wish(wish) => self.grant(wish),
            Event::Asleep(is_asleep) => {
                self.known.is_asleep = is_asleep;
                self.look_often();
            }
            Event::Locked(is_locked) => {
                self.known.is_locked = is_locked;
                self.look_often();
            }
            Event::Battery(on_battery) => {
                self.known.on_battery = on_battery;
                self.react(Event::Look);
            }
            Event::End => {
                self.conductor.end();
                self.conductor.state.loading.clear();
            }
        }
    }

    /// Looks right now, and sets how often to look from now on.
    fn look_often(&mut self) {
        let pause = if self.known.is_asleep || self.known.is_locked { RARELY } else { OFTEN };
        // The processor may sleep a bit longer if it can do several things at once then.
        _ = unsafe { SetCoalescableTimer(Some(self.window), LOOK, pause, None, pause / 10) };
        self.react(Event::Look);
    }

    /// Writes down the state if it is different.
    fn keep(&mut self) {
        if self.saved == self.conductor.state {
            return;
        }
        self.saved = self.conductor.state.clone();
        if let Some(Err(problem)) = state::file(self.file.as_deref()).map(|file| self.saved.save(&file)) {
            log(&problem);
        }
    }

    /// Does what somebody wants.
    fn grant(&mut self, wish: Wish) {
        let Wish { task, what, on, display } = wish;
        match task {
            Task::Pause => self.conductor.pause(on.unwrap_or(!self.conductor.state.paused)),
            Task::Stop => self.conductor.stop(on.unwrap_or(!self.conductor.state.stopped)),
            Task::Next => self.conductor.next(),
            Task::Mute => {
                let muted = on.unwrap_or(!self.conductor.settings().sound.muted);
                self.edit(|settings| settings.sound.muted = muted);
            }
            Task::Listen => {
                let listens = on.unwrap_or(!self.conductor.settings().sound.listens);
                self.edit(|settings| settings.sound.listens = listens);
            }
            Task::Icons => self.icons.hide(on.unwrap_or(!self.icons.is_hidden())),
            Task::Wallpaper | Task::Playlist => {
                let what = match task {
                    Task::Wallpaper => self.conductor.library().name(Path::new(&what)),
                    _ => what,
                };
                let entry = self.entry(&display);
                self.edit(|settings| {
                    let desktop = &mut settings.desktop;
                    let screen = match &entry {
                        Some(entry) => desktop.screens.entry(entry.clone()).or_default(),
                        None => &mut desktop.all,
                    };
                    screen.own = entry.is_some();
                    let (wallpaper, playlist) = (&mut screen.wallpaper, &mut screen.playlist);
                    (*wallpaper, *playlist) = match task {
                        Task::Wallpaper => (what.clone(), String::new()),
                        _ => (String::new(), what.clone()),
                    };
                });
            }
            Task::Profile => self.edit(|settings| {
                if let Some(profile) = settings.profiles.get(&what) {
                    settings.desktop = profile.clone();
                }
            }),
            Task::Screenshot => {
                let file = if what.is_empty() { self.name_screenshot() } else { Ok(PathBuf::from(what)) };
                match file {
                    Ok(file) => _ = self.conductor.save_picture(file),
                    Err(problem) => log(&problem),
                }
            }
            Task::Settings | Task::ScreenSaver => {
                let result = match task {
                    Task::Settings => open_settings(self.file.as_deref()),
                    _ => start("livewallpaper-rs.exe", self.file.as_deref(), &["/s"]),
                };
                result.err().into_iter().for_each(|problem| log(&problem));
            }
            Task::Quit => _ = unsafe { PostMessageW(Some(self.window), WM_CLOSE, WPARAM(0), LPARAM(0)) },
        }
    }

    /// The entry of the settings that belongs to a display, or to the one with the mouse. `None` is the one that all
    /// displays share.
    fn entry(&self, display: &str) -> Option<String> {
        if display.is_empty() {
            let mut cursor = POINT::default();
            _ = unsafe { GetCursorPos(&mut cursor) };
            return self.conductor.entry_at(cursor).filter(|entry| !entry.is_empty()).map(str::to_owned);
        }
        let displays = self.conductor.displays();
        let number = display.parse::<usize>().ok().and_then(|number| number.checked_sub(1));
        let known = number.and_then(|number| displays.get(number));
        known.map_or_else(|| Some(display.to_owned()), |display| Some(display.id.clone()))
    }

    /// What the icon next to the clock offers.
    fn menu(&mut self) -> Vec<Entry> {
        let choice = |label: &str, wish, is_checked| Entry::Choice { label: label.to_owned(), wish, is_checked };
        let plain = |task: Task| Wish::new(task, "");
        let settings = self.conductor.settings().clone();
        let State { paused, stopped, recent, .. } = self.conductor.state.clone();
        let mut entries = vec![choice("Settings", plain(Task::Settings), false), Entry::Line];
        let has_list = |screen: &crate::settings::Screen| !screen.playlist.is_empty();
        if settings.desktop.all_screens().any(has_list) {
            entries.push(choice("Next wallpaper", plain(Task::Next), false));
        }
        entries.extend([
            choice("Pause", plain(Task::Pause), paused),
            choice("Stop and free the memory", plain(Task::Stop), stopped),
            choice("Mute", plain(Task::Mute), settings.sound.muted),
            Entry::Line,
        ]);
        let names: Vec<_> = recent.iter().map(|name| (self.conductor.title(name), name)).collect();
        let desktop = &settings.desktop;
        let more = |label: &str, entries: Vec<Entry>| {
            (!entries.is_empty()).then(|| Entry::More { label: label.to_owned(), entries })
        };
        let recent = names.iter().map(|(title, name)| {
            choice(
                title,
                Wish::new(Task::Wallpaper, name),
                desktop.all_screens().any(|screen| screen.wallpaper == **name),
            )
        });
        let playlists = settings.playlists.keys().map(|name| {
            choice(name, Wish::new(Task::Playlist, name), desktop.all_screens().any(|screen| screen.playlist == *name))
        });
        let profiles = settings
            .profiles
            .iter()
            .map(|(name, profile)| choice(name, Wish::new(Task::Profile, name), profile == desktop));
        let more = [
            more("Last wallpapers", recent.collect()),
            more("Playlists", playlists.collect()),
            more("Profiles", profiles.collect()),
        ];
        entries.extend(more.into_iter().flatten());
        entries.extend([
            Entry::Line,
            choice("Hide the icons on the desktop", plain(Task::Icons), self.icons.is_hidden()),
            choice("Take a screenshot", plain(Task::Screenshot), false),
            Entry::Line,
            choice("Quit", plain(Task::Quit), false),
        ]);
        entries
    }

    /// A file in the folder with the user's pictures.
    fn name_screenshot(&mut self) -> Result<PathBuf> {
        let shown = self.conductor.state.shown.values().next().cloned().unwrap_or_default();
        let title = self.conductor.title(&shown);
        let is_fine = |letter: &char| !r#"\/:*?"<>|"#.contains(*letter) && !letter.is_control();
        let title: String = title.chars().filter(is_fine).take(80).collect();
        let folder = unsafe {
            let path = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None);
            let path = path.map_err(|error| format!("There is no folder for pictures: {error}"))?;
            let folder = PathBuf::from(String::from_utf16_lossy(path.as_wide()));
            CoTaskMemFree(Some(path.0.cast()));
            folder.join("Live wallpapers")
        };
        std::fs::create_dir_all(&folder).map_err(|error| format!("Could not make {}: {error}", folder.display()))?;
        Ok(folder.join(format!("{} {}.png", title.trim(), local_time().replace(':', "."))))
    }

    /// Has a picture taken for Windows, if it is meant to have one of the wallpaper that is shown now.
    fn take_picture(&mut self) {
        let program = &self.conductor.settings().program;
        let shown = self.conductor.state.shown.values().next().cloned().unwrap_or_default();
        if !(program.lock_screen || program.windows_wallpaper) || shown == self.pictured {
            return;
        }
        let Some(folder) = &self.folder else { return };
        match backdrop::next_file(folder) {
            Ok(file) => {
                if self.conductor.save_picture(file) {
                    self.pictured = shown;
                }
            }
            Err(problem) => log(&problem),
        }
    }

    /// Does what a new picture was taken for.
    fn use_picture(&mut self, picture: &Path) {
        if picture.parent() != self.folder.as_deref() {
            let name = picture.file_name().unwrap_or_default().to_string_lossy();
            let folder = picture.parent().unwrap_or(picture).display();
            return tray::say(self.window, "Screenshot", &format!("{name} is in {folder}."));
        }
        let program = self.conductor.settings().program.clone();
        let mut results = Vec::new();
        if program.windows_wallpaper {
            results.push(backdrop::show_on_desktop(picture));
        }
        if program.lock_screen {
            results.push(backdrop::show_on_lock_screen(picture));
        }
        results.into_iter().filter_map(Result::err).for_each(|problem| log(&problem));
    }

    /// Remembers which pictures Windows has before it gets others, and gives them back when it is not meant to have
    /// the others any more.
    fn lend_pictures(&mut self, settings: &Settings) {
        let has = |on: bool, old: &str| (on, !old.is_empty());
        let state = &mut self.conductor.state;
        let name = |path: Option<PathBuf>| path.map(|path| path.to_string_lossy().into_owned()).unwrap_or_default();
        let mut results = Vec::new();
        match has(settings.program.windows_wallpaper, &state.old_desktop) {
            (true, false) => (state.old_desktop, self.pictured) = (name(backdrop::on_desktop()), String::new()),
            (false, true) => results.push(give_back(&mut state.old_desktop, backdrop::show_on_desktop)),
            _ => {}
        }
        match has(settings.program.lock_screen, &state.old_lock_screen) {
            (true, false) => (state.old_lock_screen, self.pictured) = (name(backdrop::on_lock_screen()), String::new()),
            (false, true) => results.push(give_back(&mut state.old_lock_screen, backdrop::show_on_lock_screen)),
            _ => {}
        }
        results.into_iter().filter_map(Result::err).for_each(|problem| log(&problem));
        if self.pictured.is_empty() && (settings.program.windows_wallpaper || settings.program.lock_screen) {
            _ = unsafe { SetTimer(Some(self.window), PICTURE, 5000, None) };
        }
    }
}

/// Starts one of the programs that are next to this one.
fn start(name: &str, settings: Option<&Path>, arguments: &[&str]) -> Result<()> {
    let program = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut command = Command::new(program.with_file_name(name));
    if let Some(settings) = settings {
        command.arg("--settings").arg(settings);
    }
    command.args(arguments).spawn().map(drop).map_err(|error| format!("Could not start {name}: {error}"))
}

/// Opens the settings window. If there is one already, it comes to the front.
pub fn open_settings(settings: Option<&Path>) -> Result<()> {
    start("livewallpaper-rs-settings.exe", settings, &[])
}

/// Shows an old picture again, if it is still there.
fn give_back(old: &mut String, show: fn(&Path) -> Result<()>) -> Result<()> {
    let path = PathBuf::from(std::mem::take(old));
    if path.is_file() { show(&path) } else { Ok(()) }
}

/// Tells about changes of the settings, until nobody wants to know any more.
fn follow(mut source: Source, tell: impl Fn(Settings) -> bool) {
    let mut last_problem = String::new();
    loop {
        source.wait();
        match source.changed() {
            Some(Ok(settings)) => {
                last_problem.clear();
                if !tell(settings) {
                    return;
                }
            }
            Some(Err(problem)) if problem != last_problem => {
                log(&format!("{problem}. Keeping the settings in use."));
                last_problem = problem;
            }
            Some(Err(_)) | None => {}
        }
    }
}

/// The copy of this program that is running, if there is one.
pub struct Running(HWND);

impl Running {
    pub fn find() -> Option<Self> {
        unsafe { FindWindowW(CLASS, None) }.ok().map(Self)
    }

    pub fn tell(&self, wish: &Wish) -> bool {
        // It may open a window, which may come to the front then.
        let mut id = 0;
        unsafe {
            GetWindowThreadProcessId(self.0, Some(&mut id));
            _ = AllowSetForegroundWindow(id);
        }
        wish.send(self.0)
    }

    /// Asks it to stop, and returns whether it has.
    pub fn stop(&self) -> bool {
        unsafe {
            let mut id = 0;
            GetWindowThreadProcessId(self.0, Some(&mut id));
            let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, id) else { return false };
            let process = Owned::new(process);
            _ = PostMessageW(Some(self.0), WM_CLOSE, WPARAM(0), LPARAM(0));
            WaitForSingleObject(*process, 10_000) == WAIT_OBJECT_0
        }
    }
}
