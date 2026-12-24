//! A shader as the files have it, with what its comments say about its settings.
//!
//! Behind a `uniform`, a comment with JSON gives the name that materials use for the value, and what it is when they do
//! not set it. Lines with `[COMBO]` describe the switches: numbers that `#if` tests, so each combination is a shader
//! of its own. Some switches turn on by themselves when a material has a texture in a certain place.

use super::preprocess::Preprocessor;
use super::translate::{Stage, Translated, translate};
use crate::Result;
use crate::scene::files::{Files, parse_json};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

/// The switches of a shader by name.
pub type Combos = BTreeMap<String, i32>;

pub struct Program {
    pub name: String,
    vertex: String,
    pixel: String,
    geometry: Option<String>,
    /// The switches that the shader offers, with their usual values.
    pub combos: Vec<(String, i32)>,
    pub parameters: Vec<Parameter>,
    pub samplers: Vec<Sampler>,
    /// Whether it works out the light itself, for which it has to know how many lights there can be.
    pub lit: bool,
}

/// A value that materials can set.
#[derive(Clone, Debug)]
pub struct Parameter {
    /// What the shader calls it.
    pub uniform: String,
    /// What materials call it.
    pub material: String,
    pub default: Value,
}

/// A place for a texture.
#[derive(Clone, Debug, Default)]
pub struct Sampler {
    pub slot: usize,
    /// The texture that is used when the material has none.
    pub default: Option<String>,
    /// The switch that turns on when the material has one.
    pub combo: Option<String>,
    /// The switches that this one is for: it stays off without them.
    pub require: Vec<(String, i32)>,
    /// Whether one of those is enough.
    pub require_any: bool,
    /// Whether the shader wants to know the pixel format, as `TEX1FORMAT`.
    pub wants_format: bool,
    /// The switches for each color of a texture that holds up to four masks. The texture says which of them it has.
    pub masks: Vec<String>,
}

/// One combination of the switches, in HLSL.
pub struct Variant {
    pub vertex: Translated,
    pub pixel: Translated,
    pub geometry: Option<Translated>,
}

impl Program {
    /// `project` is the number of the wallpaper in the Workshop.
    pub fn load(files: &Files, name: &str, project: u64) -> Result<Self> {
        let (vertex, pixel) = match replacement(files, name, project) {
            Some(sources) => sources,
            None => (files.text(&format!("shaders/{name}.vert"))?, files.text(&format!("shaders/{name}.frag"))?),
        };
        let geometry = files.find(&format!("shaders/{name}.geom"));
        let geometry = geometry.map(|contents| String::from_utf8_lossy(&contents).into_owned());
        let mut program = Self {
            name: name.to_owned(),
            vertex,
            pixel,
            geometry,
            combos: Vec::new(),
            parameters: Vec::new(),
            samplers: Vec::new(),
            lit: false,
        };
        let mut seen = HashSet::new();
        for source in [program.vertex.clone(), program.pixel.clone()] {
            program.describe(files, &source, &mut seen);
        }
        if let Some(source) = program.geometry.clone() {
            program.describe(files, &source, &mut seen);
        }
        Ok(program)
    }

    /// Reads the comments in one file and in the files it includes.
    fn describe(&mut self, files: &Files, source: &str, seen: &mut HashSet<String>) {
        for line in source.lines() {
            let line = line.trim();
            if let Some(name) = line.strip_prefix("#include") {
                let name = name.trim().trim_matches(['"', '<', '>']).to_owned();
                if seen.insert(name.clone())
                    && let Ok(source) = files.text(&format!("shaders/{name}"))
                {
                    self.describe(files, &source, seen);
                }
            } else if line.starts_with("#require") || line.starts_with("#if LIGHTS_DIRECTIONAL") {
                self.lit = true;
            } else if let Some((_, json)) = line.strip_prefix("//").and_then(|comment| comment.split_once("[COMBO]")) {
                let Ok(json) = parse_json(json.trim().as_bytes()) else { continue };
                if let Some(name) = json["combo"].as_str() {
                    self.combos.push((name.to_uppercase(), json["default"].as_f64().unwrap_or_default() as i32));
                }
            } else if let Some(declaration) = line.strip_prefix("uniform ") {
                let (declaration, comment) = declaration.split_once("//").unwrap_or((declaration, ""));
                let json = parse_json(comment.trim().as_bytes()).unwrap_or_default();
                let declaration = declaration.split([';', '[', '=']).next().unwrap_or_default();
                let Some(name) = declaration.split_whitespace().last() else { continue };
                if let Some(slot) = name.strip_prefix("g_Texture").and_then(|slot| slot.parse().ok())
                    && declaration.contains("sampler")
                {
                    self.sampler(slot, &json);
                } else if let Some(material) = json["material"].as_str() {
                    self.parameters.push(Parameter {
                        uniform: name.to_owned(),
                        material: material.to_owned(),
                        default: json["default"].clone(),
                    });
                }
            }
        }
    }

    fn sampler(&mut self, slot: usize, json: &Value) {
        let text = |name: &str| json[name].as_str().filter(|text| !text.is_empty()).map(str::to_owned);
        let require = json["require"].as_object().into_iter().flatten();
        let masks = json["components"].as_array().into_iter().flatten();
        let sampler = Sampler {
            slot,
            default: text("default"),
            combo: text("combo").map(|name| name.to_uppercase()),
            require: require.map(|(name, value)| (name.to_uppercase(), value.as_i64().unwrap_or(1) as i32)).collect(),
            require_any: json["requireany"].as_bool().unwrap_or_default(),
            wants_format: json["formatcombo"].as_bool().unwrap_or_default(),
            masks: masks.map(|mask| mask["combo"].as_str().unwrap_or_default().to_uppercase()).collect(),
        };
        // Both stages may use the same texture, and only one of them has to say more about it.
        match self.samplers.iter_mut().find(|sampler| sampler.slot == slot) {
            Some(known) => {
                known.default = known.default.take().or(sampler.default);
                if known.combo.is_none() {
                    known.combo = sampler.combo;
                    known.require = sampler.require;
                    known.require_any = sampler.require_any;
                }
                known.wants_format |= sampler.wants_format;
                if known.masks.is_empty() {
                    known.masks = sampler.masks;
                }
            }
            None => self.samplers.push(sampler),
        }
    }

    /// Works out all switches from those of a material and from the places that have a texture.
    pub fn choose(&self, chosen: &Combos, has_texture: impl Fn(usize) -> bool) -> Combos {
        let mut combos: Combos = self.combos.iter().cloned().collect();
        combos.extend(chosen.iter().map(|(name, value)| (name.to_uppercase(), *value)));
        for sampler in &self.samplers {
            let Some(name) = &sampler.combo else { continue };
            let on = |(name, value): &(String, i32)| combos.get(name).copied().unwrap_or_default() == *value;
            let allowed = match sampler.require_any {
                true => sampler.require.is_empty() || sampler.require.iter().any(on),
                false => sampler.require.iter().all(on),
            };
            if allowed && has_texture(sampler.slot) {
                combos.insert(name.clone(), 1);
            }
        }
        combos
    }

    /// Translates the shader for one combination. `combos` holds the switches that differ from the usual ones.
    pub fn variant(&self, files: &Files, combos: &Combos) -> Result<Variant> {
        let formats = self.samplers.iter().filter(|sampler| sampler.wants_format);
        let mut all: BTreeMap<String, i32> = formats.map(|sampler| (format!("TEX{}FORMAT", sampler.slot), 0)).collect();
        all.extend(self.combos.iter().cloned());
        all.extend(combos.iter().map(|(name, value)| (name.to_uppercase(), *value)));
        for (name, value) in [("HLSL", 1), ("HLSL_SM40", 1), ("SHADERVERSION", 83)] {
            all.insert(name.to_owned(), value);
        }
        if self.geometry.is_some() {
            all.insert("GS_ENABLED".to_owned(), 1);
        }
        let all: Vec<_> = all.into_iter().collect();

        let include = |name: &str| files.text(&format!("shaders/{name}")).ok();
        let require = |name: &str| (name == "LightingV1").then(|| super::lighting::source(&all));
        let stage = |stage, source: &str, inputs: &[_], geometry| {
            let preprocessor = Preprocessor::new(&all, &include, &require);
            let (source, defines) = preprocessor.run(source)?;
            translate(stage, &source, &all, &defines, inputs, geometry)
        };
        let failed = |stage: Stage| move |error: String| format!("{:?} shader {}: {error}", stage, self.name);

        let vertex = stage(Stage::Vertex, &self.vertex, &[], false).map_err(failed(Stage::Vertex))?;
        let geometry = match &self.geometry {
            Some(source) => {
                Some(stage(Stage::Geometry, source, &vertex.outputs, false).map_err(failed(Stage::Geometry))?)
            }
            None => None,
        };
        let inputs = geometry.as_ref().map_or(&vertex.outputs, |geometry| &geometry.outputs);
        let pixel = stage(Stage::Pixel, &self.pixel, inputs, geometry.is_some()).map_err(failed(Stage::Pixel))?;
        Ok(Variant { vertex, pixel, geometry })
    }
}

/// Wallpaper Engine comes with corrected versions of a few shaders from the Workshop, for older wallpapers.
fn replacement(files: &Files, name: &str, project: u64) -> Option<(String, String)> {
    let author = name.strip_prefix("workshop/")?.split('/').next()?;
    let folder = format!("zcompat/scene/shaders/{author}");
    let config = files.json(&format!("{folder}/config.json")).ok()?;
    let newest: u64 = config["maximumprojectid"].as_str()?.parse().ok()?;
    let (vertex, pixel) = (config["vert"].as_str()?, config["frag"].as_str()?);
    // The folder has one shader, but an author may have more of them.
    let wanted = name.rsplit('/').next()? == pixel.trim_end_matches(".frag");
    if !wanted || project > newest {
        return None;
    }
    Some((files.text(&format!("{folder}/{vertex}")).ok()?, files.text(&format!("{folder}/{pixel}")).ok()?))
}
