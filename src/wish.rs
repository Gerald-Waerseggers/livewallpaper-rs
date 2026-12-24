//! What somebody wants from the running program: with a key, the icon next to the clock, or a command.

use crate::Result;
use crate::settings::{Hotkey, Task};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::WindowsAndMessaging::{SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_COPYDATA};

/// Tells the wishes apart from what other programs send. The letters are "wish".
const MARK: usize = 0x7769_7368;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wish {
    pub task: Task,
    /// The name of a wallpaper, playlist or profile, or the file for a picture.
    pub what: String,
    /// Whether something goes on or off. Without this it changes to the other one.
    pub on: Option<bool>,
    /// The number or the id of a display. Without this it is the one with the mouse.
    pub display: String,
}

impl Wish {
    pub fn new(task: Task, what: &str) -> Self {
        Self { task, what: what.to_owned(), ..Self::default() }
    }

    /// Reads a command such as `mute on`, `wallpaper 837126592` or `playlist Evening on display 2`.
    pub fn parse(words: &[&str]) -> Result<Self> {
        let names = || Task::ALL.iter().map(|task| task.name()).collect::<Vec<_>>().join(", ");
        let (task, rest) = words.split_first().ok_or_else(|| format!("Say what to do: {}.", names()))?;
        let task: Task = task.parse().map_err(|_| format!("\"{task}\" is none of these: {}.", names()))?;
        let (rest, display) = match rest {
            [rest @ .., "on", "display", display] => (rest, (*display).to_owned()),
            _ => (rest, String::new()),
        };
        let has_name = matches!(task, Task::Wallpaper | Task::Playlist | Task::Profile);
        let can_switch = matches!(task, Task::Pause | Task::Stop | Task::Mute | Task::Listen | Task::Icons);
        let wish = Self { task, display, ..Self::default() };
        match rest {
            [] if !has_name => Ok(wish),
            ["on"] if can_switch => Ok(Self { on: Some(true), ..wish }),
            ["off"] if can_switch => Ok(Self { on: Some(false), ..wish }),
            [what] if has_name || task == Task::Screenshot => Ok(Self { what: full(what), ..wish }),
            _ if has_name => Err(format!("Say which {}.", task.name())),
            _ => Err(format!("\"{}\" does not go with {}.", rest.join(" "), task.name())),
        }
    }

    /// Hands it to the window of the running program, and says whether it understood.
    pub fn send(&self, window: HWND) -> bool {
        let Ok(text) = serde_json::to_string(self) else { return false };
        let data = COPYDATASTRUCT { dwData: MARK, cbData: text.len() as u32, lpData: text.as_ptr() as _ };
        let (patience, mut answer) = (10_000, 0);
        let data = LPARAM(&raw const data as isize);
        let sent = unsafe {
            let how = SMTO_ABORTIFHUNG;
            SendMessageTimeoutW(window, WM_COPYDATA, WPARAM(0), data, how, patience, Some(&mut answer))
        };
        sent.0 != 0 && answer != 0
    }

    /// Takes one out of a message.
    ///
    /// # Safety
    ///
    /// This has to be from the message `WM_COPYDATA`.
    pub unsafe fn receive(lparam: LPARAM) -> Option<Self> {
        let data = unsafe { (lparam.0 as *const COPYDATASTRUCT).as_ref()? };
        if data.dwData != MARK || data.lpData.is_null() {
            return None;
        }
        let text = unsafe { std::slice::from_raw_parts(data.lpData.cast(), data.cbData as usize) };
        serde_json::from_slice(text).ok()
    }
}

impl From<&Hotkey> for Wish {
    fn from(hotkey: &Hotkey) -> Self {
        Self::new(hotkey.action, &hotkey.what)
    }
}

/// The full path of a file, as the running program may be in another folder. Other names stay as they are.
fn full(name: &str) -> String {
    let is_file = name.contains(['\\', '/', '.']) && !name.contains("://");
    match std::path::absolute(name) {
        Ok(path) if is_file => path.to_string_lossy().into_owned(),
        _ => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_commands() {
        let parse = |line: &str| Wish::parse(&line.split(' ').collect::<Vec<_>>());
        assert_eq!(parse("next"), Ok(Wish::new(Task::Next, "")));
        assert_eq!(parse("mute off"), Ok(Wish { on: Some(false), ..Wish::new(Task::Mute, "") }));
        assert_eq!(parse("wallpaper 837126592"), Ok(Wish::new(Task::Wallpaper, "837126592")));
        let wish = Wish { display: "2".to_owned(), ..Wish::new(Task::Playlist, "Evening") };
        assert_eq!(parse("playlist Evening on display 2"), Ok(wish));
        assert_eq!(parse("wallpaper https://example.com/a.html").unwrap().what, "https://example.com/a.html");
        assert!(parse(r"screenshot sea.png").unwrap().what.ends_with(r"\sea.png"));
        assert!(parse("dance").unwrap_err().contains("screen-saver"));
        assert_eq!(parse("playlist"), Err("Say which playlist.".to_owned()));
        assert!(parse("next on").is_err() && parse("wallpaper a b").is_err());
    }

    #[test]
    fn survives_the_way_to_the_other_program() {
        let wish = Wish { on: Some(true), display: "1".to_owned(), ..Wish::new(Task::Mute, "ä") };
        let text = serde_json::to_string(&wish).unwrap();
        let mut data = COPYDATASTRUCT { dwData: MARK, cbData: text.len() as u32, lpData: text.as_ptr() as _ };
        let receive = |data: &COPYDATASTRUCT| unsafe { Wish::receive(LPARAM(&raw const *data as isize)) };
        assert_eq!(receive(&data), Some(wish));
        data.dwData = 1;
        assert_eq!(receive(&data), None);
    }
}
