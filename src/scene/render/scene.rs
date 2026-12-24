//! Plays a scene.

use super::bloom::{BRIGHT, Bloom, Finish};
use super::body::{Body, Round, Shapes};
use super::camera::Camera;
use super::canvas::Canvas;
use super::chain::{Loader, Placement, Scope, Shared, Switches};
use super::choices::{Choices, Film};
use super::engine::Frame;
use super::layer::Layer;
use super::lights::Lights;
use super::mouse::{Mouse, Pointer};
use super::particles::{Dust, pointer_place};
use super::pass::Painter;
use super::pipeline::Library;
use super::pool::Pool;
use super::texture::{Known, with_textures};
use crate::Result;
use crate::audio::{self, Spectrum};
use crate::builtin::Builtin;
use crate::gpu::{Gpu, Surface};
use crate::media::{self, News, Song, Timeline};
use crate::quality::{Glow, Quality};
use crate::scene::files::Files;
use crate::scene::material::Model;
use crate::scene::math::{Matrix, dot};
use crate::scene::object::{Kind, Look, Medium};
use crate::scene::particles::Around;
use crate::scene::script::{Scripts, Storage};
use crate::scene::sounds::Sounds;
use crate::scene::text::Fonts;
use crate::scene::value::Value;
use crate::scene::world::{Place, Request, World};
use serde_json::json;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Graphics::Direct3D11::ID3D11DepthStencilView;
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
    pub quality: Quality,
}

/// How an object is drawn.
enum Thing {
    /// It has nothing to show, or it cannot be drawn.
    Nothing,
    /// It has not been needed until now, so that it has not been loaded.
    Waiting,
    Layer(Box<Layer>),
    Dust(Box<Dust>),
    Body(Box<Body>),
}

pub struct Scene {
    painter: Painter,
    library: Library,
    pool: Rc<Pool>,
    files: Rc<Files>,
    known: Known,
    /// Only there when the scene has text.
    fonts: Option<Rc<Fonts>>,
    pub world: World,
    scripts: Option<Scripts>,
    shortcuts: Vec<String>,
    things: Vec<Thing>,
    shapes: Shapes,
    switches: Switches,
    size: [u32; 2],
    /// Only there when something can be in front of something else, together with its size.
    depth: Option<(ID3D11DepthStencilView, [u32; 2])>,
    quality: Quality,
    /// Whether colors can be brighter than white.
    hdr: bool,
    /// Only there while the scene glows.
    bloom: Option<Bloom>,
    /// Only there when the scene needs it.
    finish: Option<Finish>,
    frame: Frame,
    pictures: RefCell<HashMap<i64, Shared>>,
    choices: Choices,
    /// The textures of the scene that are videos.
    films: Vec<Film>,
    music: Option<audio::Listener>,
    /// The seconds since anything wanted to hear the music.
    unheard: f32,
    songs: Option<media::Listener>,
    sounds: Sounds,
    /// The layers whose pictures are used by others.
    wanted: HashSet<i64>,
    /// What was drawn the last time, and the color behind everything.
    drawn: (Vec<Turn>, [f32; 3]),
    seconds: f64,
    builtin: Builtin,
    camera: Camera,
    pointer: Pointer,
    mouse: Mouse,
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
        let mut switches = Switches::default();
        switches.all.insert("SCENE_ORTHO".to_owned(), i32::from(world.size.is_some()));
        switches.all.insert("REVERSEDEPTH".to_owned(), 1);
        let hdr = world.general.hdr && source.quality.glow == Glow::Full;
        if hdr {
            switches.all.insert("HDR".to_owned(), 1);
        }
        // Shaders have to be ready for fog that comes later.
        let can_change = |name: &str| world.dynamics.iter().any(|it| it.place == Place::General(name.to_owned()));
        if world.general.fog_distance || can_change("fogdistance") {
            switches.foggy.insert("FOG_DIST".to_owned(), 1);
        }
        if world.general.fog_height || can_change("fogheight") {
            switches.foggy.insert("FOG_HEIGHT".to_owned(), 1);
        }
        let library = Library::new(gpu, source.cache, source.project);
        let mut scripts = None;
        if world.scripted {
            let new = Scripts::new(files.clone(), source.storage);
            scripts = new.map_err(|error| problems.push(error)).ok();
        }
        let camera = Camera::load(&files, &json["camera"]["paths"], &mut problems);
        let mut scene = Self {
            painter: Painter::new(gpu)?,
            library,
            pool: Pool::new(gpu),
            known: Known::default(),
            fonts: None,
            things: Vec::new(),
            shapes: Shapes::default(),
            scripts,
            shortcuts: source.shortcuts,
            switches,
            size,
            depth: None,
            quality: source.quality,
            hdr,
            bloom: None,
            finish: None,
            frame: Frame::default(),
            pictures: RefCell::default(),
            choices: Choices::default(),
            films: Vec::new(),
            music: None,
            unheard: 0.0,
            songs: None,
            sounds: Sounds::new(files.clone()),
            wanted: HashSet::new(),
            drawn: Default::default(),
            seconds: 0.0,
            builtin: Builtin::read(&world.properties),
            camera,
            pointer: Pointer::default(),
            mouse: Mouse::default(),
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

    /// Looks for the names of other layers in the effects of each layer. The materials of models have such names, too,
    /// but they are not read until the model is shown.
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
        self.builtin = Builtin::read(&self.world.properties);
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
        let (scale, hdr) = (self.scale(), self.hdr);
        self.switches.lit = Lights::combos(&self.world);
        let Self { painter, library, files, known, world, things, problems, wanted, pictures, .. } = self;
        let (shapes, switches) = (&self.shapes, &self.switches);
        // The layers whose pictures are needed by what is loaded now.
        let mut needed = HashSet::new();
        let choices = RefCell::new(std::mem::take(&mut self.choices));
        let ((), errors) = with_textures(&painter.gpu, files, known, |textures| {
            let choices = &choices;
            let loader = Loader { painter, files, library, textures, switches, screen, scale, choices, hdr };
            for index in missing {
                let object = &world.objects[index];
                let (id, name) = (object.id, object.name.clone());
                things[index] = match &object.kind {
                    Kind::Image(_) | Kind::Text(_) => match Layer::load(&loader, world, index, wanted.contains(&id)) {
                        Ok((layer, more)) => {
                            problems.extend(more.into_iter().map(|error| format!("layer \"{name}\", {error}")));
                            if wanted.contains(&id) {
                                let shared = Shared { picture: None, nominal: layer.nominal(), changed: true };
                                pictures.borrow_mut().insert(id, shared);
                            }
                            needed.extend(layer.all_needs());
                            Thing::Layer(Box::new(layer))
                        }
                        Err(error) => {
                            problems.push(format!("layer \"{name}\": {error}"));
                            Thing::Nothing
                        }
                    },
                    Kind::Particles(_) => match Dust::load(&loader, world, index) {
                        Ok((dust, more)) => {
                            problems.extend(more.into_iter().map(|error| format!("particles \"{name}\", {error}")));
                            Thing::Dust(Box::new(dust))
                        }
                        Err(error) => {
                            problems.push(format!("particles \"{name}\": {error}"));
                            Thing::Nothing
                        }
                    },
                    Kind::Model(_) => match Body::load(&loader, shapes, world, index) {
                        Ok((body, more)) => {
                            problems.extend(more.into_iter().map(|error| format!("model \"{name}\", {error}")));
                            needed.extend(body.needs());
                            Thing::Body(Box::new(body))
                        }
                        Err(error) => {
                            problems.push(format!("model \"{name}\": {error}"));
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
        self.choices = choices.into_inner();
        for texture in known.films() {
            let is_there = |film: &Film| film.texture.as_ref().is_some_and(|other| Arc::ptr_eq(other, &texture));
            if !self.films.iter().any(is_there) {
                match Film::from_texture(&painter.gpu, files, &texture) {
                    Ok(film) => self.films.push(film),
                    Err(error) => problems.push(format!("{}: {error}", texture.name)),
                }
            }
        }
        // A layer that is used by others is drawn in another way.
        let mut again = false;
        for id in needed {
            let other = self.world.objects.iter().position(|object| object.id == id && !object.removed);
            if let Some(other) = other.filter(|_| self.wanted.insert(id)) {
                self.things[other] = Thing::Waiting;
                again = true;
            }
        }
        if again {
            self.load_shown();
        }
    }

    /// Goes on with the videos that play in textures.
    fn play_films(&mut self) {
        let Self { painter, things, world, films, problems, .. } = self;
        films.retain_mut(|film| {
            let Some(texture) = film.texture.clone() else { return false };
            let shows = |thing: &Thing| match thing {
                Thing::Layer(layer) => layer.texture().is_some_and(|other| Arc::ptr_eq(other, &texture)),
                _ => false,
            };
            let playback = things.iter().zip(&mut world.objects).find(|(thing, _)| shows(thing));
            let playback = playback.and_then(|(_, object)| object.playback.as_deref_mut());
            let result = film.advance(&painter.gpu, playback.filter(|playback| playback.medium == Medium::Video));
            if let Err(error) = &result {
                problems.push(format!("{}: {error}", texture.name));
            }
            // Nothing else holds the texture when no layer needs it any more.
            result.is_ok() && Arc::strong_count(&texture) > 2
        });
    }

    /// Listens to the music as long as shaders or scripts want to know about it.
    fn follow_music(&mut self, seconds: f32) {
        let scripts = self.scripts.as_ref().is_some_and(Scripts::takes_music);
        if (self.frame.wants_music.replace(false) || scripts) && self.builtin.listens {
            self.unheard = 0.0;
            self.frame.spectrum = self.music.get_or_insert_default().listen(seconds);
        } else if self.music.is_some() {
            self.unheard += seconds;
            if self.unheard > 5.0 {
                self.music = None;
                self.frame.spectrum = Spectrum::default();
            }
        }
    }

    /// Tells the scripts and the layers what the user listens to, if they want to know.
    fn follow_songs(&mut self) {
        if !self.scripts.as_ref().is_some_and(|scripts| scripts.hears_media) && !self.choices.wants_covers() {
            return;
        }
        for news in self.songs.get_or_insert_default().news() {
            let (name, value) = match news {
                News::Enabled(enabled) => ("mediaStatusChanged", json!({ "enabled": enabled })),
                News::Playback(playback) => ("mediaPlaybackChanged", json!({ "state": playback as u8 })),
                News::Song(Song { title, subtitle, artist, album, album_artist, genres, kind }) => {
                    let song = json!({
                        "title": title, "subTitle": subtitle, "artist": artist, "albumTitle": album,
                        "albumArtist": album_artist, "genres": genres, "contentType": kind,
                    });
                    ("mediaPropertiesChanged", song)
                }
                News::Timeline(Timeline { position, duration }) => {
                    ("mediaTimelineChanged", json!({ "position": position, "duration": duration }))
                }
                News::Cover(cover) => {
                    if let Err(error) = self.choices.show(&self.painter.gpu, cover.as_deref()) {
                        self.problems.push(error);
                    }
                    let colors = cover.as_ref().map(|cover| cover.colors).unwrap_or_default();
                    let text = |[red, green, blue]: [f32; 3]| format!("{red} {green} {blue}");
                    let event = json!({
                        "hasThumbnail": cover.is_some(),
                        "primaryColor": text(colors.primary),
                        "secondaryColor": text(colors.secondary),
                        "tertiaryColor": text(colors.tertiary),
                        "textColor": text(colors.text),
                        "highContrastColor": text(colors.contrast),
                    });
                    ("mediaThumbnailChanged", event)
                }
            };
            if let Some(scripts) = &mut self.scripts {
                scripts.event(&mut self.world, name, value.to_string());
            }
        }
    }

    /// Stops everything that goes on without the scene, or lets it go on.
    pub fn pause(&mut self, paused: bool) {
        self.choices.pause(paused);
        self.films.iter().for_each(|film| film.pause(paused));
        self.sounds.pause(paused);
        if paused {
            self.music = None;
        }
    }

    /// The volume of all sounds from 0 to 1. A new scene is silent.
    pub fn set_volume(&mut self, volume: f32) {
        self.sounds.set_volume(volume);
    }

    /// The number of pixels for one unit of the scene.
    fn scale(&self) -> f32 {
        let screen = self.size.map(|side| side as f32);
        match self.world.size {
            Some(size) => {
                let [left, bottom, right, top] = self.builtin.fit.edges(size, screen);
                (screen[0] / (right - left)).max(screen[1] / (top - bottom))
            }
            None => 1.0,
        }
    }

    /// Says what the mouse does. The scene follows it with the next step.
    pub fn point(&mut self, pointer: Pointer) {
        self.pointer = pointer;
    }

    /// Lets the scene go on by a time in seconds.
    pub fn advance(&mut self, seconds: f32) {
        self.seconds += f64::from(seconds);
        let frame = &mut self.frame;
        (frame.time, frame.frame_time, frame.daytime) = (self.seconds as f32, seconds, daytime());
        frame.pointer_last = frame.pointer;
        (frame.pointer, frame.pointer_down) = (self.pointer.place, self.pointer.pressed);
        self.camera.advance(&self.world, seconds, frame.time, self.pointer.place, self.builtin.parallax);
        self.look();
        self.world.animate(seconds);
        self.follow_music(seconds);
        let properties = &self.world.properties;
        let file_of = |name: &str| properties.get(name).map(Value::as_text).unwrap_or_default();
        let errors = self.choices.follow(&self.painter.gpu, &self.files, file_of);
        self.problems.extend(errors);
        self.follow_songs();
        self.play_films();
        if let Some(scripts) = &mut self.scripts {
            let [x, y] = self.pointer.place;
            let [x, y, _] = self.frame.view_projection.inverse().project([x * 2.0 - 1.0, 1.0 - y * 2.0, 0.5]);
            let (camera, frame) = (&self.camera, &self.frame);
            let view = |world: &World, index: usize| place(world, camera, frame, index);
            self.mouse.follow(&mut self.world, scripts, self.pointer, view);
            scripts.tick(&mut self.world, &self.frame, [x, y]);
            self.problems.extend(scripts.messages());
        }
        self.world.arrange();
        for change in std::mem::take(&mut self.world.changes) {
            match self.things.get_mut(change.object) {
                Some(Thing::Layer(layer)) => layer.set(change.pass, &change.name, &change.value),
                Some(Thing::Body(body)) => body.set(change.pass, &change.name, &change.value),
                _ => {}
            }
        }
        for (thing, object) in self.things.iter_mut().zip(&self.world.objects) {
            let is_outdated = match thing {
                Thing::Layer(layer) => layer.is_outdated(&self.choices),
                Thing::Body(body) => body.is_outdated(object),
                _ => false,
            };
            if is_outdated {
                *thing = Thing::Waiting;
            }
        }
        self.load_shown();
        if !self.write_texts() {
            // A text that gets another style needs other shaders.
            self.load_shown();
            self.write_texts();
        }
        self.move_particles();
        self.sounds.advance(&mut self.world, &self.frame.view);
        self.problems.append(&mut self.sounds.problems);
    }

    /// Lets all systems of particles go on.
    fn move_particles(&mut self) {
        let mut counts = HashMap::new();
        self.world.requests.retain(|request| match request {
            Request::Emit { object, count } => {
                *counts.entry(*object).or_default() += *count;
                false
            }
            _ => true,
        });
        let Self { frame, world, things, camera, .. } = self;
        for (index, thing) in things.iter_mut().enumerate() {
            let Thing::Dust(dust) = thing else { continue };
            let offset = camera.offset(world, index);
            let around = Around {
                time: frame.time,
                frame_time: frame.frame_time,
                daytime: frame.daytime,
                spectrum: &frame.spectrum,
                pointer: pointer_place(&frame.view_projection, frame.pointer, offset),
                eye: frame.eye,
                edges: world.size.map(|[width, height]| [0.0, 0.0, width, height]),
            };
            frame.wants_music.set(frame.wants_music.get() || dust.hears_music);
            dust.advance(&mut world.objects[index], &around, counts.remove(&index).unwrap_or_default());
        }
    }

    /// Writes all texts that changed. Says whether that is all, or some layers have to be loaded again for it.
    fn write_texts(&mut self) -> bool {
        let mut complete = true;
        let Self { painter, fonts, files, world, things, problems, camera, frame, .. } = self;
        for (index, thing) in things.iter_mut().enumerate() {
            let Thing::Layer(layer) = thing else { continue };
            let object = &world.objects[index];
            if !matches!(object.kind, Kind::Text(_)) || !(object.shown || layer.wanted) {
                continue;
            }
            let (model, view_projection) = place(world, camera, frame, index);
            let scale = scale_on_screen(&(model * view_projection), frame.screen);
            let object = &mut world.objects[index];
            if fonts.is_none() {
                match Fonts::new() {
                    Ok(new) => *fonts = Some(Rc::new(new)),
                    Err(error) => problems.push(error),
                }
            }
            if let Some(fonts) = fonts
                && !layer.write(&painter.gpu, fonts, files, object, scale, problems)
            {
                *thing = Thing::Waiting;
                complete = false;
            }
        }
        complete
    }

    /// What the scripts want to keep for the next time, if that changed.
    pub fn storage(&self) -> Option<Storage> {
        self.scripts.as_ref()?.storage()
    }

    /// Works out how the scene is seen.
    fn look(&mut self) {
        let (general, frame) = (&self.world.general, &mut self.frame);
        frame.screen = self.size.map(|side| side as f32);
        (frame.ambient, frame.skylight) = (general.ambient_color, general.skylight_color);
        frame.lights = Lights::collect(&self.world);
        let fog = |on: bool, [red, green, blue]: [f32; 3], [start, end]: [f32; 2], [thin, thick]: [f32; 2]| {
            let length = if end == start { 1e-5 } else { end - start };
            let density = if on { [thin, thick - thin] } else { [0.0; 2] };
            [[red, green, blue, 1.0], [start, length, density[0], density[1]]]
        };
        frame.fog_distance = fog(
            general.fog_distance,
            general.fog_distance_color,
            [general.fog_distance_start, general.fog_distance_end],
            [general.fog_distance_start_density, general.fog_distance_end_density],
        );
        frame.fog_height = fog(
            general.fog_height,
            general.fog_height_color,
            [general.fog_height_start, general.fog_height_end],
            [general.fog_height_start_density, general.fog_height_end_density],
        );
        self.camera.look(&self.world, &self.builtin.fit, frame);
    }

    /// The order in which layers are drawn. A layer whose picture others use comes before the first of them, and once
    /// more when it is its turn to be drawn to the scene.
    fn turns(&self) -> Vec<Turn> {
        let world = &self.world;
        let mut turns = Vec::with_capacity(world.order.len());
        let mut shared = HashSet::new();
        let mut shown = world.order.iter().copied().filter(|&index| world.objects[index].shown).collect::<Vec<_>>();
        let mut add = |index: usize, round: Round| {
            let is_part = match &self.things[index] {
                Thing::Layer(layer) => round.has(layer.is_sheer()),
                Thing::Dust(_) => round.has(true),
                Thing::Body(body) => body.has(round),
                Thing::Nothing | Thing::Waiting => false,
            };
            if is_part {
                self.share_first(index, &mut turns, &mut shared, 0);
                turns.push(Turn::Draw(index, round));
            }
        };
        if !world.transparent_sorting || world.size.is_some() {
            if world.custom_order {
                shown.sort_by_key(|&index| world.objects[index].sort_order);
            }
            shown.into_iter().for_each(|index| add(index, Round::Only));
            return turns;
        }
        shown.iter().for_each(|&index| add(index, Round::Solid));
        let forward = std::array::from_fn(|row| -self.frame.view.0[row][2]);
        let far = |index: usize| dot(world.objects[index].matrix.origin(), forward);
        shown.sort_by(|&one, &other| {
            let order = |index: usize| world.objects[index].sort_order;
            far(other).total_cmp(&far(one)).then(order(one).cmp(&order(other)))
        });
        shown.into_iter().for_each(|index| add(index, Round::Sheer));
        turns
    }

    /// Adds the turns of the layers that an object needs, and of itself if others need it.
    fn share_first(&self, index: usize, turns: &mut Vec<Turn>, shared: &mut HashSet<usize>, depth: usize) {
        // Layers may need each other. Then one of them gets the picture from the frame before.
        if depth > 20 || shared.contains(&index) {
            return;
        }
        let (needs, wanted): (Vec<_>, _) = match &self.things[index] {
            Thing::Layer(layer) => (layer.needs(&self.world.objects[index]).collect(), layer.wanted),
            Thing::Body(body) => (body.needs().collect(), false),
            _ => return,
        };
        if wanted {
            shared.insert(index);
        }
        for id in needs {
            if let Some(other) = self.world.objects.iter().position(|object| object.id == id && !object.removed) {
                self.share_first(other, turns, shared, depth + 1);
            }
        }
        if wanted {
            turns.push(Turn::Share(index));
        }
    }

    /// The format of all pictures that do not ask for another one.
    fn format(&self) -> DXGI_FORMAT {
        if self.hdr { DXGI_FORMAT_R16G16B16A16_FLOAT } else { DXGI_FORMAT_R8G8B8A8_UNORM }
    }

    /// Loads what is needed after everything has been drawn. Says whether the scene begins or stops to glow.
    fn load_finish(&mut self) -> bool {
        let glows = self.world.general.bloom && self.quality.glow != Glow::Off;
        let Self { files, library, problems, .. } = self;
        let mut check = |error: String| problems.push(format!("the glow cannot be drawn: {error}"));
        let changed = glows != self.bloom.is_some();
        if changed {
            self.bloom = glows.then(|| Bloom::load(files, library, self.hdr).map_err(&mut check).ok()).flatten();
        }
        if self.finish.is_none() && (self.hdr || self.camera.visibility(&self.world) < 1.0) {
            self.finish = Finish::load(files, library).map_err(check).ok();
        }
        changed
    }

    /// Works out the next picture. Says whether it differs from the one before.
    pub fn prepare(&mut self) -> bool {
        self.look();
        let Builtin { fit, bars, .. } = &self.builtin;
        let color = if fit.has_bars() { *bars } else { self.world.general.clear_color };
        let turns = self.turns();
        let mut changed = color != self.drawn.1 || turns != self.drawn.0;
        let mut errors = Vec::new();
        changed |= self.load_finish();
        let format = self.format();
        let Self { painter, pool, frame, pictures, choices, world, things, camera, hdr, .. } = self;
        let scope = Scope { painter, pool, frame, format, pictures, choices, hdr: *hdr };
        let mut prepared = HashMap::new();
        for turn in &turns {
            let (index, round) = match *turn {
                Turn::Share(index) => (index, None),
                Turn::Draw(index, round) => (index, Some(round)),
            };
            let (object, shown) = (&world.objects[index], round.is_some());
            if let Thing::Dust(dust) = &mut things[index] {
                let view_projections = [frame.view_projection, camera.deep];
                changed |= dust.prepare(&scope, camera.offset(world, index), view_projections, changed);
                continue;
            }
            if let (Thing::Body(body), Some(round)) = (&mut things[index], round) {
                let (model, view_projection) = place(world, camera, frame, index);
                changed |= body.prepare(&scope, Placement { model, view_projection }, round, changed);
                continue;
            }
            let (Thing::Layer(layer), Some(look)) = (&mut things[index], object.look()) else { continue };
            // What a shared layer looks like has been worked out when the first of the others needed it.
            if let Some(new) = prepared.get(&index) {
                changed |= shown && *new;
                continue;
            }
            let (model, view_projection) = place(world, camera, frame, index);
            let placement = Placement { model, view_projection };
            match layer.prepare(&scope, object, look, placement, changed) {
                Ok(new) if shown => changed |= new,
                Ok(new) => {
                    prepared.insert(index, new);
                }
                Err(error) => errors.push(format!("layer \"{}\": {error}", object.name)),
            }
        }
        if let Some(bloom) = &mut self.bloom {
            changed |= bloom.prepare(&world.general, self.size);
        }
        if let Some(finish) = &mut self.finish {
            changed |= finish.prepare(&scope, 1.0 - camera.visibility(world), world.properties.get("schemecolor"));
        }
        self.drawn = (turns, color);
        self.problems.extend(errors);
        changed
    }

    /// Gets the buffer that keeps what is in front, if the scene needs one.
    fn depth_for(&mut self, surface: &Surface) -> Result<Option<ID3D11DepthStencilView>> {
        if self.world.size.is_some() && !self.things.iter().any(|thing| matches!(thing, Thing::Body(_))) {
            return Ok(None);
        }
        let size = [surface.width, surface.height];
        if self.depth.as_ref().is_none_or(|(_, known)| *known != size) {
            let depth = self.painter.gpu.depth(size[0], size[1]);
            self.depth = Some((depth.map_err(|error| format!("there is no room for the depth: {error}"))?, size));
        }
        Ok(self.depth.as_ref().map(|(depth, _)| depth.clone()))
    }

    /// Draws the picture that [`Scene::prepare`] worked out.
    pub fn draw(&mut self, surface: &Surface) {
        let mut errors = Vec::new();
        let format = self.format();
        let depth = self.depth_for(surface).unwrap_or_else(|error| {
            errors.push(error);
            None
        });
        let Self { painter, pool, frame, pictures, choices, world, things, drawn, hdr, bloom, finish, .. } = self;
        let scope = Scope { painter, pool, frame, format, pictures, choices, hdr: *hdr };
        // Colors that are brighter than white need a picture of their own.
        let bright = hdr.then(|| pool.take([surface.width, surface.height], BRIGHT, false));
        let bright = bright.and_then(|result| result.map_err(|error| errors.push(error)).ok());
        let picture = bright.as_ref().map_or(surface, |bright| bright);
        let mut canvas = Canvas::new(picture.clone(), depth);
        canvas.clear(painter, drawn.1);
        for turn in &drawn.0 {
            let (Turn::Share(index) | Turn::Draw(index, _)) = *turn;
            let result = match (&mut things[index], turn) {
                (Thing::Layer(layer), Turn::Share(_)) => layer.share(&scope, &mut canvas),
                (Thing::Layer(layer), Turn::Draw(..)) => layer.draw(&scope, &mut canvas),
                (Thing::Body(body), Turn::Draw(_, round)) => body.draw(&scope, &mut canvas, *round),
                (Thing::Dust(dust), _) => dust.draw(&scope, &mut canvas),
                _ => continue,
            };
            if let Err(error) = result {
                errors.push(format!("\"{}\": {error}", world.objects[index].name));
            }
        }
        let result = match (bloom, &mut *finish) {
            (Some(bloom), _) => bloom.draw(&scope, picture, surface),
            (None, Some(finish)) if bright.is_some() => finish.show(&scope, picture, surface),
            _ => Ok(()),
        };
        let faded = finish.as_mut().map_or(Ok(()), |finish| finish.fade(&scope, surface));
        errors.extend(result.err().into_iter().chain(faded.err()));
        drop(bright);
        pool.end_frame();
        self.problems.extend(errors);
    }
}

/// What is done with a layer in a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Turn {
    /// Its picture is made for other layers.
    Share(usize),
    /// It is drawn to the scene, or a part of it.
    Draw(usize, Round),
}

/// Where a layer is in the scene, and how it gets from there to the screen.
fn place(world: &World, camera: &Camera, frame: &Frame, index: usize) -> (Matrix, Matrix) {
    let object = &world.objects[index];
    let look = object.look();
    let [x, y] = look.map_or([0.0; 2], Look::offset);
    let mut model = Matrix::moved([x, y, 0.0]) * object.matrix * Matrix::moved(camera.offset(world, index));
    if let (Kind::Text(text), Some(edges)) = (&object.kind, camera.edges) {
        let [across, up] = anchor(&text.writing.anchor, edges, world.size.unwrap_or_default());
        model = model * Matrix::moved([across, up, 0.0]);
    }
    let deep = world.size.is_some() && look.is_some_and(|look| look.perspective);
    (model, if deep { camera.deep } else { frame.view_projection })
}

/// The number of pixels for one unit of something in the middle of its own space.
fn scale_on_screen(matrix: &Matrix, screen: [f32; 2]) -> f32 {
    let distance = matrix.0[3][3].abs().max(1e-6);
    let length = |row: &[f32; 4]| (row[0] * screen[0] / 2.0).hypot(row[1] * screen[1] / 2.0) / distance;
    length(&matrix.0[0]).max(length(&matrix.0[1]))
}

/// How far something has to move that keeps its distance from an edge of the screen.
fn anchor(name: &str, [left, bottom, right, top]: [f32; 4], [width, height]: [f32; 2]) -> [f32; 2] {
    let has = |side: &str| name.contains(side);
    let across = if has("left") {
        left
    } else if has("right") {
        right - width
    } else {
        (left + right - width) / 2.0
    };
    let up = if has("bottom") {
        bottom
    } else if has("top") {
        top - height
    } else {
        (bottom + top - height) / 2.0
    };
    if name.is_empty() || name == "none" { [0.0; 2] } else { [across, up] }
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
