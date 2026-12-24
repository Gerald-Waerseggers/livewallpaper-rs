//! A scene while it runs: its settings and objects, and everything that changes them.
//!
//! Nearly each value in a scene file may be bound to a property that the user can set, follow an animation, or be
//! worked out by a script. The world keeps those bindings together with the place that each of them belongs to.

use super::animation::Animation;
use super::math::{self, Matrix};
use super::object::*;
use super::value::{Binding, Script, Setting, Value};
use crate::Result;
use serde_json::{Map, Value as Json};
use std::collections::{BTreeMap, HashMap};

#[derive(Default)]
pub struct World {
    pub general: General,
    /// The size of the scene, or nothing for one with depth that shows as much as fits.
    pub size: Option<[f32; 2]>,
    /// Whether the size is only known when the first picture has been read.
    pub auto_size: bool,
    pub camera: View,
    pub objects: Vec<Object>,
    /// The order of drawing.
    pub order: Vec<usize>,
    pub dynamics: Vec<Dynamic>,
    /// Values of materials that changed since they were last passed on to the graphics card.
    pub changes: Vec<Change>,
    /// The properties that the user can set, with their values.
    pub properties: BTreeMap<String, Value>,
    /// How many lights of each kind cast light and shadows.
    pub lights: Json,
    pub refresh_with_pictures: bool,
    /// Whether things that let something through are drawn after everything else, from the back to the front.
    pub transparent_sorting: bool,
    /// Whether objects are drawn by the numbers that they have for that.
    pub custom_order: bool,
    /// Whether there are scripts, which may ask for values that nothing else needs.
    pub scripted: bool,
    /// The current values of materials, as far as something can change them or ask for them.
    pub constants: HashMap<(usize, PassPlace, String), Value>,
    /// The camera that a script prefers.
    pub chosen_camera: Option<usize>,
    /// What scripts want to have done.
    pub requests: Vec<Request>,
    /// The objects as they are in the file, for scripts that ask for them.
    descriptions: Vec<Json>,
}

/// Something that a script wants to have done outside of the scene.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Opens the program or page that the user chose for a property.
    Open(String),
    /// Calls a function of an effect, such as one that clears its pictures.
    Function {
        object: usize,
        effect: usize,
        name: String,
    },
    /// Lets a system of particles make some at once.
    Emit {
        object: usize,
        count: usize,
    },
    Camera {
        object: usize,
        action: String,
        path: String,
    },
}

/// From where the scene is seen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct View {
    pub eye: [f32; 3],
    pub center: [f32; 3],
    pub up: [f32; 3],
}

/// Where a value belongs.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    General(String),
    Object { object: usize, name: String },
    EffectVisible { object: usize, effect: usize },
    Constant { object: usize, pass: PassPlace, name: String },
    AnimationLayer { object: usize, layer: usize, name: String },
}

/// One pass of an effect, or of the material that a layer has itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PassPlace {
    pub effect: Option<usize>,
    pub pass: usize,
}

/// A value that can change while the scene runs.
pub struct Dynamic {
    pub place: Place,
    /// What it is without the animation.
    pub base: Value,
    pub user: Option<Binding>,
    pub animation: Option<Animation>,
    pub script: Option<Script>,
}

pub struct Change {
    pub object: usize,
    pub pass: PassPlace,
    pub name: String,
    pub value: Value,
}

impl Place {
    /// The object that the value is part of.
    pub fn object(&self) -> Option<usize> {
        match self {
            Self::General(_) => None,
            Self::Object { object, .. }
            | Self::EffectVisible { object, .. }
            | Self::Constant { object, .. }
            | Self::AnimationLayer { object, .. } => Some(*object),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::EffectVisible { .. } => "visible",
            Self::General(name)
            | Self::Object { name, .. }
            | Self::Constant { name, .. }
            | Self::AnimationLayer { name, .. } => name,
        }
    }

    /// The numbers of the object, the effect and the pass, or -1 for each of them that the place does not have.
    pub fn parts(&self) -> (i32, i32, i32) {
        let number = |index: Option<usize>| index.map_or(-1, |index| index as i32);
        let (effect, pass) = match self {
            Self::EffectVisible { effect, .. } => (Some(*effect), None),
            Self::Constant { pass, .. } => (pass.effect, Some(pass.pass)),
            _ => (None, None),
        };
        (number(self.object()), number(effect), number(pass))
    }
}

impl World {
    pub fn load(json: &Json, properties: BTreeMap<String, Value>) -> Result<Self> {
        let objects = json["objects"].as_array().ok_or("this is not a scene")?;
        let (camera, general) = (&json["camera"], &json["general"]);
        let place = |name: &str| Value::from_json(&camera[name]).as_floats();
        let projection = &general["orthogonalprojection"];
        let side = |name: &str| projection[name].as_f64().filter(|&side| side > 0.0).map(|side| side as f32);
        let auto_size = projection["auto"].as_bool().unwrap_or_default();
        let source = json.to_string();
        let uses = |word: &str| source.contains(word);
        let mut world = Self {
            general: General::default(),
            scripted: uses("\"script\""),
            size: side("width").zip(side("height")).map(|(width, height)| [width, height]),
            auto_size,
            camera: View { eye: place("eye"), center: place("center"), up: place("up") },
            objects: Vec::with_capacity(objects.len()),
            order: (0..objects.len()).collect(),
            dynamics: Vec::new(),
            changes: Vec::new(),
            properties,
            lights: general["lightconfig"].clone(),
            refresh_with_pictures: general["spritesheetrefreshsync"].as_bool().unwrap_or_default(),
            transparent_sorting: general["transparentsorting"].as_bool().unwrap_or_default(),
            custom_order: general["customsortorder"].as_bool().unwrap_or_default(),
            ..Self::default()
        };
        if uses("getInitialLayerConfig") || uses("duplicateLayer") {
            world.descriptions = objects.clone();
        }
        if auto_size && world.size.is_none() {
            world.size = Some([1920.0, 1080.0]);
        }
        for (name, value) in general.as_object().into_iter().flatten() {
            if world.general.get(name).is_some() {
                world.settle(Place::General(name.clone()), Setting::read(value));
            }
        }
        for json in objects {
            world.add(json);
        }
        // The parent of an object may come later in the file, so this has to wait until all of them are there.
        for (index, json) in objects.iter().enumerate() {
            if let Some(parent) = json["parent"].as_i64() {
                world.objects[index].parent = world.objects.iter().position(|object| object.id == parent);
            }
        }
        world.arrange();
        Ok(world)
    }

    /// Reads one object of a scene file and puts it at the end. Its parent has to be set afterwards.
    pub fn add(&mut self, json: &Json) -> usize {
        let index = self.objects.len();
        let text = |name: &str| json[name].as_str().unwrap_or_default().to_owned();
        self.objects.push(Object {
            id: json["id"].as_i64().unwrap_or(-1),
            name: text("name"),
            kind: kind(json),
            ..Object::default()
        });
        let object = &mut self.objects[index];
        object.playback = match &object.kind {
            Kind::Particles(_) => Some(Box::new(Playback::new(Medium::Particles))),
            Kind::Sound(_) => {
                let silent = Value::from_json(&json["startsilent"]).as_bool();
                Some(Box::new(Playback { playing: !silent, ..Playback::new(Medium::Sound) }))
            }
            _ => None,
        };
        let empty = Map::new();
        for (name, value) in json.as_object().unwrap_or(&empty) {
            if value.is_null() || matches!(name.as_str(), "id" | "name" | "parent") {
                continue;
            }
            if self.objects[index].property(name).is_some() {
                self.settle(Place::Object { object: index, name: name.clone() }, Setting::read(value));
            }
        }
        for (name, value) in json["instanceoverride"].as_object().into_iter().flatten() {
            let known = matches!(&self.objects[index].kind, Kind::Particles(it) if it.instance.get(name).is_some());
            if known && name != "id" {
                self.settle(Place::Object { object: index, name: name.clone() }, Setting::read(value));
            }
        }
        for (effect, json) in json["effects"].as_array().into_iter().flatten().enumerate() {
            if !json["visible"].is_null() {
                self.settle(Place::EffectVisible { object: index, effect }, Setting::read(&json["visible"]));
            }
            for (pass, json) in json["passes"].as_array().into_iter().flatten().enumerate() {
                self.settle_constants(index, PassPlace { effect: Some(effect), pass }, &json["constantshadervalues"]);
            }
        }
        self.settle_constants(index, PassPlace { effect: None, pass: 0 }, &json["instance"]["constantshadervalues"]);
        for (layer, json) in json["animationlayers"].as_array().into_iter().flatten().enumerate() {
            for (name, value) in json.as_object().into_iter().flatten() {
                if AnimationLayer::default().get(name).is_some() {
                    let place = Place::AnimationLayer { object: index, layer, name: name.clone() };
                    self.settle(place, Setting::read(value));
                }
            }
        }
        index
    }

    /// Finds the values of a material that can change. This does not wait until the layer is loaded, because other
    /// scripts may need what the ones of a hidden layer do.
    fn settle_constants(&mut self, object: usize, pass: PassPlace, json: &Json) {
        for (name, value) in json.as_object().into_iter().flatten().filter(|(_, value)| value.is_object()) {
            self.settle(Place::Constant { object, pass, name: name.clone() }, Setting::read(value));
        }
    }

    /// Puts a value in its place, and remembers what can change it later.
    pub fn settle(&mut self, place: Place, setting: Setting) -> Value {
        let Setting { mut value, user, script, animation } = setting;
        if let Some(user) = &user
            && let Some(choice) = self.properties.get(&user.property)
        {
            value = user.apply(choice);
        }
        let shown = animation.as_ref().map_or_else(|| value.clone(), |animation| animation.apply(&value));
        if !shown.is_none() {
            self.put(&place, &shown);
        }
        if user.is_some() || script.is_some() || animation.is_some() {
            self.dynamics.push(Dynamic { place, base: value, user, animation, script });
        }
        shown
    }

    /// What a value is at the moment.
    pub fn get(&self, place: &Place) -> Option<Value> {
        match place {
            Place::General(name) => self.general.get(name),
            Place::Object { object, name } => self.objects.get(*object)?.property(name),
            Place::EffectVisible { object, effect } => {
                Some(Value::Bool(self.objects.get(*object)?.effects().get(*effect)?.visible))
            }
            Place::Constant { object, pass, name } => self.constants.get(&(*object, *pass, name.clone())).cloned(),
            Place::AnimationLayer { object, layer, name } => {
                self.objects.get(*object)?.animation_layers()?.get(*layer)?.get(name)
            }
        }
    }

    pub fn put(&mut self, place: &Place, value: &Value) {
        match place {
            Place::General(name) => {
                self.general.set(name, value);
            }
            Place::Object { object, name } => {
                self.objects[*object].change(name, value);
            }
            Place::EffectVisible { object, effect } => {
                if let Some(effect) = self.objects[*object].effects_mut().get_mut(*effect) {
                    effect.visible = value.as_bool();
                }
            }
            Place::Constant { object, pass, name } => {
                let (object, pass) = (*object, *pass);
                self.constants.insert((object, pass, name.clone()), value.clone().unpacked());
                self.changes.push(Change { object, pass, name: name.clone(), value: value.clone() });
            }
            Place::AnimationLayer { object, layer, name } => {
                if let Some(layer) = self.objects[*object].animation_layers_mut().and_then(|all| all.get_mut(*layer)) {
                    layer.set(name, value);
                }
            }
        }
    }

    /// Follows a property that the user changed.
    pub fn set_property(&mut self, name: &str, value: Value) {
        for index in 0..self.dynamics.len() {
            let dynamic = &mut self.dynamics[index];
            let Some(user) = dynamic.user.as_ref().filter(|user| user.property == name) else { continue };
            dynamic.base = user.apply(&value);
            let shown = match &dynamic.animation {
                Some(animation) => animation.apply(&dynamic.base),
                None => dynamic.base.clone(),
            };
            let place = dynamic.place.clone();
            self.put(&place, &shown);
        }
        self.properties.insert(name.to_owned(), value);
    }

    /// Lets the animations and everything that plays go on.
    pub fn animate(&mut self, seconds: f32) {
        for playback in self.objects.iter_mut().filter_map(|object| object.playback.as_mut()) {
            if playback.medium == Medium::Frames {
                playback.advance(seconds);
            }
        }
        for index in 0..self.dynamics.len() {
            let Dynamic { place, base, animation, .. } = &mut self.dynamics[index];
            let Some(animation) = animation else { continue };
            if animation.advance(seconds) {
                let (place, value) = (place.clone(), animation.apply(base));
                self.put(&place, &value);
            }
        }
    }

    /// Shows the place that a script moved an animation to.
    pub fn refresh(&mut self, dynamic: usize) {
        let Dynamic { place, base, animation, .. } = &self.dynamics[dynamic];
        if let Some(animation) = animation {
            let (place, value) = (place.clone(), animation.apply(base));
            self.put(&place, &value);
        }
    }

    /// Adds an object that a script describes. It goes to a place in the order of drawing, or to the front.
    pub fn create(&mut self, json: &Json, position: Option<usize>) -> usize {
        let file = json.as_str().unwrap_or_default();
        let kind = match file.rsplit('.').next().unwrap_or_default() {
            "mp3" | "ogg" | "wav" | "flac" => "sound",
            _ if file.starts_with("particles/") => "particle",
            _ => "image",
        };
        let json = if json.is_string() { serde_json::json!({ kind: file }) } else { json.clone() };
        let number = self.objects.iter().map(|object| object.id).max().unwrap_or_default() + 1;
        let index = self.add(&json);
        self.objects[index].id = number;
        if let Some(parent) = json["parent"].as_i64() {
            self.objects[index].parent = self.objects.iter().position(|object| object.id == parent);
        }
        if !self.descriptions.is_empty() {
            self.descriptions.resize(index, Json::Null);
            self.descriptions.push(json);
        }
        let position = position.unwrap_or(self.order.len()).min(self.order.len());
        self.order.insert(position, index);
        index
    }

    /// The object as it is in the file.
    pub fn description(&self, object: usize) -> Option<&Json> {
        self.descriptions.get(object).filter(|json| !json.is_null())
    }

    /// Takes an object out of the scene, with everything that is fixed to it.
    pub fn remove(&mut self, object: usize) {
        for index in 0..self.objects.len() {
            if self.objects[index].parent == Some(object) && !self.objects[index].removed {
                self.objects[object].removed = true;
                self.remove(index);
            }
        }
        let gone = &mut self.objects[object];
        (gone.removed, gone.visible, gone.shown) = (true, false, false);
        self.order.retain(|&index| index != object);
        self.dynamics.iter_mut().filter(|dynamic| dynamic.place.object() == Some(object)).for_each(|dynamic| {
            (dynamic.user, dynamic.animation, dynamic.script) = (None, None, None);
        });
    }

    /// Fixes an object to another one. It may stay where it is on the screen, or keep its place relative to the parent.
    pub fn set_parent(&mut self, object: usize, parent: Option<usize>, stays: bool) {
        if parent == Some(object) {
            return;
        }
        if stays {
            let world = self.objects[object].matrix;
            let local = parent.map_or(world, |parent| world * self.objects[parent].matrix.inverse());
            let (origin, angles, scale) = local.parts();
            let object = &mut self.objects[object];
            (object.origin, object.angles, object.scale) = (origin, angles, scale);
        }
        self.objects[object].parent = parent;
    }

    /// Turns an object so that it looks at a place. With `turn`, it gets only this part of the way there.
    pub fn look_at(&mut self, object: usize, center: [f32; 3], up: [f32; 3], turn: f32, upright: bool) {
        let place = &mut self.objects[object];
        let mut way = math::subtract(center, place.origin);
        if upright {
            way = math::subtract(way, math::times(up, math::dot(way, up)));
        }
        if math::length(way) < 1e-6 {
            return;
        }
        let forward = math::normalize(way);
        let right = math::normalize(math::cross(up, forward));
        let above = math::cross(forward, right);
        let row = |part: [f32; 3]| [part[0], part[1], part[2], 0.0];
        let (_, angles, _) = Matrix([row(right), row(above), row(forward), [0.0, 0.0, 0.0, 1.0]]).parts();
        for (angle, goal) in place.angles.iter_mut().zip(angles) {
            let whole = std::f32::consts::TAU;
            let difference = (goal - *angle + whole / 2.0).rem_euclid(whole) - whole / 2.0;
            *angle += difference * turn;
        }
    }

    /// The object that the scene is seen from, instead of [`World::camera`].
    pub fn active_camera(&self) -> Option<usize> {
        let is_camera = |&index: &usize| {
            self.objects.get(index).is_some_and(|object| object.shown && matches!(object.kind, Kind::Camera(_)))
        };
        self.chosen_camera.filter(is_camera).or_else(|| self.order.iter().copied().find(is_camera))
    }

    /// Works out where everything is.
    pub fn arrange(&mut self) {
        let mut done = vec![false; self.objects.len()];
        for index in 0..self.objects.len() {
            self.place(index, &mut done, 0);
        }
    }

    fn place(&mut self, index: usize, done: &mut [bool], depth: usize) {
        if done[index] {
            return;
        }
        done[index] = true;
        let object = &self.objects[index];
        let mut matrix = Matrix::placed(object.origin, object.angles, object.scale);
        let mut shown = object.visible;
        // A chain that is longer than this goes in a circle.
        if let Some(parent) = object.parent.filter(|&parent| parent != index && depth < 100) {
            self.place(parent, done, depth + 1);
            matrix = matrix * self.objects[parent].matrix;
            shown &= self.objects[parent].shown;
        }
        let object = &mut self.objects[index];
        (object.matrix, object.shown) = (matrix, shown);
    }
}

/// What an object is, with the parts of it that cannot change.
fn kind(json: &Json) -> Kind {
    let text = |name: &str| json[name].as_str().unwrap_or_default().to_owned();
    let has = |name: &str| !json[name].is_null();
    if has("image") {
        Kind::Image(Box::new(Image {
            model: text("image"),
            look: Look::default(),
            instance: json["instance"].clone(),
            effects: effects(json),
            animation_layers: animation_layers(json),
            config: json["config"].clone(),
        }))
    } else if has("text") {
        Kind::Text(Box::new(Text { effects: effects(json), ..Text::default() }))
    } else if has("particle") {
        Kind::Particles(Box::new(Particles { file: text("particle"), instance: Instance::default() }))
    } else if has("sound") {
        let files = json["sound"].as_array().into_iter().flatten();
        let files = files.filter_map(|file| file.as_str().map(str::to_owned)).collect();
        Kind::Sound(Box::new(Sound { files, ..Sound::default() }))
    } else if has("light") {
        Kind::Light(Box::default())
    } else if has("model") {
        Kind::Model(Box::new(Model {
            file: text("model"),
            animation_layers: animation_layers(json),
            ..Model::default()
        }))
    } else if has("camera") {
        Kind::Camera(Box::default())
    } else {
        Kind::Group
    }
}

fn effects(json: &Json) -> Vec<Effect> {
    let effects = json["effects"].as_array().into_iter().flatten();
    let effects = effects.map(|json| Effect {
        id: json["id"].as_i64().unwrap_or(-1),
        name: json["name"].as_str().unwrap_or_default().to_owned(),
        file: json["file"].as_str().unwrap_or_default().to_owned(),
        visible: true,
        passes: json["passes"].as_array().cloned().unwrap_or_default(),
    });
    effects.collect()
}

fn animation_layers(json: &Json) -> Vec<AnimationLayer> {
    let layers = json["animationlayers"].as_array().into_iter().flatten();
    let layers = layers.map(|json| AnimationLayer {
        id: json["id"].as_i64().unwrap_or(-1),
        name: json["name"].as_str().unwrap_or_default().to_owned(),
        animation: json["animation"].as_i64().unwrap_or(-1),
        ..AnimationLayer::default()
    });
    layers.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn world() -> World {
        let scene = json!({
            "camera": { "center": "0 0 -1", "eye": "0 0 0", "up": "0 1 0" },
            "general": {
                "orthogonalprojection": { "width": 200, "height": 100 },
                "bloom": { "user": "glow", "value": false },
            },
            "objects": [
                { "id": 5, "image": "models/a.json", "origin": "10 0 0", "parent": 9, "alpha": 0.5,
                  "effects": [{ "file": "effects/blur/effect.json", "visible": { "user": "blur", "value": true } }] },
                { "id": 9, "name": "group", "origin": "100 50 0", "scale": "2 2 1",
                  "visible": { "user": { "name": "mode", "condition": "2" }, "value": true } },
                { "id": 10, "particle": "particles/a.json", "instanceoverride": { "id": 3, "rate": 2.5 } },
                { "id": 11, "name": "moving", "origin": { "value": "0 0 0", "animation": {
                    "c0": [{ "frame": 0, "value": 0 }, { "frame": 30, "value": 60 }],
                    "options": { "fps": 30, "length": 30, "mode": "single" } } } },
            ],
        });
        World::load(&scene, BTreeMap::from([("mode".to_owned(), Value::Text("2".to_owned()))])).unwrap()
    }

    #[test]
    fn places_objects_on_their_parents() {
        let world = world();
        assert_eq!(world.size, Some([200.0, 100.0]));
        assert_eq!(world.objects[0].parent, Some(1));
        assert_eq!(world.objects[0].matrix.origin(), [120.0, 50.0, 0.0]);
        let Kind::Particles(particles) = &world.objects[2].kind else { panic!() };
        assert_eq!(particles.instance.rate, 2.5);
    }

    #[test]
    fn follows_the_user() {
        let mut world = world();
        assert!(world.objects[0].shown && world.objects[0].effects()[0].visible && !world.general.bloom);
        world.set_property("mode", Value::Text("3".to_owned()));
        world.set_property("blur", Value::Bool(false));
        world.set_property("glow", Value::Bool(true));
        world.arrange();
        assert!(!world.objects[0].shown && !world.objects[0].effects()[0].visible && world.general.bloom);
    }

    #[test]
    fn animates() {
        let mut world = world();
        world.animate(0.5);
        world.arrange();
        assert!((world.objects[3].matrix.origin()[0] - 30.0).abs() < 0.1);
    }

    #[test]
    fn follows_scripts() {
        let mut world = world();
        let new = world.create(&json!({ "image": "models/b.json", "origin": "1 2 3" }), Some(1));
        assert_eq!((new, world.objects[new].id, world.order.as_slice()), (4, 12, [0, 4, 1, 2, 3].as_slice()));
        world.arrange();
        world.set_parent(new, Some(1), true);
        world.arrange();
        let place = world.objects[new].matrix.origin();
        assert!(place.iter().zip([1.0, 2.0, 3.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{place:?}");
        assert_eq!(world.objects[new].scale, [0.5, 0.5, 1.0]);
        world.look_at(
            new,
            [1e3, world.objects[new].origin[1], world.objects[new].origin[2]],
            [0.0, 1.0, 0.0],
            1.0,
            false,
        );
        assert!((world.objects[new].angles[1] - std::f32::consts::FRAC_PI_2).abs() < 1e-3);
        world.remove(1);
        assert_eq!(world.order, [2, 3]);
        assert!(world.objects[0].removed && world.objects[new].removed);
    }
}
