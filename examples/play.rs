//! Plays a wallpaper for a while, and says how much work that is.
//!
//! `cargo run --release --example play -- <wallpaper> [--size 1280x720] [--desktop] [--seconds 5] [--fps 30]
//! [--flip] [--pause] [--glow full] [--set name=value] [--next <wallpaper> --effect 3] [--save <picture.png>]`
//!
//! Without `--desktop` it opens a window, but not on the screen. With it the wallpaper lies behind all others that are
//! there already.

use livewallpaper_rs::audio::loudness;
use livewallpaper_rs::display::{self, Area};
use livewallpaper_rs::project::Project;
use livewallpaper_rs::quality::Quality;
use livewallpaper_rs::scene::value::Value;
use livewallpaper_rs::show::leave::Transition;
use livewallpaper_rs::show::stage::{Spot, SpotKind};
use livewallpaper_rs::show::{Command, Folders, News, Options, Order, Show};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows::Win32::System::Threading::{GetProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::System::WindowsProgramming::QueryProcessCycleTime;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::core::Owned;

fn main() -> Result<(), String> {
    unsafe {
        _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let (mut file, mut next, mut save, mut flipped, mut pause) = (None, None, None, false, false);
    let (mut size, mut on_desktop, mut seconds, mut fps, mut effect) = ([1280, 720], false, 5.0, 30.0, 0);
    let (mut values, mut quality) = (BTreeMap::new(), Quality::default());
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        let mut value = || arguments.next().ok_or(format!("{argument} needs a value"));
        let number = |text: String| text.parse::<f64>().map_err(|error| error.to_string());
        match argument.as_str() {
            "--size" => {
                let value = value()?;
                let (width, height) = value.split_once('x').ok_or("the size looks like 1920x1080")?;
                size = [width, height].map(|side| side.parse().unwrap_or(1080));
            }
            "--desktop" => on_desktop = true,
            "--flip" => flipped = true,
            "--pause" => pause = true,
            "--seconds" => seconds = number(value()?)?,
            "--fps" => fps = number(value()?)?,
            "--glow" => quality.glow = value()?.parse()?,
            "--effect" => effect = number(value()?)? as usize,
            "--next" => next = Some(value()?),
            "--save" => save = Some(PathBuf::from(value()?)),
            "--set" => {
                let value = value()?;
                let (name, value) = value.split_once('=').ok_or("a property looks like name=value")?;
                values.insert(name.to_owned(), Value::Text(value.to_owned()));
            }
            _ => file = Some(argument),
        }
    }
    let file = file.ok_or("give a wallpaper")?;
    let displays = display::all();
    let display = displays.first().ok_or("there is no display")?;
    let spot = if on_desktop {
        Spot { kind: SpotKind::Desktop, area: display.area, flipped }
    } else {
        // The window is beside the screen, where it does not bother anybody. PrintWindow can still take its picture.
        let area = Area { left: -9000, top: 100, width: size[0], height: size[1] };
        let kind = SpotKind::Window { title: "livewallpaper-rs play".to_owned(), border: true, active: false };
        Spot { kind, area, flipped }
    };
    let order = |file: &str| {
        let project = Project::of(file.as_ref())?;
        let mut all = project.defaults();
        all.extend(values.clone());
        Ok::<_, String>(Order {
            project,
            values: all,
            spots: vec![spot.clone()],
            refresh: display.refresh,
            options: Options { fps, muted: false, paused: false, repeat: true, quality },
            folders: Folders {
                assets: r"C:\Program Files (x86)\Steam\steamapps\common\wallpaper_engine\assets".into(),
                cache: Some("target/shaders".into()),
                storage: None,
            },
        })
    };
    let start = Instant::now();
    let (show, news) = open(order(&file)?)?;
    wait_until_ready(&news)?;
    println!("ready after {:?}", start.elapsed());
    std::thread::sleep(Duration::from_secs(1));
    measure(seconds, fps);
    if pause {
        show.send(Command::Pause(true));
        std::thread::sleep(Duration::from_secs(1));
        println!("paused:");
        measure(seconds, fps);
        show.send(Command::Pause(false));
        std::thread::sleep(Duration::from_secs(1));
        println!("not paused any more:");
        measure(seconds, fps);
    }
    if let Some(save) = save {
        show.send(Command::Save(save));
    }
    for news in news.try_iter() {
        println!("  {news:?}");
    }
    if let Some(next) = next {
        let (after, news) = open(order(&next)?)?;
        wait_until_ready(&news)?;
        show.send(Command::Leave(Transition { effect, seconds: 1.5 }));
        while !show.is_over() {
            std::thread::sleep(Duration::from_millis(20));
        }
        println!("changed the wallpaper");
        drop(show);
        std::thread::sleep(Duration::from_secs(1));
        measure(seconds, fps);
        drop(after);
    }
    Ok(())
}

fn open(order: Order) -> Result<(Show, Receiver<News>), String> {
    let (tell, news) = channel();
    let show = Show::start(order, move |news| _ = tell.send(news))?;
    Ok((show, news))
}

fn wait_until_ready(news: &Receiver<News>) -> Result<(), String> {
    loop {
        match news.recv_timeout(Duration::from_secs(30)).map_err(|error| error.to_string())? {
            News::Ready => return Ok(()),
            News::Failed(error) => return Err(error),
            news => println!("  {news:?}"),
        }
    }
}

fn measure(seconds: f64, fps: f64) {
    // Web pages are drawn by the processes of the browser.
    let processes = family();
    // The times that Windows keeps for programs miss work that takes less than a few milliseconds.
    let cycles = || processes.iter().map(cycles).sum::<u64>();
    let (before, start) = (cycles(), unsafe { std::arch::x86_64::_rdtsc() });
    std::thread::sleep(Duration::from_secs_f64(seconds));
    let used = (cycles() - before) as f64 / (unsafe { std::arch::x86_64::_rdtsc() } - start) as f64 * seconds;
    let memory: Vec<_> = processes.iter().map(memory).collect();
    let mebibytes =
        |part: fn(&PROCESS_MEMORY_COUNTERS_EX2) -> usize| memory.iter().map(part).sum::<usize>() / (1 << 20);
    println!(
        "{:.2} % of a core, {:.0} µs for each of {fps} pictures, {} MB of memory ({} MB private in use, {} MB committed), {} processes",
        100.0 * used / seconds,
        1e6 * used / (seconds * fps),
        mebibytes(|memory| memory.WorkingSetSize),
        mebibytes(|memory| memory.PrivateWorkingSetSize),
        mebibytes(|memory| memory.PrivateUsage),
        processes.len(),
    );
    let ids: Vec<u32> = processes.iter().map(|process| unsafe { GetProcessId(**process) }).collect();
    let loudest = (0..20).map(|_| {
        std::thread::sleep(Duration::from_millis(20));
        loudness(|id| ids.contains(&id))
    });
    println!("the loudest sound was {:.6}", loudest.fold(0.0, f32::max));
}

/// This process and all that it has started.
fn family() -> Vec<Owned<HANDLE>> {
    let mut all = Vec::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map(|snapshot| Owned::new(snapshot)) else {
            return Vec::new();
        };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(*snapshot, &mut entry);
        while more.is_ok() {
            all.push((entry.th32ProcessID, entry.th32ParentProcessID));
            more = Process32NextW(*snapshot, &mut entry);
        }
    }
    let mut family = vec![std::process::id()];
    let mut next = 0;
    while let Some(&parent) = family.get(next) {
        family.extend(
            all.iter().filter(|(id, of)| *of == parent && !family.contains(id)).map(|(id, _)| *id).collect::<Vec<_>>(),
        );
        next += 1;
    }
    let open =
        |id| unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).map(|process| Owned::new(process)) };
    family.into_iter().filter_map(|id| open(id).ok()).collect()
}

fn memory(process: &Owned<HANDLE>) -> PROCESS_MEMORY_COUNTERS_EX2 {
    let mut memory =
        PROCESS_MEMORY_COUNTERS_EX2 { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
    let counters: *mut PROCESS_MEMORY_COUNTERS = (&raw mut memory).cast();
    _ = unsafe { GetProcessMemoryInfo(**process, counters, memory.cb) };
    memory
}

/// How long all threads of a process have worked so far, in cycles of the processor.
fn cycles(process: &Owned<HANDLE>) -> u64 {
    let mut cycles = 0;
    _ = unsafe { QueryProcessCycleTime(**process, &mut cycles) };
    cycles
}
