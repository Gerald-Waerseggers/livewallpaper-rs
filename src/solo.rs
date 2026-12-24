//! Shows wallpapers away from the desktop: in a window, or as a screen saver.

use crate::conductor::{Conductor, Start};
use crate::display::{self, Area, Display};
use crate::library::{self, Library};
use crate::rules::Situation;
use crate::settings::Settings;
use crate::show::stage::{Spot, SpotKind};
use crate::show::{Folders, News, Options, Order, Show};
use crate::state::{self, State};
use crate::{Result, audio, log, media};
use std::path::Path;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, GetCursorPos, IsWindow};

/// How far the mouse has to move before the screen saver ends, in pixels.
const NUDGE: i32 = 10;

fn folders(file: Option<&Path>, library: &Library) -> Folders {
    let folder = state::folder(file);
    let in_folder = |name: &str| folder.as_ref().map(|folder| folder.join(name));
    Folders { assets: library.assets().unwrap_or_default(), cache: in_folder("shaders"), storage: in_folder("storage") }
}

/// Shows a wallpaper in a window until somebody closes it. `file` is the one with the settings.
pub fn in_window(settings: &Settings, file: Option<&Path>, name: &str, size: Option<[i32; 2]>) -> Result<()> {
    let library = Library::find(&settings.library);
    let project = library.open(name)?;
    audio::set(settings.sound.for_listeners());
    media::set(settings.media.for_listeners());
    let displays = display::all();
    let main = displays.first().ok_or("there is no display")?;
    // Usually it has the shape of the display, and a bit more than half of its width.
    let [width, height] = size.unwrap_or([main.area.width * 3 / 5, main.area.height * 3 / 5]);
    let left = main.area.left + (main.area.width - width) / 2;
    let top = main.area.top + (main.area.height - height) / 2;
    let kind = SpotKind::Window { title: project.title.clone(), border: true, active: true };
    let order = Order {
        values: library::values(&project, settings, name),
        project,
        spots: vec![Spot { kind, area: Area { left, top, width, height }, flipped: false }],
        refresh: main.refresh,
        options: Options {
            fps: f64::from(settings.playback.fps),
            muted: settings.sound.muted,
            paused: false,
            repeat: true,
            quality: settings.quality,
        },
        folders: folders(file, &library),
    };
    let (tell, news) = channel();
    let show = Show::start(order, move |news| _ = tell.send(news))?;
    let result = loop {
        match news.recv() {
            Ok(News::Failed(problem)) => break Err(problem),
            Ok(News::Problem(problem)) => log(&problem),
            Ok(News::Closed) | Err(_) => break Ok(()),
            Ok(_) => {}
        }
    };
    drop(show);
    result
}

/// Shows the screen saver until the user comes back. `inside` is the window of Windows that shows how it looks.
pub fn save_screen(mut settings: Settings, file: Option<&Path>, inside: Option<isize>) -> Result<()> {
    audio::set(settings.sound.for_listeners());
    media::set(settings.media.for_listeners());
    let mut state = State::default();
    if settings.screen_saver.same {
        // It goes on with what is on the desktop.
        state.positions = state::file(file).map(|file| State::load(&file).positions).unwrap_or_default();
    } else {
        settings.desktop = std::mem::take(&mut settings.screen_saver.desktop);
    }
    settings.rules.clear();
    let (displays, kind) = match inside {
        Some(window) => {
            let mut rect = RECT::default();
            _ = unsafe { GetClientRect(HWND(window as _), &mut rect) };
            let (area, refresh) = (Area::from(rect), 60.0);
            let display = Display { area, refresh, is_main: true, ..Display::default() };
            (vec![display], SpotKind::Inside(window))
        }
        None => (display::all(), SpotKind::Front),
    };
    let (tell, news) = channel();
    let start: Start = Box::new(move |order, number| {
        let tell = tell.clone();
        Ok(Box::new(Show::start(order, move |news| _ = tell.send((number, news)))?))
    });
    let library = Library::find(&settings.library);
    let mut conductor = Conductor::new(settings, state, folders(file, &library), displays, kind, start);
    let begun = Instant::now();
    let mut next = begun;
    let mut user = User::now();
    loop {
        match news.recv_timeout(Duration::from_millis(50)) {
            // Somebody has closed the window.
            Ok((_, News::Closed)) => break,
            Ok((number, news)) => _ = conductor.hear(number, news),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        let is_over = match inside {
            Some(window) => !unsafe { IsWindow(Some(HWND(window as _))) }.as_bool(),
            // Whoever starts it with a key or a click lets go of it a bit later.
            None if begun.elapsed() < Duration::from_secs(1) => {
                user = User::now();
                false
            }
            None => user.is_back(),
        };
        if is_over {
            break;
        }
        if Instant::now() >= next {
            conductor.observe(Situation::default());
            next = Instant::now() + Duration::from_millis(500);
        }
    }
    conductor.end();
    Ok(())
}

/// What the user did last.
#[derive(Clone, Copy, PartialEq)]
struct User {
    cursor: POINT,
    /// When there was a key, a click or a movement.
    time: u32,
}

impl User {
    fn now() -> Self {
        let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        let mut cursor = POINT::default();
        unsafe {
            _ = GetLastInputInfo(&mut last);
            _ = GetCursorPos(&mut cursor);
        }
        Self { cursor, time: last.dwTime }
    }

    /// Whether the user has done something that is more than bumping against the table.
    fn is_back(&mut self) -> bool {
        let now = Self::now();
        let far = (now.cursor.x - self.cursor.x).abs().max((now.cursor.y - self.cursor.y).abs());
        // If the mouse is where it was, it was a key or a click.
        let is_back = now.time != self.time && (far == 0 || far > NUDGE);
        self.time = now.time;
        is_back
    }
}
