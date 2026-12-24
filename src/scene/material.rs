//! Models, materials and effects: the small JSON files that say how a layer is drawn.
//!
//! A model names a material. A material names a shader with its textures, switches and values. An effect is a list of
//! passes that change a picture one after the other: each has a material, may draw to a buffer of the effect, and may
//! read from such buffers.

use super::files::Files;
use super::shader::program::Combos;
use super::value::{Setting, Value, Vector};
use crate::Result;
use serde_json::Value as Json;
use windows::Win32::Graphics::Dxgi::Common::*;

/// How something is put on top of what is there already.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Blending {
    #[default]
    Normal,
    Translucent,
    Additive,
    AlphaToCoverage,
    Screen,
    Multiply,
    Subtractive,
    Exclusion,
    Lighten,
    Darken,
    Modulate2x,
    NegativeTint,
    InverseMultiply,
    ModulatedAdditive,
}

impl Blending {
    pub fn new(name: &str) -> Self {
        match name.to_ascii_lowercase().as_str() {
            "translucent" | "translucentrgba" => Self::Translucent,
            "additive" => Self::Additive,
            "alphatocoverage" => Self::AlphaToCoverage,
            "screen" => Self::Screen,
            "multiply" => Self::Multiply,
            "subtractive" => Self::Subtractive,
            "exclusion" => Self::Exclusion,
            "lighten" => Self::Lighten,
            "darken" => Self::Darken,
            "modulate2x" => Self::Modulate2x,
            "negativetint" => Self::NegativeTint,
            "inversemultiply" => Self::InverseMultiply,
            "modulatedadditive" => Self::ModulatedAdditive,
            _ => Self::Normal,
        }
    }

    /// Whether something with this mode lets through what is behind it.
    pub fn is_sheer(self) -> bool {
        !matches!(self, Self::Normal | Self::AlphaToCoverage)
    }

    /// The value of the switch `NATIVEBLENDPREP`, with which some shaders get their color ready for the mode.
    pub fn preparation(self) -> i32 {
        match self {
            Self::Normal | Self::Translucent | Self::Subtractive => 0,
            Self::Additive => 1,
            Self::AlphaToCoverage => 2,
            Self::Modulate2x => 4,
            _ => 3,
        }
    }
}

/// A texture that follows the user or the music.
#[derive(Clone, Debug, PartialEq)]
pub enum UserTexture {
    /// The name of a property that holds a file.
    Property(String),
    /// The picture of what is playing, or of what played before that.
    Thumbnail { previous: bool },
}

/// One pass of a material.
#[derive(Clone, Debug, Default)]
pub struct Material {
    pub shader: String,
    pub blending: Blending,
    /// Whether the back of triangles is left out.
    pub cull: bool,
    pub depth_test: bool,
    pub depth_write: bool,
    pub color_write: bool,
    pub textures: Vec<Option<String>>,
    pub user_textures: Vec<Option<UserTexture>>,
    pub combos: Combos,
    /// Values by the names that the shader gives them in its comments.
    pub constants: Vec<(String, Setting)>,
}

impl Material {
    /// Reads the first pass, which is the only one that anything uses.
    pub fn load(files: &Files, name: &str) -> Result<Self> {
        let json = files.json(name)?;
        let pass = json["passes"].get(0).ok_or_else(|| format!("{name} has no pass"))?;
        let mut material = Self::read(pass);
        if material.shader.is_empty() {
            return Err(format!("{name} has no shader"));
        }
        // This is the other way to follow a property: its name comes first, and then the name of the value.
        for (property, constant) in pass["usershadervalues"].as_object().into_iter().flatten() {
            let Some(constant) = constant.as_str() else { continue };
            let setting = Setting::read(&serde_json::json!({ "user": property, "value": null }));
            material.set(constant, setting);
        }
        Ok(material)
    }

    fn read(json: &Json) -> Self {
        let disabled = |name: &str| json[name].as_str().is_some_and(|text| text.eq_ignore_ascii_case("disabled"));
        let mut material = Self {
            shader: json["shader"].as_str().unwrap_or_default().to_owned(),
            blending: Blending::new(json["blending"].as_str().unwrap_or_default()),
            cull: !json["cullmode"].as_str().is_some_and(|mode| mode.eq_ignore_ascii_case("nocull")),
            depth_test: !disabled("depthtest"),
            depth_write: !disabled("depthwrite"),
            color_write: !disabled("colorwrite"),
            ..Self::default()
        };
        material.change(json);
        material
    }

    /// Applies what a scene says about its own use of the material.
    pub fn change(&mut self, json: &Json) {
        for (index, texture) in json["textures"].as_array().into_iter().flatten().enumerate() {
            if let Some(name) = texture.as_str().filter(|name| !name.is_empty()) {
                put(&mut self.textures, index, name.to_owned());
            }
        }
        for (index, texture) in json["usertextures"].as_array().into_iter().flatten().enumerate() {
            let texture = match (texture, texture["name"].as_str()) {
                (Json::String(name), _) if !name.is_empty() => UserTexture::Property(name.clone()),
                (_, Some("$mediaThumbnail")) => UserTexture::Thumbnail { previous: false },
                (_, Some("$mediaPreviousThumbnail")) => UserTexture::Thumbnail { previous: true },
                (_, Some(name)) if !name.is_empty() => UserTexture::Property(name.to_owned()),
                _ => continue,
            };
            put(&mut self.user_textures, index, texture);
        }
        for (name, value) in json["combos"].as_object().into_iter().flatten() {
            let value = Value::from_json(value).as_number() as i32;
            self.combos.insert(name.to_uppercase(), value);
        }
        for (name, value) in json["constantshadervalues"].as_object().into_iter().flatten() {
            self.set(name, Setting::read(value));
        }
    }

    fn set(&mut self, name: &str, setting: Setting) {
        match self.constants.iter_mut().find(|(known, _)| known.eq_ignore_ascii_case(name)) {
            Some((_, known)) => *known = setting,
            None => self.constants.push((name.to_owned(), setting)),
        }
    }
}

fn put<T>(list: &mut Vec<Option<T>>, index: usize, item: T) {
    // No shader has more places for textures than this.
    if index < 16 {
        if list.len() <= index {
            list.resize_with(index + 1, || None);
        }
        list[index] = Some(item);
    }
}

/// What an image layer shows.
#[derive(Clone, Debug, Default)]
pub struct Model {
    pub material: String,
    /// The file with the bones of a picture that can be bent.
    pub puppet: Option<String>,
    /// The layer is as large as its texture.
    pub auto_size: bool,
    pub size: Option<[f32; 2]>,
    /// The part of the picture that was not cut off is this far from the middle.
    pub crop_offset: [f32; 2],
    /// The layer covers the screen, whatever the camera does.
    pub fullscreen: bool,
    /// The layer covers the whole scene.
    pub project: bool,
    /// The layer shows what is behind it.
    pub passthrough: bool,
    pub solid: bool,
}

impl Model {
    pub fn load(files: &Files, name: &str) -> Result<Self> {
        let json = files.json(name)?;
        let flag = |name: &str| json[name].as_bool().unwrap_or_default();
        let number = |name: &str| json[name].as_f64().map(|value| value as f32);
        Ok(Self {
            material: json["material"].as_str().ok_or_else(|| format!("{name} has no material"))?.to_owned(),
            puppet: json["puppet"].as_str().map(str::to_owned),
            auto_size: flag("autosize"),
            size: number("width").zip(number("height")).map(|(width, height)| [width, height]),
            crop_offset: Value::from_json(&json["cropoffset"]).as_floats(),
            fullscreen: flag("fullscreen"),
            project: flag("projectlayer"),
            passthrough: flag("passthrough"),
            solid: flag("solidlayer"),
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct Effect {
    pub passes: Vec<EffectPass>,
    pub buffers: Vec<Buffer>,
}

#[derive(Clone, Debug)]
pub enum EffectPass {
    Draw {
        material: String,
        /// The buffer to draw to. Without one, the result is the new picture.
        target: Option<String>,
        /// Which buffers are read in which places.
        bind: Vec<Bind>,
        conditions: Conditions,
    },
    Copy {
        source: String,
        target: String,
    },
    Swap {
        source: String,
        target: String,
    },
}

#[derive(Clone, Debug)]
pub struct Bind {
    pub slot: usize,
    pub name: String,
    pub conditions: Conditions,
}

/// The switches with which a part of an effect is used. One of the lists has to be fulfilled.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Conditions(Vec<Vec<(String, i32)>>);

/// A picture that the passes of an effect use among themselves.
#[derive(Clone, Debug)]
pub struct Buffer {
    pub name: String,
    pub size: BufferSize,
    /// Without one, the buffer has the format of the screen.
    pub format: Option<DXGI_FORMAT>,
    /// Whether the picture starts again behind its edges.
    pub repeat: bool,
    pub conditions: Conditions,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BufferSize {
    /// The size of the layer divided by this number.
    Part(f32),
    /// The size of the layer, made to fit into a square with this side.
    Fit(f32),
    Fixed([f32; 2]),
}

impl Conditions {
    fn read(json: &Json) -> Self {
        let read = |json: &Json| {
            let switches = json.as_object().into_iter().flatten();
            switches.map(|(name, value)| (name.to_uppercase(), value.as_i64().unwrap_or(1) as i32)).collect()
        };
        match json {
            Json::Array(all) => Self(all.iter().map(read).collect()),
            Json::Object(_) => Self(vec![read(json)]),
            _ => Self::default(),
        }
    }

    pub fn allow(&self, combos: &Combos) -> bool {
        let on = |(name, value): &(String, i32)| combos.get(name).copied().unwrap_or_default() == *value;
        self.0.is_empty() || self.0.iter().any(|switches| switches.iter().all(on))
    }
}

impl Effect {
    pub fn load(files: &Files, name: &str) -> Result<Self> {
        let json = files.json(name)?;
        let list = |name: &str| json[name].as_array().cloned().unwrap_or_default();
        let text = |json: &Json, name: &str| json[name].as_str().unwrap_or_default().to_owned();
        let bind = |json: &Json| {
            let (slot, name) = (json["index"].as_u64()? as usize, json["name"].as_str()?.to_owned());
            Some(Bind { slot, name, conditions: Conditions::read(&json["conditions"]) })
        };
        let passes = list("passes");
        let passes = passes.iter().filter_map(|pass| {
            let (source, target) = (text(pass, "source"), text(pass, "target"));
            Some(match pass["command"].as_str() {
                Some("copy") => EffectPass::Copy { source, target },
                Some("swap") => EffectPass::Swap { source, target },
                Some(_) => return None,
                None => EffectPass::Draw {
                    material: pass["material"].as_str()?.to_owned(),
                    target: Some(target).filter(|target| !target.is_empty()),
                    bind: pass["bind"].as_array().into_iter().flatten().filter_map(bind).collect(),
                    conditions: Conditions::read(&pass["conditions"]),
                },
            })
        });
        let buffers = list("fbos");
        let buffers = buffers.iter().map(|buffer| {
            let number = |name: &str| buffer[name].as_f64().filter(|&number| number > 0.0).map(|number| number as f32);
            Buffer {
                name: text(buffer, "name"),
                size: match (number("fit"), number("width"), number("height")) {
                    (Some(side), ..) => BufferSize::Fit(side),
                    (None, Some(width), Some(height)) => BufferSize::Fixed([width, height]),
                    _ => BufferSize::Part(number("scale").unwrap_or(1.0)),
                },
                format: format(&text(buffer, "format")),
                repeat: buffer["uvs"] == "repeat",
                conditions: Conditions::read(&buffer["conditions"]),
            }
        });
        Ok(Self { passes: passes.collect(), buffers: buffers.collect() })
    }
}

impl BufferSize {
    pub fn of(self, [width, height]: [f32; 2]) -> [f32; 2] {
        let scale = match self {
            Self::Part(part) => 1.0 / part,
            Self::Fit(side) => (side / width.max(height)).min(1.0),
            Self::Fixed(size) => return size,
        };
        [width, height].map(|side| (side * scale).floor().max(1.0))
    }
}

/// The formats that buffers can have. `rgba_backbuffer` and unknown ones follow the screen.
fn format(name: &str) -> Option<DXGI_FORMAT> {
    Some(match name {
        "rgba8888" => DXGI_FORMAT_R8G8B8A8_UNORM,
        "rgba8888s" => DXGI_FORMAT_R8G8B8A8_SNORM,
        "rg88" => DXGI_FORMAT_R8G8_UNORM,
        "r8" => DXGI_FORMAT_R8_UNORM,
        "rgba1010102" => DXGI_FORMAT_R10G10B10A2_UNORM,
        "rgba16161616f" | "rgb161616f" => DXGI_FORMAT_R16G16B16A16_FLOAT,
        "rg1616f" => DXGI_FORMAT_R16G16_FLOAT,
        "r16f" => DXGI_FORMAT_R16_FLOAT,
        "rgba16161616" => DXGI_FORMAT_R16G16B16A16_UNORM,
        _ => return None,
    })
}

/// A color for a property that the shader describes, or whatever else the comment in the shader gives.
pub fn default_value(json: &Json) -> Value {
    match Value::from_json(json) {
        Value::Text(text) => Vector::parse(&text).map_or(Value::None, Value::Vector),
        value => value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_and_changes_a_material() {
        let mut material = Material::read(&json!({
            "shader": "effects/blur", "blending": "translucent", "cullmode": "nocull", "depthtest": "disabled",
            "textures": ["a", null, "b"], "combos": { "version": 2 }, "constantshadervalues": { "speed": 2 },
        }));
        assert_eq!((material.blending, material.cull, material.depth_test), (Blending::Translucent, false, false));
        material.change(&json!({
            "textures": [null, "mask"], "combos": { "VERSION": 3 },
            "usertextures": [null, { "name": "$mediaThumbnail", "type": "system" }, "picture"],
            "constantshadervalues": { "Speed": { "user": "tempo", "value": 1 }, "size": "1 2" },
        }));
        let names: Vec<_> = material.textures.iter().map(|name| name.as_deref().unwrap_or("-")).collect();
        assert_eq!(names, ["a", "mask", "b"]);
        assert_eq!(material.combos["VERSION"], 3);
        assert_eq!(material.constants.len(), 2);
        assert_eq!(material.constants[0].1.user.as_ref().unwrap().property, "tempo");
        assert_eq!(material.user_textures[1], Some(UserTexture::Thumbnail { previous: false }));
        assert_eq!(material.user_textures[2], Some(UserTexture::Property("picture".to_owned())));
    }

    #[test]
    fn measures_buffers() {
        assert_eq!(BufferSize::Part(2.0).of([1920.0, 1080.0]), [960.0, 540.0]);
        assert_eq!(BufferSize::Fit(512.0).of([2048.0, 1024.0]), [512.0, 256.0]);
        assert_eq!(BufferSize::Fit(512.0).of([100.0, 50.0]), [100.0, 50.0]);
    }

    #[test]
    fn checks_conditions() {
        let combos = Combos::from([("LIGHTING".to_owned(), 1), ("MODE".to_owned(), 2)]);
        let allowed = |json| Conditions::read(&json).allow(&combos);
        assert!(allowed(json!(null)) && allowed(json!([])) && allowed(json!([{ "LIGHTING": 1 }])));
        assert!(!allowed(json!([{ "LIGHTING": 1, "MODE": 3 }])) && allowed(json!([{ "MODE": 3 }, { "MODE": 2 }])));
    }
}
