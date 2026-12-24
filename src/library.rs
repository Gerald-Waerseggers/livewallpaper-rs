//! Finds wallpapers: the ones that Steam has downloaded, the ones that come with Wallpaper Engine, and the user's own.
//!
//! A wallpaper is named by its number in the Workshop, or by the path of its folder or file. So the settings stay true
//! when Steam moves to another drive.

use crate::project::{Control, Kind, Project};
use crate::settings::{self, Settings, Values};
use crate::{Result, builtin};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::w;

/// The number of Wallpaper Engine on Steam.
const APP: &str = "431960";
/// How deep to look into the user's own folders, and how much to list at most.
const DEPTH: usize = 4;
const MOST: usize = 5000;

#[derive(Clone, Debug, Default)]
pub struct Library {
    /// The folder of Wallpaper Engine, whose files scenes are made with.
    pub engine: Option<PathBuf>,
    /// The folders with everything from the Workshop, one for each drive that Steam uses.
    workshops: Vec<PathBuf>,
    /// The user's own folders.
    folders: Vec<PathBuf>,
    /// The addresses of pages in the internet.
    pages: Vec<String>,
}

/// Where a wallpaper comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Workshop,
    /// It came with Wallpaper Engine.
    Sample,
    Own,
}

/// A wallpaper in a list.
#[derive(Clone, Debug)]
pub struct Item {
    pub name: String,
    pub project: Project,
    pub origin: Origin,
    /// When it was changed or downloaded the last time.
    pub time: SystemTime,
    /// In bytes, if this is known.
    pub size: Option<u64>,
    /// Why it cannot be played.
    pub problem: Option<String>,
}

impl Library {
    pub fn find(settings: &settings::Library) -> Self {
        let steam = steam_folders();
        let given = Some(PathBuf::from(&settings.wallpaper_engine)).filter(|path| !path.as_os_str().is_empty());
        let installed = steam.iter().map(|steam| steam.join("common").join("wallpaper_engine"));
        let engine = given.into_iter().chain(installed).find(|folder| folder.join("assets").is_dir());
        let mut workshops: Vec<_> = steam.iter().map(|steam| steam.join("workshop/content").join(APP)).collect();
        workshops.retain(|folder| folder.is_dir());
        let folders = settings.folders.iter().map(PathBuf::from).collect();
        Self { engine, workshops, folders, pages: settings.pages.clone() }
    }

    /// The files that come with Wallpaper Engine for all scenes.
    pub fn assets(&self) -> Option<PathBuf> {
        self.engine.as_ref().map(|engine| engine.join("assets"))
    }

    /// The folder or file of a wallpaper, if it is there.
    pub fn path(&self, name: &str) -> Option<PathBuf> {
        if is_number(name) {
            self.workshops.iter().map(|folder| folder.join(name)).find(|folder| folder.is_dir())
        } else {
            Some(PathBuf::from(name)).filter(|path| path.is_absolute() && path.exists())
        }
    }

    /// Whether a wallpaper can be shown, as far as this can be told without looking into it.
    pub fn has(&self, name: &str) -> bool {
        is_page(name) || self.path(name).is_some()
    }

    /// The name of a wallpaper that is in a folder or file.
    pub fn name(&self, path: &Path) -> String {
        let is_in = |folder: &Path| {
            let id = folder.file_name()?.to_str()?;
            let parent = folder.parent()?;
            (is_number(id) && self.workshops.iter().any(|workshop| is_same(workshop, parent))).then(|| id.to_owned())
        };
        is_in(path).or_else(|| is_in(path.parent()?)).unwrap_or_else(|| {
            // What has a description is known by its folder.
            let folder = path.parent().filter(|folder| path.is_file() && folder.join("project.json").is_file());
            folder.unwrap_or(path).to_string_lossy().replace('/', r"\")
        })
    }

    /// Reads the description of a wallpaper. For a preset this is the one of the wallpaper that it belongs to, with the
    /// values of the preset.
    pub fn open(&self, name: &str) -> Result<Project> {
        if is_page(name) {
            let title = name.split("://").nth(1).unwrap_or(name).trim_end_matches('/').to_owned();
            return Ok(Project { kind: Kind::Web, title, file: Some(name.into()), audio: true, ..Project::default() });
        }
        let path = self.path(name).ok_or_else(|| format!("the wallpaper {name} is not there"))?;
        let mut project = Project::of(&path)?;
        if let (None, Some(base)) = (&project.file, project.dependency) {
            let folder = self.path(&base.to_string());
            let folder = folder.ok_or_else(|| format!("it belongs to the wallpaper {base}, which is not there"))?;
            let base = Project::open(&folder)?;
            for property in &base.properties {
                // Pictures that belong to the preset are in its own folder.
                if matches!(property.control, Control::File { .. } | Control::Texture | Control::Folder)
                    && let Some(value) = project.preset.get_mut(&property.name)
                {
                    let file = path.join(value.as_text());
                    if !value.as_text().is_empty() && file.exists() {
                        *value = crate::scene::value::Value::Text(file.to_string_lossy().into_owned());
                    }
                }
            }
            let Project { title, description, preview, tags, rating, id, preset, dependency, .. } = project;
            project = Project { title, description, preview, tags, rating, id, preset, dependency, ..base };
        }
        match &project.file {
            Some(file) if file.is_file() => Ok(project),
            Some(file) => Err(format!("{} is missing", file.display())),
            None => Err("its description names no file".to_owned()),
        }
    }

    /// Everything that there is.
    pub fn all(&self) -> Vec<Item> {
        let mut items = Vec::new();
        for workshop in &self.workshops {
            let known = downloads(workshop);
            for folder in folders_in(workshop) {
                let id = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let download = known.get(&id);
                let mut item = self.item(id, Origin::Workshop, &folder);
                if let Some(&(size, time)) = download {
                    (item.size, item.time) = (Some(size), UNIX_EPOCH + Duration::from_secs(time));
                }
                items.push(item);
            }
        }
        if let Some(engine) = &self.engine {
            for (folder, origin) in [("myprojects", Origin::Own), ("defaultprojects", Origin::Sample)] {
                let folders = folders_in(&engine.join("projects").join(folder));
                items.extend(folders.into_iter().map(|folder| self.item(self.name(&folder), origin, &folder)));
            }
        }
        let mut seen = HashSet::new();
        for folder in &self.folders {
            if folder.is_file() {
                items.push(self.item(self.name(folder), Origin::Own, folder));
            } else {
                self.search(folder, DEPTH, &mut seen, &mut items);
            }
        }
        items.extend(self.pages.iter().map(|page| self.item(page.clone(), Origin::Own, Path::new(page))));
        items
    }

    /// Looks for wallpapers in a folder and in the folders inside of it.
    fn search(&self, folder: &Path, depth: usize, seen: &mut HashSet<PathBuf>, items: &mut Vec<Item>) {
        if depth == 0 || items.len() >= MOST || !seen.insert(folder.to_owned()) {
            return;
        }
        if folder.join("project.json").is_file() {
            items.push(self.item(self.name(folder), Origin::Own, folder));
            return;
        }
        let Ok(entries) = std::fs::read_dir(folder) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                self.search(&path, depth - 1, seen, items);
            } else if matches!(Kind::of(&path), Some(Kind::Video | Kind::Picture | Kind::Web)) && items.len() < MOST {
                items.push(self.item(path.to_string_lossy().into_owned(), Origin::Own, &path));
            }
        }
    }

    fn item(&self, name: String, origin: Origin, path: &Path) -> Item {
        let (project, problem) = match self.open(&name) {
            Ok(project) => (project, None),
            Err(problem) => (Project::of(path).unwrap_or_default(), Some(problem)),
        };
        let info = std::fs::metadata(path).ok();
        let time = info.as_ref().and_then(|info| info.modified().ok()).unwrap_or(UNIX_EPOCH);
        let size = info.filter(|info| info.is_file()).map(|info| info.len());
        Item { name, project, origin, time, size, problem }
    }
}

/// The values of everything that can be set: the ones that the author chose, those of a preset, and those of the user.
pub fn values(project: &Project, settings: &Settings, name: &str) -> Values {
    let everywhere = builtin::properties(project);
    let mut values: Values = everywhere.into_iter().map(|property| (property.name, property.default)).collect();
    values.extend(project.defaults());
    let own = settings.wallpapers.get(name);
    for (name, value) in project.preset.iter().chain(own.into_iter().flatten()) {
        let property = project.properties.iter().find(|property| property.name == *name);
        let value = property.map_or_else(|| value.clone(), |property| property.convert(value));
        if !value.is_none() {
            values.insert(name.clone(), value);
        }
    }
    values
}

/// Whether a wallpaper is a page in the internet.
pub fn is_page(name: &str) -> bool {
    ["https://", "http://"]
        .iter()
        .any(|scheme| name.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme)))
}

fn is_number(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_same(one: &Path, other: &Path) -> bool {
    let plain = |path: &Path| path.to_string_lossy().replace('/', r"\").trim_end_matches('\\').to_lowercase();
    plain(one) == plain(other)
}

fn folders_in(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let is_wallpaper = |path: &PathBuf| path.join("project.json").is_file();
    let mut folders: Vec<_> = entries.map(|entry| entry.path()).filter(is_wallpaper).collect();
    folders.sort();
    folders
}

/// The `steamapps` folders of all drives that Steam uses.
fn steam_folders() -> Vec<PathBuf> {
    let Some(steam) = steam_folder() else { return Vec::new() };
    let own = steam.join("steamapps");
    let list = Entry::read(&std::fs::read_to_string(own.join("libraryfolders.vdf")).unwrap_or_default());
    let libraries = list.iter().flat_map(|(_, list)| list.entries());
    let paths = libraries.filter_map(|(_, library)| library.get("path")?.text());
    let mut folders: Vec<_> = paths.map(|path| Path::new(path).join("steamapps")).collect();
    if !folders.iter().any(|folder| is_same(folder, &own)) {
        folders.push(own);
    }
    folders
}

fn steam_folder() -> Option<PathBuf> {
    let mut path = [0_u16; 1024];
    let mut size = size_of_val(&path) as u32;
    let (key, name) = (w!(r"Software\Valve\Steam"), w!("SteamPath"));
    let data = Some(path.as_mut_ptr().cast());
    let found = unsafe { RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_SZ, None, data, Some(&mut size)) };
    let length = path.iter().position(|&unit| unit == 0).unwrap_or(path.len());
    let path = String::from_utf16_lossy(&path[..length]).replace('/', r"\");
    (found == ERROR_SUCCESS && !path.is_empty()).then(|| PathBuf::from(path))
}

/// The sizes of everything that Steam has downloaded into a folder, and when that was changed.
fn downloads(workshop: &Path) -> BTreeMap<String, (u64, u64)> {
    let list = workshop.ancestors().nth(2).map(|folder| folder.join(format!("appworkshop_{APP}.acf")));
    let text = list.and_then(|list| std::fs::read_to_string(list).ok()).unwrap_or_default();
    let list = Entry::read(&text);
    let items = list.iter().filter_map(|(_, list)| list.get("WorkshopItemsInstalled")).flat_map(Entry::entries);
    let number = |item: &Entry, name: &str| item.get(name)?.text()?.parse().ok();
    items.filter_map(|(id, item)| Some((id.clone(), (number(item, "size")?, number(item, "timeupdated")?)))).collect()
}

/// What the files of Steam are made of: names with a text or with more names.
#[derive(Debug, PartialEq)]
enum Entry {
    Text(String),
    List(Vec<(String, Entry)>),
}

impl Entry {
    fn read(text: &str) -> Vec<(String, Self)> {
        Self::list(&mut text.chars())
    }

    fn list(letters: &mut std::str::Chars) -> Vec<(String, Self)> {
        let mut list = Vec::new();
        let mut name = None;
        while let Some(letter) = letters.next() {
            match letter {
                '"' => {
                    let mut text = String::new();
                    while let Some(letter) = letters.next() {
                        match letter {
                            '"' => break,
                            '\\' => text.extend(letters.next()),
                            _ => text.push(letter),
                        }
                    }
                    match name.take() {
                        Some(name) => list.push((name, Self::Text(text))),
                        None => name = Some(text),
                    }
                }
                '{' => list.push((name.take().unwrap_or_default(), Self::List(Self::list(letters)))),
                '}' => break,
                _ => {}
            }
        }
        list
    }

    fn entries(&self) -> &[(String, Self)] {
        if let Self::List(entries) = self { entries } else { &[] }
    }

    fn get(&self, name: &str) -> Option<&Self> {
        self.entries().iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, entry)| entry)
    }

    fn text(&self) -> Option<&str> {
        if let Self::Text(text) = self { Some(text) } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::value::Value;

    #[test]
    fn reads_the_lists_of_steam() {
        let text = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\Steam \\\"2\\\"\"\n\t\t\"apps\"\n\t\t{\n\t\t\t\"431960\"\t\"12\"\n\t\t}\n\t}\n}\n";
        let list = Entry::read(text);
        assert_eq!((list.len(), list[0].0.as_str()), (1, "libraryfolders"));
        let library = &list[0].1.entries()[0].1;
        assert_eq!(library.get("path").unwrap().text(), Some(r#"D:\Steam "2""#));
        assert_eq!(library.get("Apps").unwrap().get(APP), Some(&Entry::Text("12".to_owned())));
        assert!(Entry::read("").is_empty());
    }

    /// Makes some wallpapers in a folder.
    fn example(name: &str) -> (PathBuf, Library) {
        let root = std::env::temp_dir().join(format!("livewallpaper-rs-{name}-{}", std::process::id()));
        _ = std::fs::remove_dir_all(&root);
        let write = |file: &str, text: &str| {
            let file = root.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        let properties = r#"{ "speed": { "type": "slider", "value": 2 }, "back": { "type": "file", "value": "" } }"#;
        let lake = format!(
            r#"{{ "file": "index.html", "type": "web", "title": "Lake", "general": {{ "properties": {properties} }} }}"#
        );
        write(r"workshop\1\project.json", &lake);
        write(r"workshop\1\index.html", "");
        let preset = r#"{ "dependency": "1", "title": "Night", "preset": { "speed": "3", "back": "moon.jpg" } }"#;
        write(r"workshop\2\project.json", preset);
        write(r"workshop\2\moon.jpg", "");
        write(r"workshop\3\project.json", r#"{ "dependency": "99", "title": "Lost" }"#);
        write(r"own\films\sea.mp4", "");
        write(r"own\notes.txt", "");
        write(r"own\page\project.json", &lake);
        write(r"own\page\index.html", "");
        let (workshops, folders) = (vec![root.join("workshop")], vec![root.join("own")]);
        let library = Library { workshops, folders, ..Library::default() };
        (root, library)
    }

    #[test]
    fn lists_wallpapers_and_finds_them_again() {
        let (root, library) = example("library");
        let items = library.all();
        let mut titles: Vec<_> = items.iter().map(|item| (item.project.title.as_str(), item.project.kind)).collect();
        titles.sort_by_key(|(title, _)| *title);
        let expected = [
            ("Lake", Kind::Web),
            ("Lake", Kind::Web),
            ("Lost", Kind::Scene),
            ("Night", Kind::Web),
            ("sea", Kind::Video),
        ];
        assert_eq!(titles, expected);
        assert_eq!(items.iter().filter(|item| item.problem.is_some()).count(), 1);
        for item in &items {
            let path = library.path(&item.name).unwrap();
            assert_eq!(library.name(&path), item.name);
        }
        assert_eq!(library.name(&root.join(r"workshop\1\index.html")), "1");
        assert_eq!(library.name(&root.join("own/page/index.html")), root.join(r"own\page").to_string_lossy());
        assert!(library.path("4").is_none() && library.path("index.html").is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn mixes_the_values() {
        let (root, library) = example("values");
        let preset = library.open("2").unwrap();
        assert_eq!(preset.file.as_deref(), Some(&*root.join(r"workshop\1\index.html")));
        let mut settings = Settings::default();
        let plain = values(&preset, &settings, "2");
        assert_eq!(plain["speed"], Value::Number(3.0));
        assert_eq!(plain["back"].as_text(), root.join(r"workshop\2\moon.jpg").to_string_lossy());
        let own = Values::from([
            ("speed".to_owned(), Value::Text("5".to_owned())),
            ("volume".to_owned(), Value::Number(10.0)),
        ]);
        settings.wallpapers.insert("2".to_owned(), own);
        let changed = values(&preset, &settings, "2");
        assert_eq!((&changed["speed"], &changed["volume"]), (&Value::Number(5.0), &Value::Number(10.0)));
        assert_eq!(values(&library.open("1").unwrap(), &settings, "1")["speed"], Value::Number(2.0));
        assert!(library.open("3").unwrap_err().contains("99"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
