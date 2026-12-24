//! A wallpaper as it lies in its folder: what it is called, which kind it is, and what the user can set.
//!
//! Each folder has a file `project.json` with a description. A preset is a folder without a wallpaper of its own. It
//! only has values for the properties of another one.

use crate::Result;
use crate::scene::files::parse_json;
use crate::scene::value::Value;
use serde_json::{Map, Value as Json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Scene,
    Video,
    Web,
    /// A picture that does not move.
    Picture,
    /// A program that draws to the desktop itself.
    Application,
}

#[derive(Clone, Debug, Default)]
pub struct Project {
    pub folder: PathBuf,
    /// The file to play. A preset takes it from the wallpaper that it belongs to.
    pub file: Option<PathBuf>,
    pub kind: Kind,
    pub title: String,
    pub description: String,
    pub preview: Option<PathBuf>,
    pub tags: Vec<String>,
    pub rating: String,
    /// The number of the wallpaper in the Workshop, or 0 if it does not come from there.
    pub id: u64,
    /// The number of the wallpaper that a preset belongs to.
    pub dependency: Option<u64>,
    /// The values of a preset.
    pub preset: BTreeMap<String, Value>,
    /// What the user can set, in the order in which it is shown.
    pub properties: Vec<Property>,
    /// Whether the wallpaper reacts to sound.
    pub audio: bool,
}

/// Something that the user can set.
#[derive(Clone, Debug, PartialEq)]
pub struct Property {
    pub name: String,
    /// The label, which may have tags of HTML in it.
    pub text: String,
    pub control: Control,
    pub default: Value,
    /// An expression that says when the property is of any use.
    pub condition: String,
    order: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Control {
    Check,
    Slider {
        min: f64,
        max: f64,
        step: f64,
        precision: usize,
    },
    Color,
    /// The labels and values of a list.
    Choice(Vec<(String, String)>),
    Text,
    File {
        kind: String,
    },
    Folder,
    /// A picture or video for a layer of a scene.
    Texture,
    /// A program or page that a click on the wallpaper opens.
    Shortcut,
    /// Only text between the others.
    Label,
    /// The title of all properties that follow.
    Group,
}

impl Project {
    /// Reads the description in a folder.
    pub fn open(folder: &Path) -> Result<Self> {
        let name = folder.join("project.json");
        let data = std::fs::read(&name).map_err(|error| format!("cannot read {}: {error}", name.display()))?;
        let json = parse_json(&data).map_err(|error| format!("{}: {error}", name.display()))?;
        Ok(Self::read(folder, &json))
    }

    /// Finds the wallpaper that a file belongs to. A file without a description is a wallpaper too.
    pub fn of(file: &Path) -> Result<Self> {
        if file.is_dir() {
            return Self::open(file);
        }
        let folder = file.parent().unwrap_or(Path::new("."));
        if let Ok(mut project) = Self::open(folder) {
            project.file = Some(file.to_owned());
            return Ok(project);
        }
        let kind = Kind::of(file).ok_or_else(|| format!("{} is not a wallpaper", file.display()))?;
        let title = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        Ok(Self { folder: folder.to_owned(), file: Some(file.to_owned()), kind, title, ..Self::default() })
    }

    fn read(folder: &Path, json: &Json) -> Self {
        let text = |name: &str| json[name].as_str().unwrap_or_default().trim().to_owned();
        let number = |json: &Json| json.as_u64().or_else(|| json.as_str()?.trim().parse().ok());
        let file = Some(text("file")).filter(|name| !name.is_empty()).map(|name| {
            let file = folder.join(name);
            // The description names the scene as it was before it was packed.
            let packed = file.with_extension("pkg");
            if !file.exists() && packed.exists() { packed } else { file }
        });
        let kind = match text("type").to_ascii_lowercase().as_str() {
            "scene" => Kind::Scene,
            "video" => Kind::Video,
            "web" => Kind::Web,
            "picture" | "image" => Kind::Picture,
            "application" => Kind::Application,
            _ => file.as_deref().and_then(Kind::of).unwrap_or_default(),
        };
        let general = &json["general"];
        let mut properties: Vec<_> = general["properties"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, json)| Property::read(name, json))
            .collect();
        properties.sort_by_key(|property| property.order);
        let folder_id = folder.file_name().and_then(|name| name.to_str()).and_then(|name| name.parse().ok());
        let preview = Some(text("preview")).filter(|name| !name.is_empty()).map(|name| folder.join(name));
        let tags = json["tags"].as_array().into_iter().flatten().filter_map(|tag| tag.as_str().map(str::to_owned));
        Self {
            folder: folder.to_owned(),
            file,
            kind,
            title: text("title"),
            description: text("description"),
            preview,
            tags: tags.collect(),
            rating: text("contentrating"),
            id: number(&json["workshopid"]).or(folder_id).unwrap_or_default(),
            dependency: number(&json["dependency"]),
            preset: values(json["preset"].as_object()),
            properties,
            audio: general["supportsaudioprocessing"].as_bool().unwrap_or_default(),
        }
    }

    /// The names of the properties with programs or pages that a click on the wallpaper opens.
    pub fn shortcuts(&self) -> Vec<String> {
        let shortcuts = self.properties.iter().filter(|property| property.control == Control::Shortcut);
        shortcuts.map(|property| property.name.clone()).collect()
    }

    /// The values that all properties have as long as the user changes nothing.
    pub fn defaults(&self) -> BTreeMap<String, Value> {
        let given = self.properties.iter().filter(|property| !property.default.is_none());
        given.map(|property| (property.name.clone(), property.default.clone())).collect()
    }
}

impl Kind {
    /// Guesses from the name of a file.
    pub fn of(file: &Path) -> Option<Self> {
        let extension = file.extension()?.to_str()?.to_ascii_lowercase();
        Some(match extension.as_str() {
            "pkg" | "json" => Self::Scene,
            "mp4" | "webm" | "mov" | "mkv" | "avi" | "wmv" | "m4v" => Self::Video,
            "html" | "htm" => Self::Web,
            "jpg" | "jpeg" | "png" | "bmp" | "webp" | "heic" | "avif" | "jxr" | "tif" | "tiff" | "gif" => Self::Picture,
            "exe" => Self::Application,
            _ => return None,
        })
    }
}

fn values(json: Option<&Map<String, Json>>) -> BTreeMap<String, Value> {
    let values = json.into_iter().flatten().map(|(name, json)| (name.clone(), Value::from_json(json)));
    values.filter(|(_, value)| !value.is_none()).collect()
}

impl Property {
    pub fn new(name: &str, text: &str, control: Control, default: Value, condition: &str) -> Self {
        let (name, text, condition) = (name.to_owned(), text.to_owned(), condition.to_owned());
        Self { name, text, control, default, condition, order: 0 }
    }

    fn read(name: &str, json: &Json) -> Self {
        let number = |name: &str, other: f64| Value::from_json(&json[name]).number().unwrap_or(other);
        let kind = json["type"].as_str().unwrap_or_default().to_ascii_lowercase();
        let value = Value::from_json(&json["value"]);
        let (control, default) = match kind.as_str() {
            "bool" => (Control::Check, Value::Bool(value.as_bool())),
            "slider" => {
                let whole = !json["fraction"].as_bool().unwrap_or_default();
                let precision = json["precision"].as_u64().map_or(if whole { 0 } else { 2 }, |digits| digits as usize);
                let step = number("step", if whole { 1.0 } else { 1.0 / 10_f64.powi(precision as i32) });
                let control = Control::Slider { min: number("min", 0.0), max: number("max", 100.0), step, precision };
                (control, Value::Number(value.as_number()))
            }
            "color" => (Control::Color, value.unpacked()),
            "combo" => {
                let options = json["options"].as_array().into_iter().flatten();
                let text = |json: &Json| Value::from_json(json).as_text();
                (Control::Choice(options.map(|json| (text(&json["label"]), text(&json["value"]))).collect()), value)
            }
            "textinput" => (Control::Text, Value::Text(value.as_text())),
            "file" => (Control::File { kind: json["fileType"].as_str().unwrap_or_default().to_owned() }, value),
            "directory" => (Control::Folder, value),
            "scenetexture" => (Control::Texture, value),
            "usershortcut" => (Control::Shortcut, value),
            "group" => (Control::Group, Value::None),
            _ => (Control::Label, Value::None),
        };
        Self {
            name: name.to_owned(),
            text: json["text"].as_str().unwrap_or_default().to_owned(),
            control,
            default,
            condition: json["condition"].as_str().unwrap_or_default().to_owned(),
            order: json["order"].as_i64().unwrap_or_default(),
        }
    }

    /// Turns a value that was saved somewhere into the form that the property has.
    pub fn convert(&self, value: &Value) -> Value {
        match &self.control {
            Control::Check => Value::Bool(value.as_bool()),
            Control::Slider { .. } => Value::Number(value.as_number()),
            Control::Color => value.clone().unpacked(),
            Control::Label | Control::Group => Value::None,
            _ => Value::Text(value.as_text()),
        }
    }

    /// Whether the property is of any use while all of them have certain values.
    pub fn applies(&self, values: &BTreeMap<String, Value>) -> bool {
        self.condition.trim().is_empty() || Expression::new(&self.condition, values).result()
    }
}

/// Works out conditions such as `clock.value == true && (style.value != '2' || !dark.value)`.
struct Expression<'a> {
    tokens: Vec<Token<'a>>,
    next: usize,
    values: &'a BTreeMap<String, Value>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Token<'a> {
    Word(&'a str),
    Text(&'a str),
    Sign(&'a str),
}

impl<'a> Expression<'a> {
    fn new(mut text: &'a str, values: &'a BTreeMap<String, Value>) -> Self {
        let mut tokens = Vec::new();
        while let Some(first) = text.chars().next() {
            let word = |letter: char| letter.is_alphanumeric() || matches!(letter, '_' | '.' | '$');
            let length = match first {
                '\'' | '"' => {
                    let inside = &text[1..];
                    let end = inside.find(first).unwrap_or(inside.len());
                    tokens.push(Token::Text(&inside[..end]));
                    (end + 2).min(text.len())
                }
                _ if word(first) => {
                    let end = text.find(|letter| !word(letter)).unwrap_or(text.len());
                    tokens.push(Token::Word(&text[..end]));
                    end
                }
                _ if first.is_whitespace() => first.len_utf8(),
                _ => {
                    let signs = ["===", "!==", "==", "!=", "<=", ">=", "&&", "||"];
                    let sign = signs.into_iter().find(|sign| text.starts_with(sign));
                    let end = sign.map_or(first.len_utf8(), str::len);
                    tokens.push(Token::Sign(&text[..end]));
                    end
                }
            };
            text = &text[length..];
        }
        Self { tokens, next: 0, values }
    }

    fn result(mut self) -> bool {
        self.either().as_bool()
    }

    /// Takes the next sign if it is one of these.
    fn sign(&mut self, signs: &[&str]) -> Option<&'a str> {
        let Some(Token::Sign(sign)) = self.tokens.get(self.next) else { return None };
        signs.contains(sign).then(|| {
            self.next += 1;
            *sign
        })
    }

    fn either(&mut self) -> Value {
        let mut value = self.both();
        while self.sign(&["||"]).is_some() {
            let other = self.both();
            value = if value.as_bool() { value } else { other };
        }
        value
    }

    fn both(&mut self) -> Value {
        let mut value = self.comparison();
        while self.sign(&["&&"]).is_some() {
            let other = self.comparison();
            value = if value.as_bool() { other } else { value };
        }
        value
    }

    fn comparison(&mut self) -> Value {
        let value = self.single();
        let Some(sign) = self.sign(&["===", "!==", "==", "!=", "<=", ">=", "<", ">"]) else { return value };
        let other = self.single();
        let numbers = value.number().zip(other.number());
        let same = numbers.map_or_else(|| value.as_text() == other.as_text(), |(a, b)| a == b);
        let less = numbers.is_some_and(|(a, b)| a < b);
        Value::Bool(match sign {
            "==" | "===" => same,
            "!=" | "!==" => !same,
            "<" => less,
            "<=" => less || same,
            ">" => numbers.is_some() && !less && !same,
            _ => numbers.is_some() && !less,
        })
    }

    fn single(&mut self) -> Value {
        if self.sign(&["!"]).is_some() {
            return Value::Bool(!self.single().as_bool());
        }
        if self.sign(&["("]).is_some() {
            let value = self.either();
            self.sign(&[")"]);
            return value;
        }
        let token = self.tokens.get(self.next).copied();
        self.next += 1;
        match token {
            Some(Token::Text(text)) => Value::Text(text.to_owned()),
            Some(Token::Word("true")) => Value::Bool(true),
            Some(Token::Word("false")) => Value::Bool(false),
            Some(Token::Word(word)) => match word.parse() {
                Ok(number) => Value::Number(number),
                Err(_) => self.values.get(word.strip_suffix(".value").unwrap_or(word)).cloned().unwrap_or_default(),
            },
            _ => Value::None,
        }
    }
}

/// Takes the tags out of a label, and puts letters in the place of codes such as `&amp;`.
pub fn plain_text(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find(['<', '&']) {
        text.push_str(&rest[..start]);
        rest = &rest[start..];
        let is_tag = rest.starts_with('<');
        let end = rest.find(if is_tag { '>' } else { ';' }).filter(|&end| is_tag || end < 10);
        let Some(end) = end else {
            text.push_str(&rest[..1]);
            rest = &rest[1..];
            continue;
        };
        let inside = &rest[1..end];
        if is_tag {
            let name = inside.trim_start_matches('/').split([' ', '/']).next().unwrap_or_default();
            let breaks = ["br", "p", "div", "h1", "h2", "h3", "h4", "h5", "li", "hr"];
            if breaks.contains(&name.to_ascii_lowercase().as_str()) {
                text.push('\n');
            }
        } else {
            let code = |text: &str| match text.strip_prefix(['x', 'X']) {
                Some(digits) => u32::from_str_radix(digits, 16).ok(),
                None => text.parse().ok(),
            };
            match inside {
                "amp" => text.push('&'),
                "lt" => text.push('<'),
                "gt" => text.push('>'),
                "quot" => text.push('"'),
                "apos" => text.push('\''),
                "nbsp" | "emsp" | "ensp" | "thinsp" => text.push(' '),
                _ => text.extend(inside.strip_prefix('#').and_then(code).and_then(char::from_u32)),
            }
        }
        rest = &rest[end + 1..];
    }
    text.push_str(rest);
    // Some authors move their labels with invisible letters.
    let seen = |letter: &char| !matches!(letter, '\u{200b}'..='\u{200f}' | '\u{feff}' | '\r');
    let lines: String = text.chars().filter(seen).collect();
    lines.lines().map(str::trim).filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_descriptions() {
        let project = Project::read(
            Path::new(r"C:\wallpapers\1234"),
            &json!({
                "title": "Lake ", "file": "index.html", "type": "Web", "tags": ["Nature"], "dependency": "99",
                "preset": { "speed": 3, "_d0": null },
                "general": { "supportsaudioprocessing": true, "properties": {
                    "speed": { "type": "slider", "min": 0.5, "max": 4, "value": "2", "fraction": true, "order": 2 },
                    "style": { "type": "combo", "value": "b", "order": 1,
                               "options": [{ "label": "A", "value": "a" }, { "label": "B", "value": "b" }] },
                    "note": { "text": "<b>Hi</b>", "order": 3 },
                } },
            }),
        );
        assert_eq!((project.kind, project.id, project.dependency), (Kind::Web, 1234, Some(99)));
        assert_eq!((project.title.as_str(), project.audio), ("Lake", true));
        let names: Vec<_> = project.properties.iter().map(|property| property.name.as_str()).collect();
        assert_eq!(names, ["style", "speed", "note"]);
        assert_eq!(project.properties[1].control, Control::Slider { min: 0.5, max: 4.0, step: 0.01, precision: 2 });
        assert_eq!(project.defaults()["speed"], Value::Number(2.0));
        assert_eq!(project.preset, BTreeMap::from([("speed".to_owned(), Value::Number(3.0))]));
    }

    #[test]
    fn evaluates_conditions() {
        let values = BTreeMap::from([
            ("clock".to_owned(), Value::Bool(true)),
            ("style".to_owned(), Value::Text("2".to_owned())),
            ("size".to_owned(), Value::Number(5.0)),
        ]);
        let result = |text: &str| Expression::new(text, &values).result();
        assert!(result("clock.value == true && style.value == '2'"));
        assert!(result("style.value == 2") && result("style.value === \"2\""));
        assert!(!result("clock.value != true || (style.value == '1' && size.value > 3)"));
        assert!(result("!(size.value <= 3)") && result("clock.value") && !result("!clock.value"));
        assert!(!result("missing.value == true"));
    }

    #[test]
    fn removes_tags() {
        assert_eq!(plain_text("&emsp;<strong>API key:</strong><em><br>a &amp; b &#x41;</em>"), "API key:\na & b A");
        assert_eq!(plain_text("5 < 6 & 7"), "5 < 6 & 7");
        assert_eq!(plain_text("\u{200e} \u{200e}<small>#1</small>"), "#1");
    }
}
