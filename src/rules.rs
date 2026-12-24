//! What other programs do, and what that means for the wallpapers.

use crate::arrangement::Place;
use crate::audio;
use crate::display::Area;
use crate::settings::{Action, Condition, Reaction, Rule, Settings};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3, IDXGIFactory1,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Interface, Owned, PWSTR};

/// What a wallpaper does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Activity {
    #[default]
    Run,
    /// It moves, but nobody can hear it.
    Mute,
    Pause,
    /// It is not there at all.
    Stop,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Size {
    #[default]
    Normal,
    Maximized,
    FullScreen,
}

/// A window of another program that can be seen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Window {
    pub process: u32,
    pub area: Area,
    pub size: Size,
    pub is_focused: bool,
    /// Whether nothing behind it can be seen.
    pub is_solid: bool,
}

/// Everything that rules can ask for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Situation {
    pub windows: Vec<Window>,
    /// The part of the screen that belongs to the taskbar and the like.
    pub bars: Vec<Area>,
    /// The names of programs in small letters, for those that have windows or play something.
    pub names: HashMap<u32, String>,
    /// The names of all programs that run. They are only looked up if a rule asks for them.
    pub running: HashSet<String>,
    /// The programs that play something. They are only looked up if somebody asks for them.
    pub loud: Vec<u32>,
    /// The displays are off.
    pub is_asleep: bool,
    /// Nobody can see the desktop, because the user is away.
    pub is_locked: bool,
    pub on_battery: bool,
    /// The user changes windows with Alt+Tab.
    pub is_switching: bool,
    /// Other programs need the memory of the graphics card.
    pub lacks_memory: bool,
}

/// What follows from a situation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Verdict {
    /// For each of the places.
    pub activities: Vec<Activity>,
    /// What a rule wants to be shown instead of everything else.
    pub show: Option<(Action, String)>,
}

impl Reaction {
    /// What it means for the wallpapers, and whether for all of them.
    fn activity(self) -> (Activity, bool) {
        match self {
            Self::Run => (Activity::Run, false),
            Self::Mute => (Activity::Mute, true),
            Self::Pause => (Activity::Pause, false),
            Self::PauseAll => (Activity::Pause, true),
            Self::Stop => (Activity::Stop, false),
            Self::StopAll => (Activity::Stop, true),
        }
    }
}

impl Rule {
    fn is_about(&self, name: &str) -> bool {
        let program = self.program.trim();
        name.eq_ignore_ascii_case(program)
            || name.strip_suffix(".exe").is_some_and(|name| name.eq_ignore_ascii_case(program))
    }

    /// Whether the rule is about something that this window does at the moment.
    fn fits(&self, window: &Window) -> bool {
        match self.when {
            Condition::Running => true,
            Condition::Focused => window.is_focused,
            Condition::Maximized => window.size == Size::Maximized,
            Condition::FullScreen => window.size == Size::FullScreen,
            Condition::Audio => false,
        }
    }

    fn applies(&self, now: &Situation) -> bool {
        let is_about = |process: &u32| now.names.get(process).is_some_and(|name| self.is_about(name));
        match self.when {
            Condition::Running => now.running.iter().any(|name| self.is_about(name)),
            Condition::Audio => now.loud.iter().any(is_about),
            _ => now.windows.iter().any(|window| is_about(&window.process) && self.fits(window)),
        }
    }
}

impl Action {
    fn activity(self) -> Option<Activity> {
        match self {
            Self::Run => Some(Activity::Run),
            Self::Mute => Some(Activity::Mute),
            Self::Pause => Some(Activity::Pause),
            Self::Stop => Some(Activity::Stop),
            Self::Wallpaper | Self::Playlist | Self::Profile => None,
        }
    }
}

/// Decides what the wallpapers do.
pub fn judge(settings: &Settings, places: &[Place], now: &Situation) -> Verdict {
    let playback = &settings.playback;
    let mut all = Activity::Run;
    let mut verdict = Verdict { activities: vec![Activity::Run; places.len()], show: None };
    let mut react = |reaction: Reaction, is_here: &dyn Fn(&Place) -> bool, all: &mut Activity| {
        let (activity, for_all) = reaction.activity();
        if for_all {
            *all = (*all).max(activity);
        }
        for (own, place) in verdict.activities.iter_mut().zip(places) {
            if is_here(place) {
                *own = (*own).max(activity);
            }
        }
    };
    if now.is_asleep {
        react(playback.asleep, &|_| true, &mut all);
    }
    if now.on_battery {
        react(playback.on_battery, &|_| true, &mut all);
    }
    let excused = |process: &u32| {
        // What a rule says about a program counts more than the settings for all programs.
        let name = now.names.get(process);
        settings.rules.iter().find(|rule| {
            let window = now.windows.iter().filter(|window| window.process == *process).any(|window| rule.fits(window));
            let is_loud = rule.when == Condition::Audio && now.loud.contains(process);
            (window || is_loud) && name.is_some_and(|name| rule.is_about(name)) && rule.then.activity().is_some()
        })
    };
    if now.loud.iter().any(|process| excused(process).is_none()) {
        react(playback.audio, &|_| true, &mut all);
    }
    if !(now.is_switching && playback.run_while_switching) {
        let usual: Vec<_> = now.windows.iter().filter(|window| excused(&window.process).is_none()).collect();
        for window in &usual {
            let is_here = |place: &Place| place.spots.iter().any(|spot| is_on(&window.area, &spot.area));
            if window.is_focused {
                react(playback.focused, &is_here, &mut all);
            }
            match window.size {
                Size::Normal => {}
                Size::Maximized => react(playback.maximized, &is_here, &mut all),
                Size::FullScreen => react(playback.full_screen, &is_here, &mut all),
            }
        }
        if playback.covered != Reaction::Run {
            let solid = usual.iter().filter(|window| window.is_solid).map(|window| window.area);
            let solid: Vec<_> = solid.chain(now.bars.iter().copied()).collect();
            react(playback.covered, &|place| place.spots.iter().all(|spot| is_covered(spot.area, &solid)), &mut all);
        }
    }
    for rule in settings.rules.iter().filter(|rule| rule.applies(now)) {
        match rule.then.activity() {
            Some(activity) => all = all.max(activity),
            None if verdict.show.is_none() => verdict.show = Some((rule.then, rule.what.clone())),
            None => {}
        }
    }
    if now.is_locked || now.lacks_memory && playback.pause_without_memory {
        all = all.max(Activity::Pause);
    }
    for activity in &mut verdict.activities {
        *activity = (*activity).max(all);
    }
    verdict
}

/// Whether more than a few pixels of a window are in an area.
fn is_on(window: &Area, area: &Area) -> bool {
    const SMALL: i32 = 50;
    let right = (window.left + window.width).min(area.left + area.width);
    let bottom = (window.top + window.height).min(area.top + area.height);
    right - window.left.max(area.left) > SMALL && bottom - window.top.max(area.top) > SMALL
}

/// Whether nothing of an area can be seen behind others.
fn is_covered(area: Area, others: &[Area]) -> bool {
    let mut left = vec![area];
    for other in others {
        left = left.into_iter().flat_map(|part| without(part, other)).collect();
        if left.is_empty() {
            return true;
        }
    }
    // Between two windows there can be a line that nobody notices.
    left.iter().all(|part| part.width.min(part.height) <= 1)
}

/// What is left of an area when another one lies on top of it, in up to four parts.
fn without(area: Area, other: &Area) -> impl Iterator<Item = Area> {
    let (right, bottom) = (area.left + area.width, area.top + area.height);
    let (other_right, other_bottom) = (other.left + other.width, other.top + other.height);
    let top = other.top.clamp(area.top, bottom);
    let low = other_bottom.clamp(top, bottom);
    let near = other.left.clamp(area.left, right);
    let far = other_right.clamp(near, right);
    let part = |left, top, right, bottom| Area { left, top, width: right - left, height: bottom - top };
    let parts = [
        part(area.left, area.top, right, top),
        part(area.left, low, right, bottom),
        part(area.left, top, near, low),
        part(far, top, right, low),
    ];
    parts.into_iter().filter(|part| part.width > 0 && part.height > 0)
}

/// Looks at what other programs do.
#[derive(Default)]
pub struct Eyes {
    /// The names of programs do not change, and it takes a while to ask for them.
    names: HashMap<u32, String>,
    /// Which programs belong to this one, such as the browser that shows web pages.
    family: HashMap<u32, bool>,
    running: HashSet<String>,
    next_running: Option<Instant>,
    loud: HashMap<u32, Instant>,
    next_loud: Option<Instant>,
    memory: Option<Option<IDXGIAdapter3>>,
    next_memory: Option<Instant>,
    lacks_memory: bool,
    /// Since when there has been enough memory again.
    enough_since: Option<Instant>,
}

/// What does not change by itself for a while.
#[derive(Clone, Copy, Debug, Default)]
pub struct Known {
    pub is_asleep: bool,
    pub is_locked: bool,
    pub on_battery: bool,
}

impl Eyes {
    pub fn look(&mut self, settings: &Settings, displays: &[Area], known: Known, now: Instant) -> Situation {
        let Known { is_asleep, is_locked, on_battery } = known;
        let mut situation = Situation { is_asleep, is_locked, on_battery, ..Situation::default() };
        if is_asleep || is_locked {
            // Windows of programs do not matter now, but rules about programs still do.
        } else {
            windows(displays, &mut situation);
        }
        let asks = |condition| settings.rules.iter().any(|rule| rule.when == condition);
        if asks(Condition::Running) {
            if is_due(&mut self.next_running, now, Duration::from_secs(2)) {
                self.running = processes().into_iter().map(|process| process.name).collect();
            }
            situation.running.clone_from(&self.running);
        }
        if settings.playback.audio != Reaction::Run || asks(Condition::Audio) {
            if is_due(&mut self.next_loud, now, Duration::from_secs(1)) {
                self.listen(now);
            }
            situation.loud = self.loud.keys().copied().collect();
            situation.loud.sort_unstable();
        }
        if settings.playback.pause_without_memory {
            if is_due(&mut self.next_memory, now, Duration::from_secs(2)) {
                self.check_memory(now);
            }
            situation.lacks_memory = self.lacks_memory;
        }
        if !settings.rules.is_empty() {
            let processes: HashSet<_> =
                situation.windows.iter().map(|window| window.process).chain(situation.loud.iter().copied()).collect();
            self.names.retain(|process, _| processes.contains(process));
            for process in processes {
                self.names.entry(process).or_insert_with(|| name_of(process).unwrap_or_default());
            }
            situation.names.clone_from(&self.names);
        }
        situation
    }

    /// Finds out which other programs play something. Music may be silent for a moment.
    fn listen(&mut self, now: Instant) {
        const PATIENCE: Duration = Duration::from_secs(3);
        let players = audio::players();
        if players.iter().any(|(process, _)| !self.family.contains_key(process)) {
            let own = std::process::id();
            let parents: HashMap<_, _> = processes().iter().map(|process| (process.id, process.parent)).collect();
            self.family.clear();
            for &(player, _) in &players {
                let mut process = player;
                let is_own = (0..8).any(|_| {
                    let found = process == own;
                    process = parents.get(&process).copied().unwrap_or_default();
                    found
                });
                self.family.insert(player, is_own);
            }
        }
        for (process, loudness) in players {
            // The number 0 stands for the sounds of Windows itself.
            if loudness > 0.0 && process != 0 && !self.family.get(&process).copied().unwrap_or_default() {
                self.loud.insert(process, now);
            }
        }
        self.loud.retain(|_, heard| now - *heard < PATIENCE);
    }

    /// Watches how much of the memory of the graphics card this program may still use. The numbers are the ones of
    /// Wallpaper Engine.
    fn check_memory(&mut self, now: Instant) {
        let adapter = self.memory.get_or_insert_with(|| {
            let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
            unsafe { factory.EnumAdapters1(0) }.ok()?.cast().ok()
        });
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        let Some(adapter) = adapter else { return };
        if unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }.is_err() {
            return;
        }
        let part = info.CurrentUsage as f64 / info.Budget.max(1) as f64;
        if part >= 0.8 {
            (self.lacks_memory, self.enough_since) = (true, None);
        } else if self.lacks_memory && part < 0.75 {
            let since = *self.enough_since.get_or_insert(now);
            self.lacks_memory = part >= 0.35 && now - since < Duration::from_secs(15);
        }
    }
}

/// Whether something that is done every now and then is due again.
fn is_due(next: &mut Option<Instant>, now: Instant, pause: Duration) -> bool {
    let is_due = next.is_none_or(|next| now >= next);
    if is_due {
        *next = Some(now + pause);
    }
    is_due
}

/// Lists the windows of other programs, from the front to the back.
fn windows(displays: &[Area], situation: &mut Situation) {
    struct Search<'a> {
        displays: &'a [Area],
        situation: &'a mut Situation,
        focus: HWND,
    }
    unsafe extern "system" fn next(window: HWND, search: LPARAM) -> BOOL {
        let search = unsafe { &mut *(search.0 as *mut Search) };
        look_at(window, search.displays, search.focus, search.situation);
        true.into()
    }
    let focus = unsafe { GetAncestor(GetForegroundWindow(), GA_ROOT) };
    let class = class_of(focus);
    situation.is_switching =
        ["XamlExplorerHostIslandWindow", "MultitaskingViewFrame", "TaskSwitcherWnd"].contains(&&*class);
    let mut search = Search { displays, situation, focus };
    _ = unsafe { EnumWindows(Some(next), LPARAM(&raw mut search as isize)) };
}

fn look_at(window: HWND, displays: &[Area], focus: HWND, situation: &mut Situation) {
    unsafe {
        if !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() {
            return;
        }
        let kind = GetWindowLongW(window, GWL_EXSTYLE) as u32;
        let has = |style: WINDOW_EX_STYLE| kind & style.0 != 0;
        let is_focused = window == focus;
        if has(WS_EX_TRANSPARENT) || !is_focused && has(WS_EX_NOACTIVATE) && !has(WS_EX_TOPMOST) {
            return;
        }
        let mut place = RECT::default();
        if GetWindowRect(window, &mut place).is_err() || is_cloaked(window) {
            return;
        }
        let outer = Area::from(place);
        if !displays.iter().any(|display| is_on(&outer, display)) {
            return;
        }
        let class = class_of(window);
        if matches!(&*class, "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            situation.bars.push(outer);
            return;
        }
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        // The desktop, Start, the list of windows for Alt+Tab, messages, and whatever else belongs to Windows.
        let is_of_windows = matches!(&*class, "Progman" | "WorkerW" | "Windows.UI.Core.CoreWindow")
            || has(WS_EX_TOPMOST) && has(WS_EX_NOACTIVATE)
            || has(WS_EX_TOPMOST) && process == shell();
        if is_of_windows || has(WS_EX_TOOLWINDOW) && !is_focused || process == std::process::id() {
            return;
        }
        // Around windows there is a border that nobody can see.
        let mut frame = RECT::default();
        let size = size_of::<RECT>() as u32;
        let data = (&raw mut frame).cast();
        let has_frame = DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, data, size).is_ok();
        let area = if has_frame { Area::from(frame) } else { outer };
        // Without a taskbar, a maximized window is as large as one in full screen.
        let is_zoomed = IsZoomed(window).as_bool();
        let has_title = GetWindowLongW(window, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
        let covers = |display: &Area| {
            let (right, bottom) = (display.left + display.width, display.top + display.height);
            let reaches = outer.left + outer.width >= right && outer.top + outer.height >= bottom;
            outer.left <= display.left && outer.top <= display.top && reaches
        };
        let size = match displays.iter().any(covers) {
            true if !(is_zoomed && has_title) => Size::FullScreen,
            _ if is_zoomed => Size::Maximized,
            _ => Size::Normal,
        };
        let is_solid = !has(WS_EX_LAYERED) || {
            let (mut key, mut alpha, mut flags) = (COLORREF::default(), 0, LAYERED_WINDOW_ATTRIBUTES_FLAGS::default());
            let known = GetLayeredWindowAttributes(window, Some(&mut key), Some(&mut alpha), Some(&mut flags)).is_ok();
            known && flags == LWA_ALPHA && alpha == 255
        };
        situation.windows.push(Window { process, area, size, is_focused, is_solid });
    }
}

/// Whether Windows hides it. It does that with those on other virtual desktops, and with some that only wait.
fn is_cloaked(window: HWND) -> bool {
    let mut cloaked = 0_u32;
    let size = size_of_val(&cloaked) as u32;
    let answer = unsafe { DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size) };
    answer.is_ok() && cloaked != 0
}

fn class_of(window: HWND) -> String {
    let mut name = [0; 64];
    let length = unsafe { GetClassNameW(window, &mut name) }.max(0) as usize;
    String::from_utf16_lossy(&name[..length])
}

/// The program that has the desktop and the taskbar.
fn shell() -> u32 {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(GetShellWindow(), Some(&mut process)) };
    process
}

struct Process {
    id: u32,
    parent: u32,
    name: String,
}

fn processes() -> Vec<Process> {
    let mut all = Vec::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return all };
        let snapshot = Owned::<HANDLE>::new(snapshot);
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(*snapshot, &mut entry);
        while more.is_ok() {
            let length = entry.szExeFile.iter().position(|&unit| unit == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..length]).to_lowercase();
            all.push(Process { id: entry.th32ProcessID, parent: entry.th32ParentProcessID, name });
            more = Process32NextW(*snapshot, &mut entry);
        }
    }
    all
}

/// The names of all programs that have a window, for the settings window.
pub fn programs() -> Vec<String> {
    let mut situation = Situation::default();
    let all = Area { left: -100_000, top: -100_000, width: 200_000, height: 200_000 };
    windows(&[all], &mut situation);
    let names: HashSet<_> = situation.windows.iter().filter_map(|window| name_of(window.process)).collect();
    let mut names: Vec<_> = names.into_iter().collect();
    names.sort();
    names
}

/// The name of the file of a program, in small letters.
fn name_of(process: u32) -> Option<String> {
    let mut path = [0; 1024];
    let mut length = path.len() as u32;
    unsafe {
        let process = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?);
        QueryFullProcessImageNameW(*process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length).ok()?;
    }
    let path = String::from_utf16_lossy(&path[..length as usize]);
    Some(path.rsplit('\\').next()?.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::show::stage::{Spot, SpotKind};

    const LEFT: Area = Area { left: 0, top: 0, width: 1920, height: 1080 };
    const RIGHT: Area = Area { left: 1920, top: 0, width: 1920, height: 1080 };

    fn places() -> [Place; 2] {
        [LEFT, RIGHT].map(|area| Place {
            entry: String::new(),
            spots: vec![Spot { kind: SpotKind::Desktop, area, flipped: false }],
            refresh: 60.0,
            muted: false,
        })
    }

    fn window(process: u32, area: Area, size: Size) -> Window {
        Window { process, area, size, is_focused: false, is_solid: true }
    }

    fn activities(settings: &Settings, now: &Situation) -> [Activity; 2] {
        judge(settings, &places(), now).activities.try_into().unwrap()
    }

    #[test]
    fn makes_room_for_other_programs() {
        use Activity::*;
        let settings = Settings::default();
        let quiet = Situation::default();
        assert_eq!(activities(&settings, &quiet), [Run, Run]);
        let work = Area { height: 1040, ..RIGHT };
        let mut now = Situation { windows: vec![window(1, work, Size::Maximized)], ..quiet.clone() };
        assert_eq!(activities(&settings, &now), [Run, Pause]);
        now.windows = vec![window(1, LEFT, Size::FullScreen)];
        assert_eq!(activities(&settings, &now), [Pause, Pause]);
        now.is_switching = true;
        assert_eq!(activities(&settings, &now), [Run, Run]);
        assert_eq!(activities(&settings, &Situation { is_locked: true, ..quiet.clone() }), [Pause, Pause]);

        let mut settings = Settings::default();
        settings.playback.focused = Reaction::Mute;
        settings.playback.audio = Reaction::StopAll;
        let focused = Window { is_focused: true, ..window(1, Area { width: 500, ..LEFT }, Size::Normal) };
        now = Situation { windows: vec![focused], ..quiet.clone() };
        assert_eq!(activities(&settings, &now), [Mute, Mute]);
        now.loud = vec![7];
        assert_eq!(activities(&settings, &now), [Stop, Stop]);
    }

    #[test]
    fn notices_when_nothing_can_be_seen() {
        use Activity::*;
        let settings = Settings::default();
        let half = |left| window(1, Area { left, top: 0, width: 960, height: 1040 }, Size::Normal);
        let bar = Area { left: 0, top: 1040, width: 1920, height: 40 };
        let mut now = Situation { windows: vec![half(0), half(960)], bars: vec![bar], ..Situation::default() };
        assert_eq!(activities(&settings, &now), [Pause, Run]);
        now.windows[1].is_solid = false;
        assert_eq!(activities(&settings, &now), [Run, Run]);
        now.windows[1] = half(962);
        assert_eq!(activities(&settings, &now), [Run, Run]);
        let parts: Vec<_> = without(LEFT, &Area { left: 100, top: 100, width: 100, height: 100 }).collect();
        let sum: i32 = parts.iter().map(|part| part.width * part.height).sum();
        assert_eq!((parts.len(), sum), (4, 1920 * 1080 - 10_000));
    }

    #[test]
    fn follows_rules_about_programs() {
        use Activity::*;
        let rule = |program: &str, when, then| Rule { program: program.into(), when, then, what: "Quiet".into() };
        let rules = vec![
            rule("Editor", Condition::Maximized, Action::Run),
            rule("game.exe", Condition::Running, Action::Stop),
            rule("player.exe", Condition::Audio, Action::Profile),
        ];
        let settings = Settings { rules, ..Settings::default() };
        let names =
            HashMap::from([(1, "editor.exe".to_owned()), (2, "other.exe".to_owned()), (3, "player.exe".to_owned())]);
        let mut now = Situation { windows: vec![window(1, LEFT, Size::Maximized)], names, ..Situation::default() };
        assert_eq!(activities(&settings, &now), [Run, Run]);
        now.windows.push(window(2, RIGHT, Size::Maximized));
        assert_eq!(activities(&settings, &now), [Run, Pause]);
        now.running.insert("game.exe".to_owned());
        assert_eq!(activities(&settings, &now), [Stop, Stop]);
        now.loud = vec![3];
        assert_eq!(judge(&settings, &places(), &now).show, Some((Action::Profile, "Quiet".to_owned())));
    }

    #[test]
    fn looks_at_real_windows() {
        let displays: Vec<_> = crate::display::all().iter().map(|display| display.area).collect();
        let mut settings = Settings::default();
        settings.rules.push(Rule { program: "no such program".to_owned(), ..Rule::default() });
        let situation = Eyes::default().look(&settings, &displays, Known::default(), Instant::now());
        assert!(situation.windows.iter().filter(|window| window.is_focused).count() <= 1);
        assert!(situation.windows.iter().all(|window| situation.names.contains_key(&window.process)));
        assert!(!situation.running.is_empty());
    }
}
