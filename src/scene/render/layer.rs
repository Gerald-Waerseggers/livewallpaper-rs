//! Pictures and texts with their effects.
//!
//! The material of a layer makes its first picture. Each effect then turns that into another one, which takes one or
//! more passes, and the last pass of all draws to the scene instead. Passes that get the same values and textures as
//! in the frame before would make the same picture again, so the picture after them is kept as long as that is true.

use super::canvas::Canvas;
use super::engine::{Drawn, Frame};
use super::pass::{Bound, Mesh, Painter, Pass};
use super::pipeline::Library;
use super::pool::{Lent, Pool};
use super::texture::{Texture, Textures};
use crate::Result;
use crate::gpu::Gpu;
use crate::scene::files::Files;
use crate::scene::material::{Blending, Effect, EffectPass, Material, Model, UserTexture};
use crate::scene::math::Matrix;
use crate::scene::media;
use crate::scene::object::{self, Look, Object};
use crate::scene::shader::program::Combos;
use crate::scene::value::Value;
use crate::scene::world::{PassPlace, Place, World};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

/// What is needed to get things ready for drawing.
pub struct Loader<'a> {
    pub painter: &'a Painter,
    pub files: &'a Files,
    pub library: &'a Library,
    pub textures: &'a Textures<'a>,
    /// The switches that are the same for everything in the scene.
    pub combos: &'a Combos,
    /// The size of the output in pixels.
    pub screen: [f32; 2],
    /// The number of pixels for one unit of the scene.
    pub scale: f32,
}

/// What is the same for all layers in one frame.
pub struct Scope<'a> {
    pub painter: &'a Painter,
    pub pool: &'a Pool,
    pub frame: &'a Frame,
    /// The format of the scene, which all pictures have that do not ask for another one.
    pub format: DXGI_FORMAT,
    /// The finished pictures of layers that other layers use, by the number of the layer.
    pub pictures: &'a RefCell<HashMap<i64, Shared>>,
    pub choices: &'a Choices,
}

pub struct Shared {
    pub picture: Option<Rc<Lent>>,
    pub nominal: [f32; 2],
    pub changed: bool,
}

/// The textures that the user or the music chose.
#[derive(Default)]
pub struct Choices(pub Vec<Choice>);

pub struct Choice {
    pub name: UserTexture,
    pub texture: Option<Arc<Texture>>,
    pub changed: bool,
}

impl Choices {
    pub fn get(&self, name: &UserTexture) -> Option<&Choice> {
        self.0.iter().find(|choice| choice.name == *name)
    }
}

/// Where a layer is, and how the scene is seen.
#[derive(Clone, Copy, Debug)]
pub struct Placement {
    pub model: Matrix,
    pub view_projection: Matrix,
}

/// Where the texture of a pass comes from.
#[derive(Clone)]
pub enum Input {
    /// The picture of the layer so far.
    Previous,
    /// A picture of the same effect.
    Buffer(usize),
    Texture(Arc<Texture>),
    /// Chosen by the user or the music. The texture is for the time until then.
    User(UserTexture, Option<Arc<Texture>>),
    /// The finished picture of another layer.
    Layer(i64),
    /// What the scene shows so far.
    Screen {
        mipmapped: bool,
    },
}

pub struct LayerPass {
    pub pass: Pass,
    pub inputs: Vec<Option<Input>>,
}

/// The layer that a pass is for.
struct Owner<'a> {
    object: usize,
    id: i64,
    place: PassPlace,
    buffers: &'a [Slot],
}

impl Loader<'_> {
    /// Finds the texture or picture with a name that a material uses.
    fn find(&self, name: &str, owner: &Owner) -> Option<Input> {
        if name == "previous" {
            return Some(Input::Previous);
        }
        let is = |slot: &Slot| slot.name == name;
        // Scenes add the numbers of the layer and of the effect to the names of such pictures.
        let begins = |slot: &Slot| name.strip_prefix(&slot.name).is_some_and(|rest| rest.starts_with('_'));
        let buffer = owner.buffers.iter().position(is).or_else(|| owner.buffers.iter().position(begins));
        if let Some(index) = buffer {
            return Some(Input::Buffer(index));
        }
        let layer =
            ["_rt_imageLayerComposite_", "_rt_imageLayerAlbedo_"].iter().find_map(|start| name.strip_prefix(start));
        if let Some(id) = layer {
            let id = id.split('_').next()?.parse().ok()?;
            return Some(if id == owner.id { Input::Previous } else { Input::Layer(id) });
        }
        match name {
            "_rt_FullFrameBuffer" => Some(Input::Screen { mipmapped: false }),
            "_rt_MipMappedFrameBuffer" => Some(Input::Screen { mipmapped: true }),
            _ if name.starts_with("_rt_") || name.starts_with("_alias_") => None,
            _ => self.textures.get(name).map(Input::Texture),
        }
    }

    /// Gets a material ready. `bind` has the pictures that an effect gives to it.
    fn pass(
        &self,
        world: &mut World,
        material: &Material,
        owner: &Owner,
        bind: &[(usize, String)],
        combos: &[(&str, i32)],
    ) -> Result<LayerPass> {
        let program = self.library.program(self.files, &material.shader)?;
        let mut inputs: Vec<Option<Input>> = vec![None; 16];
        for (slot, name) in material.textures.iter().enumerate() {
            inputs[slot] = name.as_ref().and_then(|name| self.find(name, owner));
        }
        for (slot, name) in material.user_textures.iter().enumerate() {
            if let Some(name) = name {
                let fallback = match inputs[slot].take() {
                    Some(Input::Texture(texture)) => Some(texture),
                    _ => None,
                };
                inputs[slot] = Some(Input::User(name.clone(), fallback));
            }
        }
        for (slot, name) in bind.iter().filter(|(slot, _)| *slot < 16) {
            // What the scene itself says is more important, as far as there is something in it.
            if inputs[*slot].is_none() {
                inputs[*slot] = self.find(name, owner);
            }
        }
        if inputs[0].is_none() && owner.place.effect.is_some() {
            inputs[0] = Some(Input::Previous);
        }
        let mut all = self.combos.clone();
        all.extend(program.choose(&material.combos, |slot| inputs.get(slot).is_some_and(Option::is_some)));
        all.extend(combos.iter().map(|&(name, value)| (name.to_owned(), value)));
        for sampler in &program.samplers {
            if let Some(slot) = inputs.get_mut(sampler.slot)
                && slot.is_none()
                && let Some(name) = &sampler.default
            {
                *slot = self.find(name, owner);
            }
            if sampler.wants_format
                && let Some(Some(Input::Texture(texture))) = inputs.get(sampler.slot)
            {
                all.insert(format!("TEX{}FORMAT", sampler.slot), texture.format as i32);
            }
        }
        let pipeline = self.library.pipeline(self.files, &program, all)?;
        inputs.truncate(pipeline.slots);
        let mut pass = Pass::new(pipeline);
        pass.blending = material.blending;
        pass.cull = false;
        pass.depth_test = material.depth_test;
        pass.depth_write = material.depth_write;
        pass.color_write = material.color_write;
        for (name, setting) in &material.constants {
            let place = Place::Constant { object: owner.object, pass: owner.place, name: name.clone() };
            // Values that can change have been found before.
            let value = world.get(&place).unwrap_or_else(|| world.settle(place, setting.clone()));
            if !value.is_none() {
                pass.set(name, &value);
            }
        }
        Ok(LayerPass { pass, inputs })
    }
}

/// The pictures that are there before a pass.
#[derive(Clone, Copy, Default)]
struct Given<'a> {
    previous: Option<&'a Bound>,
    buffers: &'a [Slot],
    /// The number of the picture in an animated texture.
    image: usize,
}

/// What changed in this frame, as far as a pass can see it.
struct News<'a> {
    previous: bool,
    behind: bool,
    buffers: &'a [Slot],
    nominal: [f32; 2],
}

impl LayerPass {
    /// Works out the values of the pass. Says whether it would draw something else than the last time.
    fn prepare(&mut self, scope: &Scope, drawn: &mut Drawn, news: &News) -> bool {
        let mut changed = false;
        let whole = |[width, height]: [f32; 2]| [width, height, width, height];
        for (slot, input) in self.inputs.iter().enumerate() {
            let (resolution, mips, new) = match input {
                None => continue,
                Some(Input::Previous) => (whole(news.nominal), 1, news.previous),
                Some(Input::Buffer(index)) => {
                    let buffer = &news.buffers[*index];
                    (whole(buffer.nominal), 1, buffer.changed)
                }
                Some(Input::Texture(texture)) => (texture.resolution, texture.mips, false),
                Some(Input::User(name, fallback)) => {
                    let choice = scope.choices.get(name);
                    let texture = choice.and_then(|choice| choice.texture.as_ref()).or(fallback.as_ref());
                    let new = choice.is_some_and(|choice| choice.changed);
                    texture.map_or(([1.0; 4], 1, new), |texture| (texture.resolution, texture.mips, new))
                }
                Some(Input::Layer(id)) => {
                    let pictures = scope.pictures.borrow();
                    pictures.get(id).map_or(([1.0; 4], 1, false), |other| (whole(other.nominal), 1, other.changed))
                }
                Some(Input::Screen { mipmapped }) => {
                    let [width, height] = scope.frame.screen;
                    let mips = if *mipmapped { width.max(height).log2() as usize + 1 } else { 1 };
                    (whole([width, height]), mips, news.behind)
                }
            };
            drawn.resolutions[slot] = resolution;
            drawn.mips[slot] = mips as f32;
            changed |= new;
        }
        changed | self.pass.prepare(scope.frame, drawn)
    }

    /// Whether the pass needs the picture that is behind the layer.
    fn reads_screen(&self) -> bool {
        self.inputs.iter().flatten().any(|input| matches!(input, Input::Screen { .. }))
    }

    fn draw(
        &mut self,
        scope: &Scope,
        canvas: &mut Canvas,
        target: Option<&Lent>,
        given: Given,
        mesh: &Mesh,
    ) -> Result<()> {
        let Given { previous, buffers, image } = given;
        let mut bound = [const { None::<Bound> }; 16];
        for (slot, input) in self.inputs.iter().enumerate() {
            bound[slot] = match input {
                None => None,
                Some(Input::Previous) => previous.cloned(),
                Some(Input::Buffer(index)) => buffers[*index].bound(),
                Some(Input::Texture(texture)) => Bound::texture(texture, if slot == 0 { image } else { 0 }),
                Some(Input::User(name, fallback)) => {
                    let choice = scope.choices.get(name).and_then(|choice| choice.texture.as_ref());
                    choice.or(fallback.as_ref()).and_then(|texture| Bound::texture(texture, 0))
                }
                Some(Input::Layer(id)) => {
                    let pictures = scope.pictures.borrow();
                    pictures.get(id).and_then(|other| other.picture.as_ref()).map(|picture| Bound::surface(picture))
                }
                Some(Input::Screen { mipmapped }) => Some(canvas.behind(scope, *mipmapped, target.is_none())?),
            };
        }
        match target {
            Some(surface) => scope.painter.draw_to(surface, None),
            None => canvas.begin(scope.painter),
        }
        self.pass.draw(scope.painter, &bound, mesh)
    }
}

/// A picture of an effect.
struct Slot {
    name: String,
    size: [u32; 2],
    /// The size that shaders are told, which differs when the layer is drawn with more pixels than it has units.
    nominal: [f32; 2],
    format: Option<DXGI_FORMAT>,
    repeat: bool,
    /// Whether the effect needs the picture again in the next frame.
    lasting: bool,
    surface: Option<Rc<Lent>>,
    changed: bool,
}

impl Slot {
    fn bound(&self) -> Option<Bound> {
        let surface = self.surface.as_ref()?;
        Some(Bound { clamped: !self.repeat, ..Bound::surface(surface) })
    }

    /// The surface to draw to. A lasting one starts empty.
    fn surface(&mut self, scope: &Scope) -> Result<Rc<Lent>> {
        if let Some(surface) = self.surface.as_ref().filter(|_| self.lasting) {
            return Ok(surface.clone());
        }
        let surface = scope.pool.take(self.size, self.format.unwrap_or(scope.format), false)?;
        if self.lasting {
            unsafe { scope.painter.gpu.context.ClearRenderTargetView(&surface.target, &[0.0; 4]) };
        }
        self.surface = Some(surface.clone());
        Ok(surface)
    }
}

enum Step {
    /// Draws to a picture of the effect, or makes the new picture of the layer.
    Draw {
        pass: Box<LayerPass>,
        target: Option<usize>,
    },
    Copy {
        source: usize,
        target: usize,
    },
    Swap {
        source: usize,
        target: usize,
    },
}

/// One effect of a layer.
struct Chain {
    steps: Vec<Step>,
    buffers: Vec<Slot>,
    /// Whether it goes on from its own pictures of the frame before, so that it never comes to a rest.
    feedback: bool,
    /// The step that makes the final picture, if nothing after it needs that picture. It can draw to the scene.
    ending: Option<usize>,
}

/// How a pass is drawn that makes the new picture of a layer.
struct Target<'a> {
    /// The size of the picture.
    size: [u32; 2],
    nominal: [f32; 2],
    /// The rectangle of the layer.
    mesh: &'a Mesh,
    /// The matrix that fits the rectangle into the picture.
    fit: Matrix,
    /// Where the rectangle is in the scene, for the pass that draws it there.
    scene: Option<(Placement, Blending)>,
}

impl Chain {
    fn load(
        loader: &Loader,
        world: &mut World,
        object: usize,
        index: usize,
        nominal: [f32; 2],
        size: [u32; 2],
    ) -> Result<Self> {
        let (id, description) = {
            let object = &world.objects[object];
            (object.id, object.effects()[index].clone())
        };
        let effect = Effect::load(loader.files, &description.file)?;
        // The scene has one entry for each pass with a material. The commands in between do not count.
        let mut materials = Vec::new();
        for pass in &effect.passes {
            if let EffectPass::Draw { material, .. } = pass {
                let mut material = Material::load(loader.files, material)?;
                if let Some(changes) = description.passes.get(materials.len()) {
                    material.change(changes);
                }
                materials.push(material);
            }
        }
        // Conditions are about the switches of the whole effect.
        let mut switches = Combos::new();
        for material in &materials {
            let program = loader.library.program(loader.files, &material.shader)?;
            switches.extend(program.combos.iter().cloned());
        }
        materials.iter().for_each(|material| switches.extend(material.combos.clone()));

        let scale = [size[0] as f32 / nominal[0], size[1] as f32 / nominal[1]];
        let buffers = effect.buffers.iter().filter(|buffer| buffer.conditions.allow(&switches)).map(|buffer| {
            let nominal = buffer.size.of(nominal);
            Slot {
                name: buffer.name.clone(),
                size: [
                    (nominal[0] * scale[0]).round().max(1.0) as u32,
                    (nominal[1] * scale[1]).round().max(1.0) as u32,
                ],
                nominal,
                format: buffer.format,
                repeat: buffer.repeat,
                lasting: false,
                surface: None,
                changed: false,
            }
        });
        let mut buffers: Vec<Slot> = buffers.collect();

        let named = |name: &str| buffers.iter().position(|slot| slot.name == name);
        let mut steps = Vec::new();
        let mut materials = materials.iter().enumerate();
        for pass in &effect.passes {
            match pass {
                EffectPass::Draw { target, bind, conditions, .. } => {
                    let Some((number, material)) = materials.next() else { break };
                    if !conditions.allow(&switches) {
                        continue;
                    }
                    let bind = bind.iter().filter(|bind| bind.conditions.allow(&switches));
                    let bind: Vec<_> = bind.map(|bind| (bind.slot, bind.name.clone())).collect();
                    let place = PassPlace { effect: Some(index), pass: number };
                    let owner = Owner { object, id, place, buffers: &buffers };
                    let pass = Box::new(loader.pass(world, material, &owner, &bind, &[])?);
                    let target = match target {
                        Some(name) => Some(named(name).ok_or_else(|| format!("there is no picture {name}"))?),
                        None => None,
                    };
                    steps.push(Step::Draw { pass, target });
                }
                EffectPass::Copy { source, target } | EffectPass::Swap { source, target } => {
                    let Some((source, target)) = named(source).zip(named(target)) else { continue };
                    steps.push(match pass {
                        EffectPass::Copy { .. } => Step::Copy { source, target },
                        _ => Step::Swap { source, target },
                    });
                }
            }
        }

        // A picture that is read before it has been drawn is still the one of the frame before.
        let mut written = vec![false; buffers.len()];
        let mut lasting = vec![false; buffers.len()];
        for step in &steps {
            match step {
                Step::Draw { pass, target } => {
                    for input in pass.inputs.iter().flatten() {
                        if let Input::Buffer(index) = input {
                            lasting[*index] |= !written[*index];
                        }
                    }
                    if let Some(target) = target {
                        written[*target] = true;
                    }
                }
                Step::Copy { source, target } => {
                    lasting[*source] |= !written[*source];
                    written[*target] = true;
                }
                // Both pictures go on with the contents of the other one.
                Step::Swap { source, target } => (lasting[*source], lasting[*target]) = (true, true),
            }
        }
        let feedback = lasting.contains(&true);
        buffers.iter_mut().zip(lasting).for_each(|(buffer, lasting)| buffer.lasting = lasting);

        let looks_back = |step: &Step| match step {
            Step::Draw { pass, .. } => pass.inputs.iter().flatten().any(|input| matches!(input, Input::Previous)),
            _ => false,
        };
        let ending = steps.iter().rposition(|step| matches!(step, Step::Draw { target: None, .. }));
        let ending = ending.filter(|&index| !steps[index + 1..].iter().any(looks_back));
        Ok(Self { steps, buffers, feedback, ending })
    }

    fn prepare(&mut self, scope: &Scope, drawn: &mut Drawn, target: &Target, mut changed: bool, behind: bool) -> bool {
        for (index, step) in self.steps.iter_mut().enumerate() {
            match step {
                Step::Draw { pass, target: buffer } => {
                    let scene = target.scene.filter(|_| Some(index) == self.ending);
                    (drawn.model, drawn.view_projection) = match (scene, &buffer) {
                        (Some((placement, _)), _) => (placement.model, placement.view_projection),
                        (None, Some(_)) => (Matrix::IDENTITY, Matrix::IDENTITY),
                        (None, None) => (Matrix::IDENTITY, target.fit),
                    };
                    pass.pass.blending = scene.map_or(Blending::Normal, |(_, blending)| blending);
                    let news = News { previous: changed, behind, buffers: &self.buffers, nominal: target.nominal };
                    let new = pass.prepare(scope, drawn, &news);
                    match buffer {
                        Some(buffer) => self.buffers[*buffer].changed = new,
                        None => changed = new,
                    }
                }
                Step::Copy { source, target } => self.buffers[*target].changed = self.buffers[*source].changed,
                Step::Swap { source, target } => {
                    (self.buffers[*source].changed, self.buffers[*target].changed) = (true, true);
                }
            }
        }
        changed | self.feedback
    }

    /// Turns `current` into the next picture, or draws it to the scene.
    fn draw(&mut self, scope: &Scope, canvas: &mut Canvas, target: &Target, current: &mut Current) -> Result<()> {
        for (index, step) in self.steps.iter_mut().enumerate() {
            match step {
                Step::Draw { pass, target: Some(buffer) } => {
                    let surface = self.buffers[*buffer].surface(scope)?;
                    let previous = current.bound();
                    let given = Given { previous: previous.as_ref(), buffers: &self.buffers, image: 0 };
                    pass.draw(scope, canvas, Some(&surface), given, &scope.painter.everything)?;
                }
                Step::Draw { pass, target: None } => {
                    let previous = current.bound();
                    let given = Given { previous: previous.as_ref(), buffers: &self.buffers, image: 0 };
                    if target.scene.is_some() && Some(index) == self.ending {
                        pass.draw(scope, canvas, None, given, target.mesh)?;
                    } else {
                        let surface = scope.pool.take(target.size, scope.format, false)?;
                        pass.draw(scope, canvas, Some(&surface), given, target.mesh)?;
                        *current = Current::Picture(surface);
                    }
                }
                Step::Copy { source, target } => {
                    let from = self.buffers[*source].surface(scope)?;
                    let to = self.buffers[*target].surface(scope)?;
                    unsafe { scope.painter.gpu.context.CopyResource(&to.texture, &from.texture) };
                }
                Step::Swap { source, target } => {
                    let from = self.buffers[*source].surface.take();
                    let to = std::mem::replace(&mut self.buffers[*target].surface, from);
                    self.buffers[*source].surface = to;
                }
            }
        }
        for buffer in self.buffers.iter_mut().filter(|buffer| !buffer.lasting) {
            buffer.surface = None;
        }
        Ok(())
    }
}

/// The picture of a layer while it goes through the effects.
enum Current {
    Nothing,
    /// The texture of the layer as it is in the file.
    Texture(Arc<Texture>),
    Picture(Rc<Lent>),
}

impl Current {
    fn bound(&self) -> Option<Bound> {
        match self {
            Self::Nothing => None,
            Self::Texture(texture) => Some(Bound { unfiltered: false, clamped: true, ..Bound::texture(texture, 0)? }),
            Self::Picture(picture) => Some(Bound::surface(picture)),
        }
    }
}

/// How the first picture of a layer comes about.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Base {
    /// From a texture or a color.
    Own,
    /// From what is behind the rectangle of the layer.
    Behind,
    /// From the whole screen.
    Screen,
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
}

pub struct Layer {
    pub id: i64,
    base: LayerPass,
    kind: Base,
    /// Whether the material shows its texture without changing anything about it.
    is_copy: bool,
    effects: Vec<Option<Chain>>,
    finish: Option<LayerPass>,
    /// The number of the mode with which the layer changes the colors behind it.
    pub blend_mode: i32,
    /// How the layer is put on top of the scene.
    blending: Blending,
    size: [u32; 2],
    nominal: [f32; 2],
    /// The size of the rectangle, for which the two meshes are.
    rectangle: [f32; 2],
    mesh: Mesh,
    /// The same, for a texture with a border that does not belong to the picture.
    padded: Mesh,
    end: [f32; 2],
    /// An animated texture, and the frame of it that is shown.
    sprite: Option<(Arc<Texture>, usize)>,
    plan: Plan,
    /// The number of steps at the beginning that make the same picture as before. The first picture is one of them.
    steady: usize,
    /// A picture that was kept, and after how many steps.
    kept: Option<(usize, Rc<Lent>)>,
    /// Whether other layers use the picture of this one.
    pub wanted: bool,
    fit: Matrix,
}

impl Layer {
    pub fn load(loader: &Loader, world: &mut World, object: usize, wanted: bool) -> Result<(Self, Vec<String>)> {
        let id = world.objects[object].id;
        let object::Kind::Image(image) = &world.objects[object].kind else {
            return Err("this object is not a picture".to_owned());
        };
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

        let picture = texture.as_ref().map(|texture| match texture.frame_size {
            Some(size) => size,
            None => [texture.resolution[2], texture.resolution[3]],
        });
        let mut rectangle = image.look.size;
        let area = world.size.unwrap_or(loader.screen);
        if kind == Base::Screen {
            rectangle = loader.screen;
        } else if model.project {
            rectangle = area;
        } else if rectangle[0] < 0.0 || rectangle[1] < 0.0 {
            rectangle = model.size.or(picture).unwrap_or(area);
        }
        if let Some(look) = world.objects[object].look_mut() {
            look.size = rectangle;
        }

        // A texture sets the number of pixels itself. Everything else gets as many as the screen has.
        let (nominal, size) = match picture {
            Some(picture) => (picture, picture),
            None if kind == Base::Screen => (rectangle, rectangle),
            None => {
                let matrix = &world.objects[object].matrix;
                let stretch = |row: usize| matrix.0[row][..3].iter().map(|part| part * part).sum::<f32>().sqrt();
                let pixels = |axis: usize| rectangle[axis] * (stretch(axis) * loader.scale).clamp(0.25, 4.0);
                (rectangle, [pixels(0).min(loader.screen[0] * 2.0), pixels(1).min(loader.screen[1] * 2.0)])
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
        let base = loader.pass(world, &material, &owner, &[], &combos)?;
        let lit = |name: &str| {
            base.pass.pipeline.name.starts_with("genericimage") && material.combos.get(name).is_some_and(|&on| on != 0)
        };
        let is_copy = kind == Base::Own
            && texture.as_ref().is_some_and(|texture| {
                let [width, height, across, down] = texture.resolution;
                !animated && (width, height) == (across, down)
            })
            && material.shader.starts_with("genericimage")
            && !["LIGHTING", "REFLECTION", "MULTI"].into_iter().any(lit)
            && material.constants.is_empty();
        let end = match &texture {
            Some(texture) if !animated => {
                let [width, height, across, down] = texture.resolution;
                [across / width, down / height]
            }
            _ => [1.0, 1.0],
        };

        let mut problems = Vec::new();
        let mut effects = Vec::with_capacity(image.effects.len());
        for (index, effect) in image.effects.iter().enumerate() {
            let chain = Chain::load(loader, world, object, index, nominal, size);
            effects.push(chain.map_err(|error| problems.push(format!("effect {}: {error}", effect.file))).ok());
        }
        let blending = if kind == Base::Screen { Blending::Normal } else { material.blending };
        let gpu = &loader.painter.gpu;
        let mut layer = Self {
            id,
            base,
            kind,
            is_copy,
            effects,
            finish: None,
            blend_mode: 0,
            blending,
            size,
            nominal,
            rectangle,
            mesh: Mesh::rectangle(gpu, rectangle, [1.0; 2])?,
            padded: Mesh::rectangle(gpu, rectangle, end)?,
            end,
            sprite: texture.filter(|_| animated).map(|texture| (texture, 0)),
            plan: Plan::default(),
            steady: 0,
            kept: None,
            wanted,
            fit: fit(rectangle),
        };
        layer.set_blend_mode(loader, world, object, image.look.blend_mode)?;
        Ok((layer, problems))
    }

    /// Gets the pass ready that draws the finished picture, as far as one is needed.
    pub fn set_blend_mode(&mut self, loader: &Loader, world: &mut World, object: usize, mode: i32) -> Result<()> {
        self.blend_mode = mode;
        self.finish = None;
        let prepared = self.blending.preparation() >= 2 && !self.effects.is_empty();
        let ends = self.effects.iter().flatten().all(|chain| chain.ending.is_some());
        if mode == 0 && !self.wanted && !prepared && ends {
            return Ok(());
        }
        let material = Material::load(loader.files, "materials/util/effectpassthrough_4.json")?;
        let place = PassPlace { effect: Some(usize::MAX), pass: 0 };
        let owner = Owner { object, id: self.id, place, buffers: &[] };
        let preparation = self.blending.preparation();
        let combos: &[_] = if mode != 0 { &[("BLENDMODE", mode)] } else { &[("NATIVEBLENDPREP", preparation)] };
        self.finish = Some(loader.pass(world, &material, &owner, &[], combos)?);
        Ok(())
    }

    /// The layers whose pictures this one needs.
    pub fn needs(&self) -> impl Iterator<Item = i64> {
        let steps = self.effects.iter().flatten().flat_map(|chain| &chain.steps);
        let passes = steps.filter_map(|step| match step {
            Step::Draw { pass, .. } => Some(&**pass),
            _ => None,
        });
        passes.chain([&self.base]).flat_map(|pass| &pass.inputs).flatten().filter_map(|input| match input {
            Input::Layer(id) => Some(*id),
            _ => None,
        })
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
        let Some(effect) = place.effect else { return Some(&mut self.base) };
        let passes = self.effects.get_mut(effect)?.as_mut()?.steps.iter_mut().filter_map(|step| match step {
            Step::Draw { pass, .. } => Some(&mut **pass),
            _ => None,
        });
        passes.into_iter().nth(place.pass)
    }

    fn resize(&mut self, gpu: &Gpu, size: [f32; 2]) -> Result<()> {
        if self.rectangle == size || self.kind == Base::Screen {
            return Ok(());
        }
        self.rectangle = size;
        if !self.is_empty() {
            self.mesh = Mesh::rectangle(gpu, size, [1.0; 2])?;
            self.padded = Mesh::rectangle(gpu, size, self.end)?;
            self.fit = fit(size);
        }
        Ok(())
    }

    /// Whether there is nothing to draw because the layer has no size, or only shows what is there already.
    fn is_empty(&self) -> bool {
        self.rectangle.iter().any(|&side| side <= 0.0) || (self.kind != Base::Own && self.plan.active.is_empty())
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
        let effects = object.effects();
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
            brightness: look.brightness,
            ..Drawn::default()
        };
        let mut turned = false;
        if let Some((texture, shown)) = &mut self.sprite {
            let frame = object.playback.as_ref().map_or(0, |playback| playback.frame());
            turned = std::mem::replace(shown, frame) != frame;
            (drawn.rotation, drawn.translation) = texture.place(*shown);
        }

        let on =
            |index: &usize| self.effects[*index].is_some() && effects.get(*index).is_some_and(|effect| effect.visible);
        let active: Vec<_> = (0..self.effects.len()).filter(on).collect();
        let finish = self.finish.is_some();
        let untouched = drawn.color == [1.0; 4] && drawn.brightness == 1.0;
        let skip_base = self.is_copy && untouched && !(active.is_empty() && !finish);
        let plan = Plan { active, skip_base, finish };
        let mut changed = plan != self.plan;
        if changed {
            self.plan = plan;
            self.kept = None;
        }
        self.steady = 0;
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
            self.base.pass.blending = if direct { self.blending } else { Blending::Normal };
            let news = News { previous: false, behind, buffers: &[], nominal: self.nominal };
            changed |= self.base.prepare(scope, &mut drawn, &news) | turned;
        }
        if !changed {
            self.steady = 1;
        }

        let scene = (placement, self.blending);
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

        if let Some(finish) = &mut self.finish {
            (drawn.model, drawn.view_projection) = (placement.model, placement.view_projection);
            (drawn.color, drawn.brightness) = ([1.0; 4], 1.0);
            // Such a mode reads the color behind the layer itself, and gives the final one.
            finish.pass.blending = if self.blend_mode != 0 { Blending::Normal } else { self.blending };
            let news = News { previous: changed, behind, buffers: &[], nominal: self.nominal };
            changed |= finish.prepare(scope, &mut drawn, &news);
        }
        Ok(changed)
    }

    /// Draws the layer to the scene, if it is `shown`. Otherwise only its picture is made for others.
    pub fn draw(&mut self, scope: &Scope, canvas: &mut Canvas, shown: bool) -> Result<()> {
        if self.is_empty() || (!shown && !self.wanted) {
            return Ok(());
        }
        let image = self.sprite.as_ref().and_then(|(texture, shown)| texture.frames.get(*shown));
        let image = image.map_or(0, |frame| frame.image);
        // The shader looks for the frame itself, so it wants to have the corners of the whole texture.
        let base_mesh = match self.kind {
            Base::Screen => &scope.painter.everything,
            _ if self.sprite.is_some() => &self.mesh,
            _ => &self.padded,
        };
        let given = Given { image, ..Given::default() };
        if self.plan.active.is_empty() && !self.plan.finish {
            return self.base.draw(scope, canvas, None, given, base_mesh);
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
            if self.plan.skip_base {
                if let Some(Input::Texture(texture)) = &self.base.inputs[0] {
                    current = Current::Texture(texture.clone());
                }
            } else {
                let surface = scope.pool.take(self.size, scope.format, false)?;
                self.base.draw(scope, canvas, Some(&surface), given, base_mesh)?;
                current = Current::Picture(surface);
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
                scene: last.then_some((Placement { model: self.fit, view_projection: self.fit }, self.blending)),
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

        if self.wanted {
            // The texture itself would do, but others expect a picture.
            if let Current::Texture(_) = &current {
                let surface = scope.pool.take(self.size, scope.format, false)?;
                self.base.draw(scope, canvas, Some(&surface), given, base_mesh)?;
                current = Current::Picture(surface);
            }
            if let Current::Picture(picture) = &current
                && let Some(shared) = scope.pictures.borrow_mut().get_mut(&self.id)
            {
                shared.picture = Some(picture.clone());
            }
        }
        if shown && let Some(finish) = &mut self.finish {
            let previous = current.bound();
            let given = Given { previous: previous.as_ref(), ..Given::default() };
            finish.draw(scope, canvas, None, given, &self.mesh)?;
        }
        Ok(())
    }

    pub fn nominal(&self) -> [f32; 2] {
        self.nominal
    }

    /// Whether drawing the layer needs a copy of what is behind it.
    pub fn reads_screen(&self) -> bool {
        self.finish.as_ref().is_some_and(LayerPass::reads_screen)
    }
}

/// The matrix that fits a rectangle around the middle into a picture.
fn fit([width, height]: [f32; 2]) -> Matrix {
    Matrix::orthographic(-width / 2.0, width / 2.0, -height / 2.0, height / 2.0, -1000.0, 1000.0)
}
