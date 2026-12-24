//! Pictures and texts with their effects.
//!
//! The material of a layer makes its first picture. Each effect then turns that into another one, and the last pass of
//! all draws to the scene instead. Passes that get the same values and textures as in the frame before would make the
//! same picture again, so the picture after them is kept as long as that is true.

use super::canvas::Canvas;
use super::chain::{Chain, Current, Given, Input, LayerPass, Loader, News, Owner, Placement, Scope, Step, Target};
use super::choices::Choices;
use super::engine::Drawn;
use super::pass::{Manner, Mesh};
use super::pool::Lent;
use super::texture::Texture;
use crate::Result;
use crate::gpu::Gpu;
use crate::scene::files::Files;
use crate::scene::material::{Blending, Material, Model, UserTexture};
use crate::scene::math::Matrix;
use crate::scene::media;
use crate::scene::object::{Kind, Look, Object, Writing};
use crate::scene::tex::Format;
use crate::scene::text::{Fonts, Lines, Raster};
use crate::scene::value::Value;
use crate::scene::world::{PassPlace, World};
use std::rc::Rc;
use std::sync::Arc;

/// The longest side of the picture of a text, in pixels.
const LONGEST: f32 = 8192.0;

/// How the first picture of a layer comes about.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Base {
    /// From a texture, a color or letters.
    Own,
    /// From what is behind the rectangle of the layer.
    Behind,
    /// From the whole screen.
    Screen,
}

/// Something that is drawn to the first picture of a layer.
struct Part {
    pass: LayerPass,
    /// Without one, there is nothing to draw at the moment.
    mesh: Option<Mesh>,
}

/// The parts of a text layer.
const BACKGROUND: usize = 0;
const LETTERS: usize = 1;
const EMOJI: usize = 2;

/// A text as it is on the graphics card.
struct Written {
    writing: Writing,
    lines: Option<Lines>,
    /// The number of pixels for one unit of the scene.
    scale: f32,
    /// Up to how many pixels away from the letters the shader can still see them.
    margin: usize,
}

/// What the drawing of a layer consists of at the moment.
#[derive(Default, PartialEq)]
struct Plan {
    /// The effects that are switched on.
    active: Vec<usize>,
    /// The effects can start from the texture itself.
    skip_base: bool,
    /// The finished picture is drawn to the scene in a pass of its own.
    finish: bool,
    /// Nothing of the layer can be seen, because it is outside of the screen or transparent.
    hidden: bool,
}

pub struct Layer {
    pub id: i64,
    parts: Vec<Part>,
    kind: Base,
    /// Whether the material shows its texture without changing anything about it.
    is_copy: bool,
    effects: Vec<Option<Chain>>,
    /// Other layers whose pictures are used, each with the number of the effect that does it.
    needs: Vec<(Option<usize>, i64)>,
    finish: Option<LayerPass>,
    /// The number of the mode with which the layer changes the colors behind it.
    pub blend_mode: i32,
    /// How the layer is put on top of the scene.
    manner: Manner,
    /// The size of the picture in pixels, and the one that shaders are told.
    size: [u32; 2],
    nominal: [f32; 2],
    /// Whether the picture is as large as the rectangle, because no texture has a size of its own.
    follows: bool,
    /// The size of the rectangle in the scene.
    rectangle: [f32; 2],
    mesh: Mesh,
    /// The part of the texture that is not only there to fill it up.
    end: [f32; 2],
    /// An animated texture, and the frame of it that is shown.
    sprite: Option<(Arc<Texture>, usize)>,
    written: Option<Box<Written>>,
    /// What the user or the music chooses for the first picture.
    choice: Option<UserTexture>,
    /// Whether the layer only shows what is behind it, so that there is nothing to do without effects.
    is_window: bool,
    /// Whether fog can hide the layer, which the last pass has to do.
    foggy: bool,
    /// Whether something about the first picture changed that no value of a pass tells.
    fresh: bool,
    plan: Plan,
    /// The number of steps at the beginning that make the same picture as before. The first picture is one of them.
    steady: usize,
    /// A picture that was kept, and after how many steps.
    kept: Option<(usize, Rc<Lent>)>,
    /// The picture of this frame, from when others need it until it is drawn to the scene.
    ready: Option<Current>,
    /// Whether other layers use the picture of this one.
    pub wanted: bool,
    fit: Matrix,
}

/// What differs between the kinds of layers when they are loaded.
struct Start {
    parts: Vec<Part>,
    kind: Base,
    is_copy: bool,
    manner: Manner,
    size: [u32; 2],
    nominal: [f32; 2],
    follows: bool,
    rectangle: [f32; 2],
    end: [f32; 2],
    sprite: Option<(Arc<Texture>, usize)>,
    written: Option<Box<Written>>,
    choice: Option<UserTexture>,
    is_window: bool,
    foggy: bool,
}

impl Layer {
    pub fn load(loader: &Loader, world: &mut World, object: usize, wanted: bool) -> Result<(Self, Vec<String>)> {
        let start = match &world.objects[object].kind {
            Kind::Image(_) => Self::load_picture(loader, world, object, wanted)?,
            Kind::Text(_) => Self::load_text(loader, world, object)?,
            _ => return Err("this object is neither a picture nor a text".to_owned()),
        };
        let mut problems = Vec::new();
        let files: Vec<_> = world.objects[object].effects().iter().map(|effect| effect.file.clone()).collect();
        let mut effects = Vec::with_capacity(files.len());
        for (index, file) in files.iter().enumerate() {
            let chain = Chain::load(loader, world, object, index, start.nominal, start.size);
            effects.push(chain.map_err(|error| problems.push(format!("effect {file}: {error}"))).ok());
        }
        let blend_mode = world.objects[object].look().map_or(0, |look| look.blend_mode);
        let mut layer = Self {
            id: world.objects[object].id,
            parts: start.parts,
            kind: start.kind,
            is_copy: start.is_copy,
            effects,
            needs: Vec::new(),
            finish: None,
            blend_mode: 0,
            manner: start.manner,
            size: start.size,
            nominal: start.nominal,
            follows: start.follows,
            rectangle: start.rectangle,
            mesh: Mesh::rectangle(&loader.painter.gpu, start.rectangle, [1.0; 2])?,
            end: start.end,
            sprite: start.sprite,
            written: start.written,
            choice: start.choice,
            is_window: start.is_window,
            foggy: start.foggy,
            fresh: true,
            plan: Plan::default(),
            steady: 0,
            kept: None,
            ready: None,
            wanted,
            fit: fit(start.rectangle),
        };
        layer.find_needs();
        layer.set_blend_mode(loader, world, object, blend_mode)?;
        Ok((layer, problems))
    }

    fn load_picture(loader: &Loader, world: &mut World, object: usize, wanted: bool) -> Result<Start> {
        let id = world.objects[object].id;
        let Kind::Image(image) = &world.objects[object].kind else { return Err("this is not a picture".to_owned()) };
        let image = image.clone();
        let model = Model::load(loader.files, &image.model)?;
        let mut material = Material::load(loader.files, &model.material)?;
        material.change(&image.instance);

        let place = PassPlace { effect: None, pass: 0 };
        let owner = Owner { object, id, place, buffers: &[] };
        let texture = material.textures.first().cloned().flatten().and_then(|name| loader.find(&name, &owner));
        let texture = match texture {
            Some(Input::Texture(texture)) => Some(texture),
            _ => None,
        };
        let size_of = |texture: &Arc<Texture>| match texture.frame_size {
            Some(size) => size,
            None => [texture.resolution[2], texture.resolution[3]],
        };
        let mut picture = texture.as_ref().map(size_of);
        let natural = picture;
        let choice = material.user_textures.first().cloned().flatten();
        let chosen = match &choice {
            Some(name) => loader.choose(world, name)?,
            None => None,
        };
        if chosen.is_some() {
            // The layer keeps its size on the screen, but not the number of pixels that its own picture had.
            picture = None;
        }
        let texture = chosen.or(texture);
        let animated = texture.as_ref().is_some_and(|texture| !texture.frames.is_empty());
        if let Some(texture) = &texture
            && world.objects[object].playback.is_none()
        {
            let playback = media::frames(texture.frames.iter().map(|frame| frame.seconds));
            world.objects[object].playback = playback.map(Box::new);
        }
        let kind = match (model.fullscreen, model.passthrough) {
            (true, _) => Base::Screen,
            (_, true) => Base::Behind,
            _ => Base::Own,
        };

        let mut rectangle = image.look.size;
        let area = world.size.unwrap_or(loader.screen);
        if kind == Base::Screen {
            rectangle = loader.screen;
        } else if model.project {
            rectangle = area;
        } else if rectangle[0] < 0.0 || rectangle[1] < 0.0 {
            rectangle = model.size.or(natural).unwrap_or(area);
        }
        if let Some(look) = world.objects[object].look_mut() {
            look.size = rectangle;
        }

        // A texture sets the number of pixels itself. Everything else gets as many as the screen has.
        let (nominal, size) = match picture {
            Some(picture) => (picture, picture),
            None if kind == Base::Screen => (rectangle, rectangle),
            None => {
                // In a scene with depth, the distance would matter as well, which can change all the time.
                let [across, down] =
                    if world.size.is_some() { stretch(&world.objects[object].matrix) } else { [1.0; 2] };
                let pixels = |side: f32, stretch: f32| side * (stretch * loader.scale).clamp(0.25, 4.0);
                let width = pixels(rectangle[0], across).min(loader.screen[0] * 2.0);
                (rectangle, [width, pixels(rectangle[1], down).min(loader.screen[1] * 2.0)])
            }
        };
        let size = size.map(|side| (side.round() as u32).clamp(1, 16384));

        let direct = image.effects.is_empty() && image.look.blend_mode == 0 && !wanted;
        let mut combos = Vec::new();
        if animated {
            combos.push(("SPRITESHEET", 1));
        }
        if direct && material.blending.preparation() != 0 {
            combos.push(("NATIVEBLENDPREP", material.blending.preparation()));
        }
        let is_generic = material.shader.starts_with("genericimage");
        let has = |name: &str| is_generic && material.combos.get(name).is_some_and(|&on| on != 0);
        if !direct && (has("LIGHTING") || has("REFLECTION")) {
            // The light falls on the layer in the scene, although it is drawn to a picture of its own.
            combos.push(("PRELIGHTING", 1));
        }
        let program = loader.library.program(loader.files, &material.shader)?;
        let foggy = kind == Base::Own
            && !loader.switches.foggy.is_empty()
            && program.choose(&material.combos, |_| false).get("FOG").is_some_and(|&on| on != 0);
        if direct && foggy {
            combos.push(("FOG_COMPUTED", 1));
        }
        let base = loader.pass(world, &material, &owner, &[], &combos)?;
        let is_copy = kind == Base::Own
            && choice.is_none()
            && texture.as_ref().is_some_and(|texture| {
                let [width, height, across, down] = texture.resolution;
                !animated && (width, height) == (across, down)
            })
            && is_generic
            && !["LIGHTING", "REFLECTION", "MULTI"].into_iter().any(has)
            && material.constants.is_empty();
        let end = match &texture {
            Some(texture) if !animated => {
                let [width, height, across, down] = texture.resolution;
                [across / width, down / height]
            }
            _ => [1.0, 1.0],
        };
        let gpu = &loader.painter.gpu;
        let mesh = match kind {
            Base::Screen => loader.painter.everything.clone(),
            _ => Mesh::rectangle(gpu, rectangle, end)?,
        };
        Ok(Start {
            parts: vec![Part { pass: base, mesh: Some(mesh) }],
            kind,
            is_copy,
            manner: Manner {
                blending: if kind == Base::Screen { Blending::Normal } else { material.blending },
                ..Manner::of(&material)
            },
            size,
            nominal,
            follows: picture.is_none(),
            rectangle,
            end,
            sprite: texture.filter(|_| animated).map(|texture| (texture, 0)),
            written: None,
            choice,
            is_window: model.passthrough,
            foggy,
        })
    }

    /// Gets the passes for text ready. The letters come later, with [`Layer::write`].
    fn load_text(loader: &Loader, world: &mut World, object: usize) -> Result<Start> {
        let id = world.objects[object].id;
        let Kind::Text(text) = &world.objects[object].kind else { return Err("this is not a text".to_owned()) };
        let writing = text.writing.clone();
        let depth = if writing.depth_test && world.size.is_none() { "_depth" } else { "" };
        let style = styles(&writing);
        let letters = if writing.styled { "basefont_msdf" } else { "basefont" };
        let owner = Owner { object, id, place: PassPlace { effect: None, pass: 0 }, buffers: &[] };
        let mut part = |name: &str, combos: &[(&str, i32)]| {
            let material = Material::load(loader.files, &format!("materials/fonts/{name}{depth}.json"))?;
            Ok::<_, String>(Part { pass: loader.pass(world, &material, &owner, &[], combos)?, mesh: None })
        };
        let parts = vec![part("fontbackground", &[])?, part(letters, &style)?, part("basefontrgba", &[])?];
        let written = Written {
            // Nothing is written yet, so that the first look at the text finds a difference.
            writing: Writing { point_size: f32::NAN, ..writing },
            lines: None,
            scale: 1.0,
            margin: 0,
        };
        Ok(Start {
            parts,
            kind: Base::Own,
            is_copy: false,
            manner: Manner { blending: Blending::Translucent, depth_test: !depth.is_empty(), depth_write: false },
            size: [1; 2],
            nominal: [1.0; 2],
            follows: true,
            rectangle: [0.0; 2],
            end: [1.0; 2],
            sprite: None,
            written: Some(Box::new(written)),
            choice: None,
            is_window: false,
            foggy: false,
        })
    }

    /// Writes a text again if anything about it changed. `scale` is the number of pixels for one unit of the text.
    /// Says whether that worked without loading the layer again.
    pub fn write(
        &mut self,
        gpu: &Gpu,
        fonts: &Fonts,
        files: &Files,
        object: &mut Object,
        scale: f32,
        problems: &mut Vec<String>,
    ) -> bool {
        let name = &object.name;
        let (Kind::Text(text), Some(written)) = (&mut object.kind, &mut self.written) else { return true };
        let same = written.writing == text.writing;
        let wanted = scale.clamp(0.05, 8.0);
        // Letters that grow a little do not have to be drawn again for that.
        if same && wanted <= written.scale * 1.05 && wanted >= written.scale * 0.4 {
            return true;
        }
        if styles(&written.writing) != styles(&text.writing) || written.writing.depth_test != text.writing.depth_test {
            return false;
        }
        let mut report = |error: String| problems.push(format!("layer \"{name}\": {error}"));
        if !same || written.lines.is_none() {
            written.writing.clone_from(&text.writing);
            written.lines = match fonts.arrange(files, &text.writing) {
                Ok((lines, problem)) => {
                    problem.map(&mut report);
                    Some(lines)
                }
                Err(error) => {
                    report(error);
                    None
                }
            };
        }
        self.fresh = true;
        self.parts.iter_mut().for_each(|part| part.mesh = None);
        written.scale = wanted;
        let writing = &written.writing;
        text.look.alignment = format!("{} {}", writing.horizontal, writing.vertical);
        text.look.size = written.lines.as_ref().map_or([0.0; 2], |lines| lines.size);
        let [width, height] = text.look.size;
        let mut whole = [width + 2.0 * writing.padding[0].max(0.0), height + 2.0 * writing.padding[1].max(0.0)];
        if width <= 0.0 {
            whole = [0.0; 2];
        }
        let Some(lines) = written.lines.as_ref().filter(|_| width > 0.0) else {
            self.rectangle = whole;
            return true;
        };
        let scale = lines.limit(wanted).min(LONGEST / whole[0].max(whole[1]));

        let far = |on: bool, distance: f32| if on { distance.abs() } else { 0.0 };
        let reach = far(writing.shadow, writing.shadow_radius)
            + far(writing.shadow, writing.shadow_offset[0].abs().max(writing.shadow_offset[1].abs()));
        let reach = far(writing.outline, writing.outline_width) + reach.max(far(writing.blur, writing.blur_radius));
        written.margin = (reach * scale).ceil().clamp(2.0, 256.0) as usize;
        let rasters = if writing.styled {
            let letters = lines.draw_distances(scale, written.margin);
            letters.and_then(|letters| Ok([letters, lines.draw(scale)?[1].take()]))
        } else {
            lines.draw(scale)
        };
        let rasters = rasters.map_err(&mut report).unwrap_or_default();
        let show = |part: &mut Part, raster: &Raster| {
            let bytes = raster.pixels.len() / (raster.width * raster.height).max(1) as usize;
            let format = if bytes == 1 { Format::R8 } else { Format::Rgba8 };
            let texture = Texture::from_pixels(gpu, "a text", [raster.width, raster.height], format, &raster.pixels)?;
            let [left, top, right, bottom] = raster.area;
            let area = [left - width / 2.0, height / 2.0 - top, right - width / 2.0, height / 2.0 - bottom];
            part.mesh = Some(Mesh::area(gpu, area, [1.0; 2])?);
            if let Some(input) = part.pass.inputs.first_mut() {
                *input = Some(Input::Texture(Arc::new(texture)));
            }
            Ok::<_, String>(())
        };
        for (part, raster) in [LETTERS, EMOJI].into_iter().zip(&rasters) {
            if let Some(raster) = raster
                && let Err(error) = show(&mut self.parts[part], raster)
            {
                report(error);
            }
        }
        let has_background = writing.background;
        if let Err(error) = self.set_rectangle(gpu, whole, scale) {
            report(error);
        }
        if has_background {
            self.parts[BACKGROUND].mesh = Some(self.mesh.clone());
        }
        true
    }

    /// Gets the pass ready that draws the finished picture, as far as one is needed.
    pub fn set_blend_mode(&mut self, loader: &Loader, world: &mut World, object: usize, mode: i32) -> Result<()> {
        self.blend_mode = mode;
        self.finish = None;
        let prepared = self.manner.blending.preparation() >= 2 && !self.effects.is_empty();
        let ends = self.effects.iter().flatten().all(|chain| chain.ending.is_some());
        let foggy = self.foggy && !self.effects.is_empty();
        if mode == 0 && !self.wanted && !prepared && !foggy && ends {
            return Ok(());
        }
        let material = Material::load(loader.files, "materials/util/effectpassthrough_4.json")?;
        let place = PassPlace { effect: Some(usize::MAX), pass: 0 };
        let owner = Owner { object, id: self.id, place, buffers: &[] };
        let preparation = self.manner.blending.preparation();
        let mut combos = vec![if mode != 0 { ("BLENDMODE", mode) } else { ("NATIVEBLENDPREP", preparation) }];
        if self.foggy {
            combos.push(("FOG_COMPUTED", 1));
        }
        self.finish = Some(loader.pass(world, &material, &owner, &[], &combos)?);
        Ok(())
    }

    fn find_needs(&mut self) {
        let layers = |pass: &LayerPass| {
            let layers = pass.inputs.iter().flatten().filter_map(|input| match input {
                Input::Layer(id) => Some(*id),
                _ => None,
            });
            layers.collect::<Vec<_>>()
        };
        let mut needs: Vec<_> = self.parts.iter().flat_map(|part| layers(&part.pass)).map(|id| (None, id)).collect();
        for (number, chain) in self.effects.iter().enumerate() {
            for step in chain.iter().flat_map(|chain| &chain.steps) {
                if let Step::Draw { pass, .. } = step {
                    needs.extend(layers(pass).into_iter().map(|id| (Some(number), id)));
                }
            }
        }
        self.needs = needs;
    }

    /// Whether the layer lets through what is behind it.
    pub fn is_sheer(&self) -> bool {
        self.manner.blending.is_sheer()
    }

    /// All layers whose pictures this one can need.
    pub fn all_needs(&self) -> impl Iterator<Item = i64> {
        self.needs.iter().map(|&(_, id)| id)
    }

    /// The layers whose pictures this one needs at the moment.
    pub fn needs<'a>(&'a self, object: &'a Object) -> impl Iterator<Item = i64> + 'a {
        let on = |effect: usize| object.effects().get(effect).is_some_and(|effect| effect.visible);
        self.needs.iter().filter(move |(effect, _)| effect.is_none_or(on)).map(|&(_, id)| id)
    }

    /// Changes a value of a material.
    pub fn set(&mut self, place: PassPlace, name: &str, value: &Value) {
        if let Some(pass) = self.pass_mut(place) {
            pass.pass.set(name, value);
        }
    }

    pub fn get(&mut self, place: PassPlace, name: &str) -> Option<Value> {
        self.pass_mut(place)?.pass.get(name)
    }

    fn pass_mut(&mut self, place: PassPlace) -> Option<&mut LayerPass> {
        let Some(effect) = place.effect else { return self.parts.first_mut().map(|part| &mut part.pass) };
        let passes = self.effects.get_mut(effect)?.as_mut()?.steps.iter_mut().filter_map(|step| match step {
            Step::Draw { pass, .. } => Some(&mut **pass),
            _ => None,
        });
        passes.into_iter().nth(place.pass)
    }

    /// Changes the rectangle, and the picture together with it if that has no size of its own.
    fn set_rectangle(&mut self, gpu: &Gpu, rectangle: [f32; 2], scale: f32) -> Result<()> {
        self.rectangle = rectangle;
        self.fresh = true;
        self.kept = None;
        if rectangle.iter().any(|&side| side <= 0.0) {
            return Ok(());
        }
        self.mesh = Mesh::rectangle(gpu, rectangle, [1.0; 2])?;
        self.fit = fit(rectangle);
        if self.follows {
            self.nominal = rectangle;
            self.size = rectangle.map(|side| (side * scale).round().clamp(1.0, 16384.0) as u32);
            self.effects.iter_mut().flatten().for_each(|chain| chain.resize(self.nominal, self.size));
        }
        Ok(())
    }

    /// Follows the size that a script gave to a picture.
    fn resize(&mut self, gpu: &Gpu, size: [f32; 2]) -> Result<()> {
        if self.rectangle == size || self.kind == Base::Screen || self.written.is_some() {
            return Ok(());
        }
        let scale = if self.nominal[0] > 0.0 { self.size[0] as f32 / self.nominal[0] } else { 1.0 };
        self.set_rectangle(gpu, size, scale)?;
        if size.iter().all(|&side| side > 0.0) {
            self.parts[0].mesh = Some(Mesh::rectangle(gpu, size, self.end)?);
        }
        Ok(())
    }

    /// Whether there is nothing to draw because the layer has no size, or only shows what is there already.
    fn is_empty(&self) -> bool {
        self.rectangle.iter().any(|&side| side <= 0.0)
            || (self.is_window && self.plan.active.is_empty())
            || self.parts.iter().all(|part| part.mesh.is_none())
    }

    /// Works out what the layer looks like in this frame. Says whether that differs from the frame before.
    /// `behind` tells whether anything changed in what is behind the layer.
    pub fn prepare(
        &mut self,
        scope: &Scope,
        object: &Object,
        look: &Look,
        placement: Placement,
        behind: bool,
    ) -> Result<bool> {
        self.resize(&scope.painter.gpu, look.size)?;
        // A layer for the whole screen is always there, whatever the scene says about its place.
        let placement = match self.kind {
            Base::Screen => Placement { model: Matrix::IDENTITY, view_projection: self.fit },
            _ => placement,
        };
        let [red, green, blue] = look.color;
        let mut drawn = Drawn {
            layer_model: placement.model,
            layer_view_projection: placement.view_projection,
            layer_size: self.rectangle,
            color: [red, green, blue, look.alpha],
            // Without colors that are brighter than white, Wallpaper Engine does not look at this.
            brightness: if scope.hdr { look.brightness } else { 1.0 },
            ..Drawn::default()
        };
        let mut turned = false;
        if let Some((texture, shown)) = &mut self.sprite {
            let frame = object.playback.as_ref().map_or(0, |playback| playback.frame());
            turned = std::mem::replace(shown, frame) != frame;
            (drawn.rotation, drawn.translation) = texture.place(*shown);
        }

        let effects = object.effects();
        let on =
            |index: &usize| self.effects[*index].is_some() && effects.get(*index).is_some_and(|effect| effect.visible);
        let active: Vec<_> = (0..self.effects.len()).filter(on).collect();
        let finish = self.finish.is_some();
        let untouched = drawn.color == [1.0; 4] && drawn.brightness == 1.0;
        let skip_base = self.is_copy && untouched && !(active.is_empty() && !finish);
        // Effects can make something of a transparent picture, so this is only sure without any of them.
        let transparent = look.alpha <= 0.0
            && active.is_empty()
            && self.kind == Base::Own
            && (self.manner.blending != Blending::Normal || self.blend_mode != 0);
        let hidden = transparent || is_outside(self.rectangle, &(placement.model * placement.view_projection));
        let plan = Plan { active, skip_base, finish, hidden };
        let mut changed = std::mem::take(&mut self.fresh);
        changed |= self.texture().is_some_and(|texture| texture.is_fresh());
        let was_hidden = self.plan.hidden;
        if plan != self.plan {
            self.plan = plan;
            changed = true;
        }
        if changed {
            self.kept = None;
        }
        self.steady = 0;
        if hidden && !self.wanted {
            // It does not matter what happens until the layer comes back.
            self.fresh = true;
            return Ok(!was_hidden);
        }
        if self.is_empty() {
            return Ok(changed);
        }

        let direct = self.plan.active.is_empty() && !self.plan.finish;
        if !self.plan.skip_base {
            (drawn.model, drawn.view_projection) = match self.kind {
                Base::Behind => (placement.model, placement.view_projection),
                Base::Screen => (Matrix::IDENTITY, Matrix::IDENTITY),
                Base::Own if direct => (placement.model, placement.view_projection),
                Base::Own => (Matrix::IDENTITY, self.fit),
            };
            if let Some(written) = &self.written {
                drawn.render_vars = written.render_vars();
            }
            let news = News { previous: false, behind, buffers: &[], nominal: self.nominal };
            for (number, part) in self.parts.iter_mut().enumerate().filter(|(_, part)| part.mesh.is_some()) {
                // The parts of a text lie on top of each other, also in a picture that starts empty.
                part.pass.pass.manner.blending = match (direct, number) {
                    (true, _) => self.manner.blending,
                    (false, BACKGROUND) => Blending::Normal,
                    (false, _) => Blending::Translucent,
                };
                let color = (drawn.color, drawn.brightness);
                if let Some(written) = self.written.as_ref().filter(|_| number == BACKGROUND) {
                    let [red, green, blue] = written.writing.background_color;
                    drawn.color = [red, green, blue, look.alpha];
                    drawn.brightness = if scope.hdr { written.writing.background_brightness } else { 1.0 };
                }
                changed |= part.pass.prepare(scope, &mut drawn, &news);
                (drawn.color, drawn.brightness) = color;
            }
            changed |= turned;
        }
        if !changed {
            self.steady = 1;
        }

        let scene = (placement, self.manner);
        for (number, &index) in self.plan.active.iter().enumerate() {
            let last = number + 1 == self.plan.active.len() && !self.plan.finish;
            let target = Target {
                size: self.size,
                nominal: self.nominal,
                mesh: &self.mesh,
                fit: self.fit,
                scene: last.then_some(scene),
            };
            if let Some(chain) = &mut self.effects[index] {
                changed = chain.prepare(scope, &mut drawn, &target, changed, behind);
            }
            if !changed && self.steady == number + 1 {
                self.steady += 1;
            }
        }
        if let Some(shared) = scope.pictures.borrow_mut().get_mut(&self.id) {
            (shared.changed, shared.nominal) = (changed, self.nominal);
        }

        if let Some(finish) = &mut self.finish {
            (drawn.model, drawn.view_projection) = (placement.model, placement.view_projection);
            (drawn.color, drawn.brightness) = ([1.0; 4], 1.0);
            // Such a mode reads the color behind the layer itself, and gives the final one.
            finish.pass.manner = self.manner;
            if self.blend_mode != 0 {
                finish.pass.manner.blending = Blending::Normal;
            }
            let news = News { previous: changed, behind, buffers: &[], nominal: self.nominal };
            changed |= finish.prepare(scope, &mut drawn, &news);
        }
        Ok(changed)
    }

    /// Draws the first picture, either to the scene or to a picture of its own.
    fn draw_parts(&mut self, scope: &Scope, canvas: &mut Canvas, target: Option<&Lent>) -> Result<()> {
        let image = self.sprite.as_ref().and_then(|(texture, shown)| texture.frames.get(*shown));
        let given = Given { image: image.map_or(0, |frame| frame.image), ..Given::default() };
        if let Some(surface) = target.filter(|_| self.written.is_some()) {
            unsafe { scope.painter.gpu.context.ClearRenderTargetView(&surface.target, &[0.0; 4]) };
        }
        for part in &mut self.parts {
            if let Some(mesh) = &part.mesh {
                part.pass.draw(scope, canvas, target, given, mesh)?;
            }
        }
        Ok(())
    }

    /// Goes through all steps, except for those whose result has been kept. If nothing else comes after them, the last
    /// one draws to the scene, and there is no picture.
    fn make(&mut self, scope: &Scope, canvas: &mut Canvas) -> Result<Current> {
        if self.plan.active.is_empty() && !self.plan.finish {
            self.draw_parts(scope, canvas, None)?;
            return Ok(Current::Nothing);
        }
        let mut current = Current::Nothing;
        let mut done = 0;
        if let Some((steps, picture)) = self.kept.take()
            && steps <= self.steady
        {
            current = Current::Picture(picture.clone());
            done = steps;
            self.kept = Some((steps, picture));
        }
        if done == 0 {
            let texture = self.parts[0].pass.inputs.first().and_then(Option::as_ref);
            match texture {
                Some(Input::Texture(texture)) if self.plan.skip_base => current = Current::Texture(texture.clone()),
                _ => {
                    let surface = scope.pool.take(self.size, scope.format, false)?;
                    self.draw_parts(scope, canvas, Some(&surface))?;
                    current = Current::Picture(surface);
                }
            }
            done = 1;
        }
        for number in done - 1..self.plan.active.len() {
            let last = number + 1 == self.plan.active.len() && !self.plan.finish;
            let target = Target {
                size: self.size,
                nominal: self.nominal,
                mesh: &self.mesh,
                fit: self.fit,
                // How it is drawn there has been decided before.
                scene: last.then_some((Placement { model: self.fit, view_projection: self.fit }, self.manner)),
            };
            if let Some(chain) = &mut self.effects[self.plan.active[number]] {
                chain.draw(scope, canvas, &target, &mut current)?;
            }
            let steps = number + 2;
            if steps == self.steady
                && !last
                && let Current::Picture(picture) = &current
            {
                self.kept = Some((steps, picture.clone()));
            }
        }
        Ok(current)
    }

    /// Makes the picture for other layers, which may need it before it is the turn of this one.
    pub fn share(&mut self, scope: &Scope, canvas: &mut Canvas) -> Result<()> {
        if self.is_empty() {
            return Ok(());
        }
        let mut current = self.make(scope, canvas)?;
        // The texture itself would do, but others expect a picture.
        if let Current::Texture(_) = &current {
            let surface = scope.pool.take(self.size, scope.format, false)?;
            self.draw_parts(scope, canvas, Some(&surface))?;
            current = Current::Picture(surface);
        }
        if let Current::Picture(picture) = &current
            && let Some(shared) = scope.pictures.borrow_mut().get_mut(&self.id)
        {
            shared.picture = Some(picture.clone());
        }
        self.ready = Some(current);
        Ok(())
    }

    /// Draws the layer to the scene.
    pub fn draw(&mut self, scope: &Scope, canvas: &mut Canvas) -> Result<()> {
        let ready = self.ready.take();
        if self.is_empty() || self.plan.hidden {
            return Ok(());
        }
        let current = match ready {
            Some(current) => current,
            None => self.make(scope, canvas)?,
        };
        if let Some(finish) = &mut self.finish {
            let previous = current.bound();
            let given = Given { previous: previous.as_ref(), ..Given::default() };
            finish.draw(scope, canvas, None, given, &self.mesh)?;
        }
        Ok(())
    }

    /// The texture of the scene that the first picture is made from.
    pub fn texture(&self) -> Option<&Arc<Texture>> {
        match self.parts.first()?.pass.inputs.first()? {
            Some(Input::Texture(texture)) => Some(texture),
            _ => None,
        }
    }

    /// Whether the layer has to be loaded again because another picture was chosen for it.
    pub fn is_outdated(&self, choices: &Choices) -> bool {
        self.choice.as_ref().is_some_and(|name| choices.has_changed(name))
    }

    pub fn nominal(&self) -> [f32; 2] {
        self.nominal
    }

    /// Whether drawing the layer needs a copy of what is behind it.
    pub fn reads_screen(&self) -> bool {
        self.finish.as_ref().is_some_and(LayerPass::reads_screen)
    }
}

impl Written {
    /// What the font shader wants to know about outlines, shadows and soft edges.
    fn render_vars(&self) -> [[f32; 4]; 5] {
        let writing = &self.writing;
        let pixels = |distance: f32| distance * self.scale;
        let [red, green, blue] = writing.outline_color;
        let shadow = writing.shadow_color;
        let range = 2.0 * self.margin as f32;
        [
            [range, pixels(writing.outline_width), pixels(writing.blur_radius), pixels(writing.shadow_radius)],
            [red, green, blue, pixels(writing.shadow_offset[0])],
            [shadow[0], shadow[1], shadow[2], pixels(writing.shadow_offset[1])],
            [writing.shadow_opacity, 0.0, 0.0, 0.0],
            [0.0; 4],
        ]
    }
}

/// The switches of the font shader.
fn styles(writing: &Writing) -> [(&'static str, i32); 3] {
    let on = |wanted: bool| i32::from(writing.styled && wanted);
    [
        ("OUTLINE_ENABLED", on(writing.outline)),
        ("BLUR_ENABLED", on(writing.blur)),
        ("DROP_SHADOW_ENABLED", on(writing.shadow)),
    ]
}

/// How much larger a matrix makes things in each direction.
fn stretch(matrix: &Matrix) -> [f32; 2] {
    [0, 1].map(|row| matrix.0[row][..3].iter().map(|part| part * part).sum::<f32>().sqrt())
}

/// Whether all of a rectangle is beyond the same edge of the screen.
fn is_outside([width, height]: [f32; 2], matrix: &Matrix) -> bool {
    let corners = [[-0.5, -0.5], [-0.5, 0.5], [0.5, -0.5], [0.5, 0.5]].map(|[x, y]| {
        let (x, y) = (x * width, y * height);
        let part = |column: usize| x * matrix.0[0][column] + y * matrix.0[1][column] + matrix.0[3][column];
        [part(0), part(1), part(3)]
    });
    [0, 1].into_iter().any(|axis| {
        corners.iter().all(|corner| corner[axis] >= corner[2])
            || corners.iter().all(|corner| corner[axis] <= -corner[2])
    })
}

/// The matrix that fits a rectangle around the middle into a picture.
fn fit([width, height]: [f32; 2]) -> Matrix {
    let (x, y) = (width.max(1e-3) / 2.0, height.max(1e-3) / 2.0);
    Matrix::orthographic(-x, x, -y, y, -1000.0, 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_what_is_outside() {
        let screen = Matrix::orthographic(0.0, 100.0, 0.0, 50.0, -10.0, 10.0);
        let outside = |x: f32, y: f32| is_outside([20.0, 10.0], &(Matrix::moved([x, y, 0.0]) * screen));
        assert!(!outside(50.0, 25.0) && !outside(-9.0, 25.0) && !outside(50.0, 54.0));
        assert!(outside(-10.0, 25.0) && outside(111.0, 25.0) && outside(50.0, 55.0) && outside(50.0, -6.0));
    }
}
