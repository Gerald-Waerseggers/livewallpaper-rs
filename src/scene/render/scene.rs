//! Plays a scene.

use super::canvas::Canvas;
use super::engine::Frame;
use super::layer::{Choices, Layer, Loader, Placement, Scope, Shared};
use super::pass::Painter;
use super::pipeline::Library;
use super::pool::Pool;
use super::texture::{Known, with_textures};
use crate::Result;
use crate::gpu::{Gpu, Surface};
use crate::scene::files::Files;
use crate::scene::material::Model;
use crate::scene::math::Matrix;
use crate::scene::object::Kind;
use crate::scene::script::{Scripts, Storage};
use crate::scene::shader::program::Combos;
use crate::scene::value::Value;
use crate::scene::world::World;
use serde_json::json;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::System::SystemInformation::GetLocalTime;

/// Where a scene and everything it needs can be found.
pub struct Source {
    /// The package, or the main file of a scene that is not packed.
    pub scene: PathBuf,
    /// The folder with the files that come with Wallpaper Engine.
    pub assets: PathBuf,
    /// Where compiled shaders are kept.
    pub cache: Option<PathBuf>,
    /// The number in the Workshop.
    pub project: u64,
    pub properties: BTreeMap<String, Value>,
    /// The properties with programs or pages that a click opens. Scripts see them in a form of their own.
    pub shortcuts: Vec<String>,
    /// What the scripts kept from the last time.
    pub storage: Storage,
}

/// How an object is drawn.
enum Thing {
    /// It has nothing to show, or it cannot be drawn.
    Nothing,
    /// It has not been needed until now, so that it has not been loaded.
    Waiting,
    Layer(Box<Layer>),
}

pub struct Scene {
    painter: Painter,
    library: Library,
    pool: Rc<Pool>,
    files: Rc<Files>,
    known: Known,
    pub world: World,
    scripts: Option<Scripts>,
    shortcuts: Vec<String>,
    things: Vec<Thing>,
    combos: Combos,
    size: [u32; 2],
    format: DXGI_FORMAT,
    frame: Frame,
    pictures: RefCell<HashMap<i64, Shared>>,
    choices: Choices,
    /// The layers whose pictures are used by others.
    wanted: HashSet<i64>,
    /// The objects that were drawn the last time, and the color behind them.
    drawn: (Vec<usize>, [f32; 3]),
    seconds: f64,
    /// Where the mouse is in the scene.
    cursor: [f32; 2],
    /// Everything that could not be loaded.
    pub problems: Vec<String>,
}

impl Scene {
    /// Loads a scene for an output with a certain size in pixels.
    pub fn open(gpu: &Gpu, source: Source, size: [u32; 2]) -> Result<Self> {
        let files = Rc::new(Files::new(&source.scene, &source.assets)?);
        let main = main_file(&source.scene, &files)?;
        let json = files.json(&main)?;
        let mut world = World::load(&json, source.properties)?;
        let mut problems = Vec::new();
        if world.auto_size {
            fit_to_picture(&mut world, &files);
        }
        let mut combos = Combos::new();
        combos.insert("SCENE_ORTHO".to_owned(), i32::from(world.size.is_some()));
        if world.general.hdr {
            combos.insert("HDR".to_owned(), 1);
        }
        let library = Library::new(gpu, source.cache, source.project);
        let mut scripts = None;
        if world.scripted {
            let new = Scripts::new(files.clone(), source.storage);
            scripts = new.map_err(|error| problems.push(error)).ok();
        }
        let mut scene = Self {
            painter: Painter::new(gpu)?,
            library,
            pool: Pool::new(gpu),
            known: Known::default(),
            things: Vec::new(),
            scripts,
            shortcuts: source.shortcuts,
            combos,
            size,
            format: DXGI_FORMAT_R8G8B8A8_UNORM,
            frame: Frame::default(),
            pictures: RefCell::default(),
            choices: Choices::default(),
            wanted: HashSet::new(),
            drawn: Default::default(),
            seconds: 0.0,
            cursor: [0.0; 2],
            problems: Vec::new(),
            files,
            world,
        };
        scene.find_wanted();
        scene.start_scripts();
        scene.advance(0.0);
        problems.append(&mut scene.problems);
        scene.problems = problems;
        Ok(scene)
    }

    /// Looks for the names of other layers in the effects of each layer.
    fn find_wanted(&mut self) {
        for object in &self.world.objects {
            for texture in object.effects().iter().flat_map(|effect| &effect.passes) {
                for name in texture["textures"].as_array().into_iter().flatten().filter_map(|name| name.as_str()) {
                    let id = name.strip_prefix("_rt_imageLayerComposite_").and_then(|rest| rest.split('_').next());
                    if let Some(id) = id.and_then(|id| id.parse().ok()).filter(|&id: &i64| id != object.id) {
                        self.wanted.insert(id);
                    }
                }
            }
        }
    }

    fn start_scripts(&mut self) {
        let properties = self.describe(self.world.properties.iter());
        if let Some(scripts) = &mut self.scripts {
            scripts.apply_properties(&mut self.world, properties.clone(), properties);
            scripts.event(&mut self.world, "applyGeneralSettings", r#"{"language":"en-us"}"#.to_owned());
        }
    }

    /// Writes properties in the form in which scripts get them.
    fn describe<'a>(&self, properties: impl Iterator<Item = (&'a String, &'a Value)>) -> String {
        let one = |(name, value): (&'a String, &'a Value)| {
            let json = match value {
                Value::None => json!({ "value": null }),
                Value::Bool(value) => json!({ "value": value }),
                Value::Number(value) => json!({ "value": value }),
                Value::Vector(_) => json!({ "type": "color", "value": value.as_text() }),
                Value::Text(file) if self.shortcuts.contains(name) => {
                    json!({ "type": "usershortcut", "isbound": !file.is_empty(), "commandtype": "file", "file": file })
                }
                Value::Text(value) => json!({ "value": value }),
            };
            (name.clone(), json)
        };
        serde_json::Value::Object(properties.map(one).collect()).to_string()
    }

    /// Changes properties that the user can set.
    pub fn set_properties(&mut self, changed: &BTreeMap<String, Value>) {
        for (name, value) in changed {
            self.world.set_property(name, value.clone());
        }
        let (changed, all) = (self.describe(changed.iter()), self.describe(self.world.properties.iter()));
        if let Some(scripts) = &mut self.scripts {
            scripts.apply_properties(&mut self.world, changed, all);
        }
    }

    /// Loads everything that is shown and has not been loaded yet.
    fn load_shown(&mut self) {
        // Scripts can add objects at any time.
        self.things.resize_with(self.world.objects.len(), || Thing::Waiting);
        let is_wanted = |id: i64| self.wanted.contains(&id);
        let missing = self.things.iter().zip(&self.world.objects).enumerate();
        let missing = missing
            .filter(|(_, (thing, object))| matches!(thing, Thing::Waiting) && (object.shown || is_wanted(object.id)));
        let missing: Vec<usize> = missing.map(|(index, _)| index).collect();
        if missing.is_empty() {
            return;
        }
        let screen = self.size.map(|side| side as f32);
        let scale = self.scale();
        let Self { painter, library, files, known, world, things, combos, problems, wanted, pictures, .. } = self;
        let ((), errors) = with_textures(&painter.gpu, files, known, |textures| {
            let loader = Loader { painter, files, library, textures, combos, screen, scale };
            for index in missing {
                let object = &world.objects[index];
                let (id, name) = (object.id, object.name.clone());
                things[index] = match &object.kind {
                    Kind::Image(_) => match Layer::load(&loader, world, index, wanted.contains(&id)) {
                        Ok((layer, more)) => {
                            problems.extend(more.into_iter().map(|error| format!("layer \"{name}\", {error}")));
                            if wanted.contains(&id) {
                                let shared = Shared { picture: None, nominal: layer.nominal(), changed: true };
                                pictures.borrow_mut().insert(id, shared);
                            }
                            Thing::Layer(Box::new(layer))
                        }
                        Err(error) => {
                            problems.push(format!("layer \"{name}\": {error}"));
                            Thing::Nothing
                        }
                    },
                    _ => Thing::Nothing,
                };
            }
        });
        problems.extend(errors);
        // The new layers have all of these values already.
        world.changes.clear();
    }

    /// The number of pixels for one unit of the scene.
    fn scale(&self) -> f32 {
        let [width, height] = self.size.map(|side| side as f32);
        match self.world.size {
            Some(size) => (width / size[0]).max(height / size[1]),
            None => 1.0,
        }
    }

    /// Lets the scene go on by a time in seconds.
    pub fn advance(&mut self, seconds: f32) {
        self.seconds += f64::from(seconds);
        self.frame.time = self.seconds as f32;
        self.frame.frame_time = seconds;
        self.frame.daytime = daytime();
        self.look();
        self.world.animate(seconds);
        if let Some(scripts) = &mut self.scripts {
            scripts.tick(&mut self.world, &self.frame, self.cursor);
            self.problems.extend(scripts.messages());
        }
        self.world.arrange();
        for change in std::mem::take(&mut self.world.changes) {
            if let Some(Thing::Layer(layer)) = self.things.get_mut(change.object) {
                layer.set(change.pass, &change.name, &change.value);
            }
        }
        self.load_shown();
    }

    /// What the scripts want to keep for the next time, if that changed.
    pub fn storage(&self) -> Option<Storage> {
        self.scripts.as_ref()?.storage()
    }

    /// Works out how the scene is seen.
    fn look(&mut self) {
        let [width, height] = self.size.map(|side| side as f32);
        let general = &self.world.general;
        let frame = &mut self.frame;
        frame.screen = [width, height];
        (frame.near, frame.far) = (general.near, general.far);
        (frame.ambient, frame.skylight) = (general.ambient_color, general.skylight_color);
        if let Some(size) = self.world.size {
            let scale = (width / size[0]).max(height / size[1]) * general.zoom.max(0.01);
            let half = [width / scale / 2.0, height / scale / 2.0];
            let [x, y] = [size[0] / 2.0, size[1] / 2.0];
            frame.eye = [x, y, 0.0];
            frame.view = Matrix::IDENTITY;
            let (left, right, bottom, top) = (x - half[0], x + half[0], y - half[1], y + half[1]);
            frame.projection = Matrix::orthographic(left, right, bottom, top, -general.far, general.far);
        } else {
            let camera = &self.world.camera;
            frame.eye = camera.eye;
            frame.view = Matrix::look_at(camera.eye, camera.center, camera.up);
            frame.projection = Matrix::perspective(general.fov.to_radians(), width / height, general.near, general.far);
        }
        frame.view_projection = frame.view * frame.projection;
    }

    /// Works out the next picture. Says whether it differs from the one before.
    pub fn prepare(&mut self) -> bool {
        self.look();
        let color = self.world.general.clear_color;
        let mut changed = color != self.drawn.1;
        let mut drawn = Vec::with_capacity(self.world.order.len());
        let mut errors = Vec::new();
        let Self { painter, pool, frame, format, pictures, choices, world, things, .. } = self;
        let scope = Scope { painter, pool, frame, format: *format, pictures, choices };
        for &index in &world.order {
            let object = &world.objects[index];
            let Thing::Layer(layer) = &mut things[index] else { continue };
            if !object.shown && !layer.wanted {
                continue;
            }
            let Some(look) = object.look() else { continue };
            let [x, y] = look.offset();
            let placement =
                Placement { model: Matrix::moved([x, y, 0.0]) * object.matrix, view_projection: frame.view_projection };
            match layer.prepare(&scope, object, look, placement, changed) {
                Ok(new) => changed |= new && object.shown,
                Err(error) => errors.push(error),
            }
            if object.shown {
                drawn.push(index);
            }
        }
        let same = drawn == self.drawn.0;
        self.drawn = (drawn, color);
        self.problems.extend(errors);
        changed || !same
    }

    /// Draws the picture that [`Scene::prepare`] worked out.
    pub fn draw(&mut self, surface: &Surface) {
        let mut errors = Vec::new();
        let Self { painter, pool, frame, format, pictures, choices, world, things, drawn, .. } = self;
        let scope = Scope { painter, pool, frame, format: *format, pictures, choices };
        let mut canvas = Canvas::new(surface.clone(), None);
        canvas.clear(painter, drawn.1);
        for &index in &world.order {
            let object = &world.objects[index];
            if let Thing::Layer(layer) = &mut things[index]
                && let Err(error) = layer.draw(&scope, &mut canvas, object.shown)
            {
                errors.push(format!("layer \"{}\": {error}", object.name));
            }
        }
        pool.end_frame();
        self.problems.extend(errors);
    }
}

/// The time of day from 0 to 1.
fn daytime() -> f32 {
    let now = unsafe { GetLocalTime() };
    let seconds = [now.wHour, now.wMinute, now.wSecond].into_iter().fold(0, |sum, part| sum * 60 + u32::from(part));
    (seconds as f32 + f32::from(now.wMilliseconds) / 1000.0) / 86400.0
}

/// The name of the file that describes the scene.
fn main_file(scene: &Path, files: &Files) -> Result<String> {
    let name = scene.file_name().and_then(|name| name.to_str()).ok_or("the scene has no name")?;
    let name = match name.rsplit_once('.') {
        Some((start, extension)) if extension.eq_ignore_ascii_case("pkg") => format!("{start}.json"),
        _ => name.to_owned(),
    };
    if files.find(&name).is_some() { Ok(name) } else { Ok("scene.json".to_owned()) }
}

/// Makes the scene as large as its first picture.
fn fit_to_picture(world: &mut World, files: &Files) {
    let image = world.objects.iter().find_map(|object| match &object.kind {
        Kind::Image(image) => Some(image.model.clone()),
        _ => None,
    });
    let size = || {
        let model = Model::load(files, &image?).ok()?;
        let material = crate::scene::material::Material::load(files, &model.material).ok()?;
        let name = material.textures.first()?.as_ref()?;
        let data = files.read(&format!("materials/{name}.tex")).ok()?;
        let texture = crate::scene::tex::Texture::read(&data).ok()?;
        Some(match texture.frame_size {
            Some((width, height)) => [width as f32, height as f32],
            None => [texture.image_width as f32, texture.image_height as f32],
        })
    };
    if let Some(size) = size() {
        world.size = Some(size);
    }
}
