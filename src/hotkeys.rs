//! Keys that do something no matter which program has the keyboard.

use crate::settings::Hotkey;
use std::fmt;
use std::str::FromStr;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
};

/// The keys that have a name of their own, with their numbers in Windows. The names are the ones that the settings
/// window gets from its keyboard.
const NAMES: [(&str, u16); 41] = [
    ("Backspace", 0x08),
    ("Tab", 0x09),
    ("Enter", 0x0d),
    ("Break", 0x13),
    ("Escape", 0x1b),
    ("Space", 0x20),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("End", 0x23),
    ("Home", 0x24),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("Insert", 0x2d),
    ("Delete", 0x2e),
    ("Num0", 0x60),
    ("Num1", 0x61),
    ("Num2", 0x62),
    ("Num3", 0x63),
    ("Num4", 0x64),
    ("Num5", 0x65),
    ("Num6", 0x66),
    ("Num7", 0x67),
    ("Num8", 0x68),
    ("Num9", 0x69),
    ("Multiply", 0x6a),
    ("Add", 0x6b),
    ("Subtract", 0x6d),
    ("Decimal", 0x6e),
    ("Divide", 0x6f),
    ("Next track", 0xb0),
    ("Previous track", 0xb1),
    ("Stop track", 0xb2),
    ("Play track", 0xb3),
    ("Semicolon", 0xba),
    ("Equals", 0xbb),
    ("Comma", 0xbc),
    ("Minus", 0xbd),
    ("Period", 0xbe),
    ("Slash", 0xbf),
];

/// A key with the ones that have to be held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Keys {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub windows: bool,
    /// The number of the key in Windows.
    pub key: u16,
}

impl Keys {
    /// Without a key that is held, nobody could type the other one any more.
    pub fn is_usable(&self) -> bool {
        self.key != 0 && (self.ctrl || self.alt || self.shift || self.windows)
    }

    fn modifiers(&self) -> HOT_KEY_MODIFIERS {
        let held = [(self.ctrl, MOD_CONTROL), (self.alt, MOD_ALT), (self.shift, MOD_SHIFT), (self.windows, MOD_WIN)];
        held.into_iter().filter(|(is_held, _)| *is_held).fold(MOD_NOREPEAT, |all, (_, one)| all | one)
    }
}

/// The number of a key that has this name.
pub fn number(name: &str) -> Option<u16> {
    let known = NAMES.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, number)| *number);
    known.or_else(|| match name.as_bytes() {
        [key] if key.is_ascii_alphanumeric() => Some(key.to_ascii_uppercase().into()),
        [b'f' | b'F', digits @ ..] if digits.iter().all(u8::is_ascii_digit) => {
            let number: u16 = name[1..].parse().ok()?;
            (1..=24).contains(&number).then_some(0x6f + number)
        }
        _ => None,
    })
}

fn name(number: u16) -> String {
    match number {
        0x30..=0x39 | 0x41..=0x5a => char::from(number as u8).to_string(),
        0x70..=0x87 => format!("F{}", number - 0x6f),
        _ => NAMES.iter().find(|(_, known)| *known == number).map_or("?", |(name, _)| *name).to_owned(),
    }
}

impl FromStr for Keys {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let mut keys = Self::default();
        for part in text.split('+').map(str::trim) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" => keys.ctrl = true,
                "alt" => keys.alt = true,
                "shift" => keys.shift = true,
                "win" => keys.windows = true,
                _ if keys.key == 0 => keys.key = number(part).ok_or_else(|| format!("\"{part}\" is not a key"))?,
                _ => return Err(format!("\"{text}\" has more than one key")),
            }
        }
        match keys {
            Self { key: 0, .. } => Err(format!("\"{text}\" has no key")),
            keys if keys.is_usable() => Ok(keys),
            _ => Err(format!("\"{text}\" has to begin with Ctrl, Alt, Shift or Win")),
        }
    }
}

impl fmt::Display for Keys {
    fn fmt(&self, to: &mut fmt::Formatter) -> fmt::Result {
        for (is_held, name) in [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift"), (self.windows, "Win")] {
            if is_held {
                write!(to, "{name}+")?;
            }
        }
        write!(to, "{}", if self.key == 0 { String::new() } else { name(self.key) })
    }
}

/// The keys that Windows reports to a window at the moment, by their places in the settings.
pub struct Hotkeys {
    window: HWND,
    registered: Vec<i32>,
}

impl Hotkeys {
    pub fn new(window: HWND) -> Self {
        Self { window, registered: Vec::new() }
    }

    /// Takes over other keys. Returns why some of them cannot be used.
    pub fn set(&mut self, hotkeys: &[Hotkey]) -> Vec<String> {
        self.clear();
        let mut problems = Vec::new();
        for (id, hotkey) in (0..).zip(hotkeys) {
            match hotkey.keys.parse::<Keys>() {
                Ok(keys) => {
                    let done = unsafe { RegisterHotKey(Some(self.window), id, keys.modifiers(), keys.key.into()) };
                    match done {
                        Ok(()) => self.registered.push(id),
                        Err(_) => problems.push(format!("{keys} belongs to another program.")),
                    }
                }
                // The settings window has not been told the keys yet.
                Err(_) if hotkey.keys.is_empty() => {}
                Err(problem) => problems.push(format!("A hotkey does not work: {problem}.")),
            }
        }
        problems
    }

    fn clear(&mut self) {
        for id in self.registered.drain(..) {
            _ = unsafe { UnregisterHotKey(Some(self.window), id) };
        }
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_keys() {
        for text in ["Ctrl+Alt+N", "Shift+F1", "Ctrl+Shift+F24", "Win+PageUp", "Ctrl+0", "Alt+Next track", "Ctrl+Num7"]
        {
            assert_eq!(text.parse::<Keys>().map(|keys| keys.to_string()), Ok(text.to_owned()));
        }
        let keys = Keys { ctrl: true, key: 0x42, ..Keys::default() };
        assert_eq!(" ctrl + b".parse(), Ok(keys));
        for (text, problem) in
            [("N", "begin with"), ("Ctrl+", "is not a key"), ("Ctrl+Alt", "no key"), ("Ctrl+A+B", "more")]
        {
            let error = text.parse::<Keys>().unwrap_err();
            assert!(error.contains(problem), "{text}: {error}");
        }
        assert!("Alt+F25".parse::<Keys>().is_err());
    }
}
