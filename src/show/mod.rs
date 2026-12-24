//! Shows wallpapers.
//!
//! Every wallpaper has a thread, a graphics device and windows of its own. One that is slow or broken does not hold up
//! the others, and everything that it used is free again as soon as it ends.

pub mod leave;
pub mod pace;
pub mod picture;
pub mod scene;
pub mod screen;
pub mod stage;
pub mod video;
pub mod web;

use crate::Result;
use crate::builtin::Builtin;
use crate::gpu::{Gpu, Surface};
use crate::project::{Kind, Project};
use crate::quality::Quality;
use crate::scene::value::Value;
use leave::{Leave, Transition};
use pace::Pace;
use stage::{Spot, SpotKind, Stage};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::Owned;

/// What to show, where and how.
#[derive(Clone, Debug)]
pub struct Order {
    pub project: Project,
    /// The values of everything that can be set.
    pub values: BTreeMap<String, Value>,
    pub spots: Vec<Spot>,
    /// How many pictures the display shows in a second.
    pub refresh: f64,
    pub options: Options,
    pub folders: Folders,
}

#[derive(Clone, Debug)]
pub struct Options {
    /// How many pictures in a second there should be at most.
    pub fps: f64,
    pub muted: bool,
    pub paused: bool,
    /// Whether a video starts again when it is over. Otherwise its last picture stays.
    pub repeat: bool,
    pub quality: Quality,
}

#[derive(Clone, Debug, Default)]
pub struct Folders {
    /// The files that come with Wallpaper Engine.
    pub assets: PathBuf,
    /// Where compiled shaders are kept.
    pub cache: Option<PathBuf>,
    /// Where scripts can keep things for the next time.
    pub storage: Option<PathBuf>,
}

pub enum Command {
    /// Changes what the user can set.
    Set(BTreeMap<String, Value>),
    Pause(bool),
    Mute(bool),
    /// Whether a video starts again when it is over.
    Repeat(bool),
    Fps(f64),
    /// Makes room for the next wallpaper, which is behind this one already.
    Leave(Transition),
    /// Saves the picture that is shown, and tells when that is done.
    Save(PathBuf),
    Stop,
}

/// What a show has to say.
#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// The first picture is there.
    Ready,
    /// The show is over, because something went wrong.
    Failed(String),
    /// Something that the show can do without does not work.
    Problem(String),
    /// A video came to its end.
    Finished,
    /// A picture was saved.
    Saved(PathBuf),
    /// The user closed the window.
    Closed,
}

/// What plays one kind of wallpaper.
pub trait Player {
    /// Goes on by a time in seconds, and shows the next picture if it is different.
    fn play(&mut self, stage: &Stage, seconds: f32) -> Result<()>;

    /// Takes over what the user changed.
    fn set(&mut self, changed: &BTreeMap<String, Value>, builtin: &Builtin) -> Result<()>;

    /// The volume goes from 0 to 1.
    fn set_volume(&mut self, volume: f32);

    /// How many pictures in a second there should be at most, for players that draw by themselves.
    fn set_speed(&mut self, _fps: f64) {}

    /// Whether it starts again when it is over, for players that have an end.
    fn repeat(&mut self, _repeat: bool) {}

    /// Stops everything that goes on by itself, such as sound, or starts it again.
    fn pause(&mut self, _paused: bool) {}

    /// Whether the first picture is there.
    fn is_ready(&self) -> bool {
        true
    }

    /// The seconds from one picture to the next, if they do not depend on the settings.
    fn interval(&self) -> Option<f64> {
        None
    }

    /// Whether the end was reached since the last time.
    fn has_finished(&mut self) -> bool {
        false
    }

    /// What is shown at the moment.
    fn picture(&mut self) -> Result<(Gpu, Surface)>;

    /// What has gone wrong since the last time.
    fn problems(&mut self) -> Vec<String> {
        Vec::new()
    }
}

/// A wallpaper that is being shown.
pub struct Show {
    commands: Sender<Command>,
    bell: Arc<Bell>,
    thread: Option<JoinHandle<()>>,
}

/// Wakes up the thread of a show.
pub struct Bell(Owned<HANDLE>);

impl Bell {
    pub fn ring(&self) {
        _ = unsafe { SetEvent(*self.0) };
    }
}

// Any thread may ring it.
unsafe impl Send for Bell {}
unsafe impl Sync for Bell {}

impl Show {
    pub fn start(order: Order, tell: impl Fn(News) + Send + 'static) -> Result<Self> {
        let failed = |error: windows::core::Error| format!("a wallpaper cannot be started: {error}");
        let bell = Arc::new(Bell(unsafe { Owned::new(CreateEventW(None, false, false, None).map_err(failed)?) }));
        let (commands, orders) = channel();
        let ears = bell.clone();
        let name = format!("show {}", order.project.title);
        let work = move || {
            _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if let Err(error) = run(order, &orders, &ears, &tell) {
                tell(News::Failed(error));
            }
            unsafe { CoUninitialize() };
        };
        let thread = std::thread::Builder::new().name(name.replace('\0', "")).spawn(work);
        let thread = thread.map_err(|error| format!("a wallpaper cannot be started: {error}"))?;
        Ok(Self { commands, bell, thread: Some(thread) })
    }

    pub fn send(&self, command: Command) {
        // A show that is over does not need to know.
        if self.commands.send(command).is_ok() {
            self.bell.ring();
        }
    }

    pub fn is_over(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for Show {
    fn drop(&mut self) {
        self.send(Command::Stop);
        if let Some(thread) = self.thread.take() {
            _ = thread.join();
        }
    }
}

fn open(order: &Order, builtin: &Builtin, bell: &Arc<Bell>) -> Result<(Stage, Box<dyn Player>)> {
    let first = order.spots.first().ok_or("there is no place for the wallpaper")?;
    let size = first.area.size();
    Ok(match order.project.kind {
        Kind::Scene => {
            let player = scene::Player::open(order, size, builtin)?;
            let stage = Stage::open(&order.spots, size)?;
            stage.set_content(Some(&player.content()))?;
            (stage, Box::new(player))
        }
        Kind::Video => {
            let player = video::Player::open(order, size, builtin, bell)?;
            let stage = Stage::open(&order.spots, size)?;
            stage.set_content(Some(&player.content()))?;
            (stage, Box::new(player))
        }
        Kind::Picture => {
            let player = picture::Player::open(order, size, builtin)?;
            let stage = Stage::open(&order.spots, size)?;
            stage.set_content(Some(&player.content()))?;
            (stage, Box::new(player))
        }
        Kind::Web => {
            let stage = Stage::open(&order.spots, size)?;
            let player = web::Player::open(order, size, builtin, &stage)?;
            (stage, Box::new(player))
        }
        Kind::Application => return Err("programs cannot be wallpapers".to_owned()),
    })
}

fn run(mut order: Order, commands: &Receiver<Command>, bell: &Arc<Bell>, tell: &dyn Fn(News)) -> Result<()> {
    let mut builtin = Builtin::read(&order.values);
    let (stage, mut player) = open(&order, &builtin, bell)?;
    stage.flip(builtin.flipped)?;
    let volume = |builtin: &Builtin, muted: bool| if muted { 0.0 } else { builtin.volume };
    player.set_volume(volume(&builtin, order.options.muted));
    player.set_speed(order.options.fps);
    let failed = |error: windows::core::Error| format!("the wallpaper cannot be shown: {error}");
    let mut pace = Pace::new(order.options.fps, order.refresh).map_err(failed)?;
    pace.start();
    let mut shown = false;
    let mut told = Vec::new();
    loop {
        let paused = order.options.paused && shown;
        let handles = [*bell.0, pace.timer()];
        let due = wait(&handles[..if paused { 1 } else { 2 }]) == Some(1);
        while let Ok(command) = commands.try_recv() {
            match command {
                Command::Set(changed) => {
                    order.values.extend(changed.clone());
                    builtin = Builtin::read(&order.values);
                    stage.flip(builtin.flipped)?;
                    player.set(&changed, &builtin)?;
                    player.set_volume(volume(&builtin, order.options.muted));
                    // Changes can be seen at once, also while the wallpaper does not move.
                    if shown {
                        player.play(&stage, 0.0)?;
                    }
                }
                Command::Pause(pause) if pause != order.options.paused => {
                    order.options.paused = pause;
                    if shown {
                        player.pause(pause);
                        if pause { pace.stop() } else { pace.start() }
                    }
                }
                Command::Pause(_) => {}
                Command::Mute(muted) => {
                    order.options.muted = muted;
                    player.set_volume(volume(&builtin, muted));
                }
                Command::Repeat(repeat) => player.repeat(repeat),
                Command::Fps(fps) => {
                    pace.set_speed(fps, order.refresh);
                    player.set_speed(fps);
                }
                Command::Leave(transition) => {
                    let is_window = order.spots.iter().any(|spot| spot.kind != SpotKind::Desktop);
                    if !shown || is_window || !transition.is_visible() {
                        return Ok(());
                    }
                    player.pause(true);
                    let (gpu, picture) = player.picture()?;
                    let leave = Leave::new(&gpu, &picture, &transition, &order.folders)?;
                    // The player has to stay until the first picture of the transition is there.
                    return leave.run(&stage, order.refresh, || drop(player));
                }
                Command::Save(file) => {
                    let (gpu, picture) = player.picture()?;
                    match save(&gpu, &picture, &file) {
                        Ok(()) => tell(News::Saved(file)),
                        Err(error) => tell(News::Problem(error)),
                    }
                }
                Command::Stop => return Ok(()),
            }
        }
        if !stage.follow() {
            tell(News::Closed);
            return Ok(());
        }
        if due {
            // After a long break nothing jumps to where it would have been.
            let seconds = pace.next(player.interval());
            let longest = player.interval().unwrap_or_default().max(0.25) as f32;
            player.play(&stage, seconds.min(longest))?;
            if !shown && player.is_ready() {
                shown = true;
                stage.show();
                if order.options.paused {
                    player.pause(true);
                    pace.stop();
                }
                tell(News::Ready);
            }
            if player.has_finished() {
                tell(News::Finished);
            }
            for problem in player.problems() {
                if !told.contains(&problem) {
                    tell(News::Problem(problem.clone()));
                    told.push(problem);
                }
            }
        }
    }
}

/// Waits until one of the handles is ready, and says which one. Messages for windows are handled on the way.
fn wait(handles: &[HANDLE]) -> Option<usize> {
    wait_until(handles, INFINITE)
}

/// The same, but it gives up after some milliseconds.
fn wait_until(handles: &[HANDLE], limit: u32) -> Option<usize> {
    unsafe {
        let ready = MsgWaitForMultipleObjectsEx(Some(handles), limit, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        let mut message = MSG::default();
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        let index = ready.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
        (index < handles.len()).then_some(index)
    }
}

fn save(gpu: &Gpu, picture: &Surface, file: &std::path::Path) -> Result<()> {
    let pixels = gpu.read(picture).map_err(|error| format!("the picture cannot be saved: {error}"))?;
    crate::picture::Picture { width: picture.width, height: picture.height, pixels }.save(file)
}
