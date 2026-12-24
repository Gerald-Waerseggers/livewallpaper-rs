//! Reads the packages that scene wallpapers come in.
//!
//! A `.pkg` file is a list of files: a version such as `PKGV0024`, the number of files, for each file its name,
//! position and size, and after that the contents, one after another. Nothing in it is compressed. The file is mapped
//! into memory instead of read, so a package of 250 MB costs only the parts that are looked at.

use super::reader::Reader;
use crate::Result;
use crate::mapped::{Contents, Mapped};
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

pub struct Package {
    file: Arc<Mapped>,
    version: u32,
    /// By name in lower case: the scenes do not always write a name the way the package does.
    entries: HashMap<String, Entry>,
}

struct Entry {
    name: String,
    place: Range<usize>,
}

impl Package {
    pub fn open(path: &Path) -> Result<Self> {
        let file = Mapped::open(path)?;
        let mut reader = Reader::new(&file);
        let version = reader.sized_text()?;
        let version = version.strip_prefix("PKGV").and_then(|number| number.parse().ok());
        let version = version.ok_or_else(|| format!("{} is not a wallpaper package", path.display()))?;
        let count = reader.count(12)?;
        let mut list = Vec::with_capacity(count);
        for _ in 0..count {
            list.push((reader.sized_text()?, reader.u32()? as usize, reader.u32()? as usize));
        }
        let contents = reader.position();
        let mut entries = HashMap::with_capacity(count);
        for (name, offset, size) in list {
            let place = contents + offset..contents + offset + size;
            if place.end > file.len() {
                return Err(format!("{} is cut off: {name} should end at byte {}", path.display(), place.end));
            }
            entries.insert(name.to_lowercase(), Entry { name, place });
        }
        Ok(Self { file: Arc::new(file), version, entries })
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn get(&self, name: &str) -> Option<Contents> {
        self.entries.get(&name.to_lowercase()).map(|entry| Contents::part(&self.file, entry.place.clone()))
    }

    /// The names and sizes of all files, sorted by name.
    pub fn list(&self) -> Vec<(&str, usize)> {
        let mut list: Vec<_> = self.entries.values().map(|entry| (entry.name.as_str(), entry.place.len())).collect();
        list.sort_unstable();
        list
    }
}
