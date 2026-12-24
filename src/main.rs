//! Shows live wallpapers until it is told to stop. See README.md.

// It has no window of its own, and a terminal that starts it does not wait for it.
#![windows_subsystem = "windows"]

use livewallpaper_rs::host::{self, Running};
use livewallpaper_rs::library::Library;
use livewallpaper_rs::settings::{self, Settings, Task};
use livewallpaper_rs::wish::Wish;
use livewallpaper_rs::{Result, import, log, solo, start_log};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::Recovery::{RESTART_NO_PATCH, RESTART_NO_REBOOT, RegisterApplicationRestart};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetWindowDpiAwarenessContext, SetProcessDpiAwarenessContext,
};
use windows::core::HSTRING;

const USAGE: &str = "Usage: livewallpaper-rs [--settings FILE] [--stop | --do TASK [NAME] [on display NUMBER] | \
                     --window WALLPAPER [WIDTHxHEIGHT]]";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let (file, rest) = match arguments.as_slice() {
        ["--settings", file, rest @ ..] => (std::path::absolute(file).ok(), rest),
        rest => (settings::default_path(), rest),
    };
    // Without this Windows would enlarge everything like a picture. Inside of another window it has to be as that is.
    let awareness = match Saver::read(rest) {
        Some(Saver::Preview(window)) => unsafe { GetWindowDpiAwarenessContext(HWND(window as _)) },
        _ => DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    _ = unsafe { SetProcessDpiAwarenessContext(awareness) };
    match work(file, rest) {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            log(&problem);
            tell(&problem);
            ExitCode::FAILURE
        }
    }
}

/// Shows a line in the terminal that started the program, if there is one.
fn tell(line: &str) {
    _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    eprintln!("{line}");
}

fn work(file: Option<PathBuf>, arguments: &[&str]) -> Result<()> {
    if let Some(saver) = Saver::read(arguments) {
        return saver.run(file);
    }
    match (arguments, Running::find()) {
        ([], None) => run(file),
        ([], Some(_)) => Err("It is already running. Use --stop to stop it.".to_owned()),
        (["--stop"], None) => Ok(()),
        (["--stop"], Some(running)) if running.stop() => Ok(()),
        (["--stop"], Some(_)) => Err("The running copy did not stop.".to_owned()),
        (["--do", words @ ..], running) => {
            let wish = Wish::parse(words)?;
            match running {
                Some(running) if running.tell(&wish) => Ok(()),
                Some(_) => Err("The running copy does not answer.".to_owned()),
                None => Err("It is not running.".to_owned()),
            }
        }
        (["--window", wallpaper, size @ ..], _) => {
            let size = match size {
                [] => None,
                [size] => Some(read_size(size).ok_or("The size has to be like 1280x720.")?),
                _ => return Err(USAGE.to_owned()),
            };
            let settings = load(file.as_deref());
            let name = Library::find(&settings.library).name(Path::new(wallpaper));
            solo::in_window(&settings, file.as_deref(), &name, size)
        }
        _ => Err(USAGE.to_owned()),
    }
}

fn read_size(text: &str) -> Option<[i32; 2]> {
    let (width, height) = text.split_once('x')?;
    let read = |side: &str| side.parse().ok().filter(|side| (50..20_000).contains(side));
    Some([read(width)?, read(height)?])
}

fn load(file: Option<&Path>) -> Settings {
    file.and_then(|file| Settings::load(file).ok().flatten()).unwrap_or_default()
}

fn run(file: Option<PathBuf>) -> Result<()> {
    start_log();
    log("starting");
    // At the first start it takes over what the user has in Wallpaper Engine, and opens the settings.
    let is_first = file.as_ref().is_some_and(|file| !file.exists());
    if let Some(file) = file.as_ref().filter(|_| is_first) {
        match import::read(&Library::find(&Default::default())) {
            Ok(settings) => settings.save(file)?,
            Err(problem) => log(&problem),
        }
    }
    // Windows starts the program again if it should ever crash.
    let arguments = file.as_ref().map(|file| format!("--settings \"{}\"", file.display())).unwrap_or_default();
    _ = unsafe { RegisterApplicationRestart(&HSTRING::from(arguments), RESTART_NO_PATCH | RESTART_NO_REBOOT) };
    let result = host::run(file, is_first.then(|| Wish::new(Task::Settings, "")));
    log(result.as_ref().err().map_or("stopped", String::as_str));
    result
}

/// What Windows wants when it uses the program as a screen saver.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Saver {
    Show,
    /// Inside of a small window.
    Preview(isize),
    SetUp,
}

impl Saver {
    /// Windows writes the same thing as `/p 1234`, `/P:1234`, or `-p 1234`.
    fn read(arguments: &[&str]) -> Option<Self> {
        let (first, rest) = arguments.split_first()?;
        let first = first.strip_prefix(['/', '-'])?.to_ascii_lowercase();
        let (option, value) = first.split_once(':').unwrap_or((&first, rest.first().copied().unwrap_or_default()));
        match option {
            "s" => Some(Self::Show),
            "p" => value.parse().ok().map(Self::Preview),
            "c" => Some(Self::SetUp),
            _ => None,
        }
    }

    fn run(self, file: Option<PathBuf>) -> Result<()> {
        let settings = load(file.as_deref());
        match self {
            Self::Show => solo::save_screen(settings, file.as_deref(), None),
            Self::Preview(window) => solo::save_screen(settings, file.as_deref(), Some(window)),
            Self::SetUp => host::open_settings(file.as_deref()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_windows() {
        assert_eq!(Saver::read(&["/s"]), Some(Saver::Show));
        assert_eq!(Saver::read(&["/S"]), Some(Saver::Show));
        assert_eq!(Saver::read(&["/p", "1234"]), Some(Saver::Preview(1234)));
        assert_eq!(Saver::read(&["/P:1234"]), Some(Saver::Preview(1234)));
        assert_eq!(Saver::read(&["/c:77"]), Some(Saver::SetUp));
        assert_eq!([Saver::read(&["--stop"]), Saver::read(&["/p"]), Saver::read(&[])], [None; 3]);
        assert_eq!([read_size("1280x720"), read_size("1280"), read_size("0x5")], [Some([1280, 720]), None, None]);
    }
}
