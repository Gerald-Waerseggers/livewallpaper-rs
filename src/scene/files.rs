//! Finds the files of a scene: first in its package or folder, then in the assets that come with Wallpaper Engine.

use super::pkg::Package;
use crate::Result;
use crate::mapped::Mapped;
use serde_json::Value;
use std::ops::Deref;
use std::path::{Component, Path, PathBuf};

pub struct Files {
    places: Vec<Place>,
}

enum Place {
    Package(Package),
    Folder(PathBuf),
}

/// The contents of a file, which stay on disk until they are looked at.
pub enum Contents<'a> {
    InPackage(&'a [u8]),
    File(Mapped),
}

impl Deref for Contents<'_> {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::InPackage(data) => data,
            Self::File(data) => data,
        }
    }
}

impl Files {
    /// `scene` is a package or the main file of a scene that is not packed. `assets` is the folder of Wallpaper Engine.
    pub fn new(scene: &Path, assets: &Path) -> Result<Self> {
        let folder = scene.parent().unwrap_or(scene).to_owned();
        let mut places = Vec::new();
        if scene.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("pkg")) {
            places.push(Place::Package(Package::open(scene)?));
        }
        // Files that were chosen by the user, such as a picture for a property, are next to the package.
        places.push(Place::Folder(folder));
        places.push(Place::Folder(assets.to_owned()));
        Ok(Self { places })
    }

    /// Only the files that come with Wallpaper Engine.
    pub fn assets(folder: &Path) -> Self {
        Self { places: vec![Place::Folder(folder.to_owned())] }
    }

    pub fn find(&self, name: &str) -> Option<Contents<'_>> {
        self.places.iter().find_map(|place| match place {
            Place::Package(package) => package.get(name).map(Contents::InPackage),
            Place::Folder(folder) => {
                // The names come from the Workshop, so none of them may lead out of the folder.
                let name = Path::new(name);
                let inside = name.components().all(|part| matches!(part, Component::Normal(_)));
                let path = inside.then(|| folder.join(name)).filter(|path| path.is_file())?;
                Mapped::open(&path).ok().map(Contents::File)
            }
        })
    }

    pub fn read(&self, name: &str) -> Result<Contents<'_>> {
        self.find(name).ok_or_else(|| format!("{name} is missing"))
    }

    pub fn text(&self, name: &str) -> Result<String> {
        self.read(name).map(|contents| String::from_utf8_lossy(&contents).into_owned())
    }

    pub fn json(&self, name: &str) -> Result<Value> {
        parse_json(&self.read(name)?).map_err(|error| format!("{name}: {error}"))
    }
}

/// Reads JSON the way Wallpaper Engine does, which does not mind comments, commas too many and a byte order mark.
pub fn parse_json(data: &[u8]) -> Result<Value> {
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let strict = match serde_json::from_slice(data) {
        Ok(value) => return Ok(value),
        Err(error) => error,
    };
    serde_json::from_slice(&tidy_json(data)).map_err(|_| strict.to_string())
}

/// Takes comments and commas in front of a closing bracket out.
fn tidy_json(data: &[u8]) -> Vec<u8> {
    let mut output: Vec<u8> = Vec::with_capacity(data.len());
    let mut in_text = false;
    let mut at = 0;
    while at < data.len() {
        let byte = data[at];
        if in_text {
            output.push(byte);
            if byte == b'\\' && at + 1 < data.len() {
                at += 1;
                output.push(data[at]);
            }
            in_text = byte != b'"';
        } else if data[at..].starts_with(b"//") {
            at += data[at..].iter().position(|&byte| byte == b'\n').unwrap_or(data.len() - at);
            continue;
        } else if data[at..].starts_with(b"/*") {
            at += data[at..].windows(2).position(|pair| pair == b"*/").map_or(data.len() - at, |length| length + 2);
            continue;
        } else {
            if matches!(byte, b']' | b'}') {
                let last = output.iter().rposition(|byte| !byte.is_ascii_whitespace());
                if let Some(last) = last.filter(|&last| output[last] == b',') {
                    output[last] = b' ';
                }
            }
            in_text = byte == b'"';
            output.push(byte);
        }
        at += 1;
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn forgives_untidy_json() {
        let text = "\u{feff}{ // a comment\n \"a\": [1, 2, ], /* another */ \"b\": \"x // y, ]\\\"\", }";
        assert_eq!(parse_json(text.as_bytes()).unwrap(), json!({ "a": [1, 2], "b": "x // y, ]\"" }));
        assert!(parse_json(b"{ \"a\": }").is_err());
    }

    #[test]
    fn stays_inside_the_folders() {
        let files = Files::assets(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").as_path());
        assert!(files.find("lib.rs").is_some());
        assert!(files.find("../Cargo.toml").is_none());
        assert!(files.find("..\\Cargo.toml").is_none());
        assert!(files.find("C:\\Windows\\win.ini").is_none());
        assert!(files.find("/Windows/win.ini").is_none());
    }
}
