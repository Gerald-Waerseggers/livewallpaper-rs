//! Plays live wallpapers from the Steam Workshop on the Windows desktop.

#[macro_use]
mod choices;

pub mod arrangement;
pub mod audio;
pub mod autostart;
pub mod backdrop;
pub mod builtin;
pub mod conductor;
pub mod desktop;
pub mod display;
pub mod filter;
pub mod gpu;
pub mod host;
pub mod hotkeys;
pub mod icons;
pub mod import;
pub mod library;
pub mod mapped;
pub mod media;
pub mod picture;
pub mod playlist;
pub mod project;
pub mod quality;
pub mod random;
pub mod rules;
pub mod scene;
pub mod settings;
pub mod show;
pub mod solo;
pub mod sound;
pub mod state;
pub mod tray;
pub mod upload;
pub mod video;
pub mod wish;

use std::fs::File;
use std::io::Write;
use std::sync::OnceLock;
use windows::Win32::System::SystemInformation::GetLocalTime;

/// Errors are texts for the log and for the settings window.
pub type Result<T> = std::result::Result<T, String>;

static LOG: OnceLock<Option<File>> = OnceLock::new();

/// Has [`log`] write to `livewallpaper-rs.log`, next to the program. The file starts over each time.
pub fn start_log() {
    let create = || File::create(std::env::current_exe().ok()?.with_extension("log")).ok();
    _ = LOG.set(create());
}

/// Writes a line to the log, if there is one.
pub fn log(line: &str) {
    if let Some(Some(file)) = LOG.get() {
        let mut file = file;
        _ = file.write_all(format!("{} {line}\n", local_time()).as_bytes());
    }
}

/// The date and time, for the log.
pub fn local_time() -> String {
    let time = unsafe { GetLocalTime() };
    let (date, clock) = ((time.wYear, time.wMonth, time.wDay), (time.wHour, time.wMinute, time.wSecond));
    format!("{}-{:02}-{:02} {:02}:{:02}:{:02}", date.0, date.1, date.2, clock.0, clock.1, clock.2)
}
