//! The passes that turn one picture of a layer into the next one.
//!
//! Each effect of a layer is a chain of passes. They draw to pictures that belong to the effect, or make the new picture
//! of the layer. Everything here first says whether it would draw something else than in the frame before, so that what
//! stayed the same does not have to be drawn again.

use super::canvas::Canvas;
use super::choices::Choices;
use super::engine::{Drawn, Frame};
use super::pass::{Bound, Manner, Mesh, Painter, Pass};
use super::pipeline::Library;
use super::pool::{Lent, Pool};
use super::texture::{Texture, Textures};
use crate::Result;
use crate::scene::files::Files;
use crate::scene::material::{BufferSize, Effect, EffectPass, Material, UserTexture};
use crate::scene::math::Matrix;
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
    pub switches: &'a Switches,
    /// The size of the output in pixels.
    pub screen: [f32; 2],
    /// The number of pixels for one unit of the scene.
    pub scale: f32,
    pub choices: &'a RefCell<Choices>,
    /// Whether colors can be brighter than white.
    pub hdr: bool,
}

/// The switches of shaders that depend on the scene.
#[derive(Default)]
pub struct Switches {
    /// For all shaders.
    pub all: Combos,
    /// For shaders that work out the light themselves.
    pub lit: Combos,
    /// For materials that fog can hide.
    pub foggy: Combos,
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
    /// Whether colors can be brighter than white.
    pub hdr: bool,
}

pub struct Shared {
    pub picture: Option<Rc<Lent>>,
    pub nominal: [f32; 2],
    pub changed: bool,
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
pub struct Owner<'a> {
    pub object: usize,
    pub id: i64,
    pub place: PassPlace,
    pub buffers: &'a [Slot],
}

impl Loader<'_> {
    /// Finds the texture or picture with a name that a material uses.
    pub fn find(&self, name: &str, owner: &Owner) -> Option<Input> {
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

    /// Gets the texture that the user or the music has chosen, if there is one.
    pub fn choose(&self, world: &World, name: &UserTexture) -> Result<Option<Arc<Texture>>> {
        let file = match name {
            UserTexture::Property(name) => world.properties.get(name).map(Value::as_text).unwrap_or_default(),
            UserTexture::Thumbnail { .. } => String::new(),
        };
        let mut choices = self.choices.borrow_mut();
        choices.want(&self.painter.gpu, self.files, name, &file)?;
        Ok(choices.get(name).cloned())
    }

    /// Gets a material ready. `bind` has the pictures that an effect gives to it.
    pub fn pass(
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
        for (slot, name) in material.user_textures.iter().enumerate().filter(|(slot, _)| *slot < 16) {
            if let Some(name) = name {
                self.choose(world, name)?;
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
        let mut all = self.switches.all.clone();
        all.extend(program.choose(&material.combos, |slot| inputs.get(slot).is_some_and(Option::is_some)));
        if program.lit {
            all.extend(self.switches.lit.clone());
        }
        if all.get("FOG").is_some_and(|&on| on != 0) {
            all.extend(self.switches.foggy.clone());
        }
        all.extend(combos.iter().map(|&(name, value)| (name.to_owned(), value)));
        for sampler in &program.samplers {
            if let Some(slot) = inputs.get_mut(sampler.slot)
                && slot.is_none()
                && let Some(name) = &sampler.default
            {
                *slot = self.find(name, owner);
            }
            if let Some(Some(Input::Texture(texture))) = inputs.get(sampler.slot) {
                if sampler.wants_format {
                    all.insert(format!("TEX{}FORMAT", sampler.slot), texture.format as i32);
                }
                let masks = sampler.masks.iter().enumerate().filter(|(bit, _)| texture.masks >> bit & 1 != 0);
                all.extend(masks.map(|(_, name)| (name.clone(), 1)));
            }
        }
        let pipeline = self.library.pipeline(self.files, &program, all)?;
        inputs.truncate(pipeline.slots);
        let mut pass = Pass::new(pipeline);
        pass.manner = Manner::of(material);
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
pub struct Given<'a> {
    pub previous: Option<&'a Bound>,
    pub buffers: &'a [Slot],
    /// The number of the picture in an animated texture.
    pub image: usize,
}

/// What changed in this frame, as far as a pass can see it.
pub struct News<'a> {
    pub previous: bool,
    pub behind: bool,
    pub buffers: &'a [Slot],
    pub nominal: [f32; 2],
}

impl LayerPass {
    /// Works out the values of the pass. Says whether it would draw something else than the last time.
    pub fn prepare(&mut self, scope: &Scope, drawn: &mut Drawn, news: &News) -> bool {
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
                Some(Input::Texture(texture)) => (texture.resolution, texture.mips, texture.is_fresh()),
                Some(Input::User(name, fallback)) => {
                    let new = scope.choices.has_changed(name);
                    let texture = scope.choices.get(name).or(fallback.as_ref());
                    texture.map_or(([1.0; 4], 1, new), |texture| {
                        (texture.resolution, texture.mips, new || texture.is_fresh())
                    })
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
    pub fn reads_screen(&self) -> bool {
        self.inputs.iter().flatten().any(|input| matches!(input, Input::Screen { .. }))
    }

    pub fn draw(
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
                    scope.choices.get(name).or(fallback.as_ref()).and_then(|texture| Bound::texture(texture, 0))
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
pub struct Slot {
    name: String,
    /// How the size follows from the one of the layer.
    follows: BufferSize,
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
    /// Follows the size of the layer.
    fn resize(&mut self, layer: [f32; 2], pixels: [u32; 2]) {
        let nominal = self.follows.of(layer);
        let side = |axis: usize| (nominal[axis] * pixels[axis] as f32 / layer[axis]).round().max(1.0) as u32;
        let size = [side(0), side(1)];
        if size != self.size {
            self.surface = None;
        }
        (self.nominal, self.size) = (nominal, size);
    }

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

pub enum Step {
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
pub struct Chain {
    pub steps: Vec<Step>,
    buffers: Vec<Slot>,
    /// Whether it goes on from its own pictures of the frame before, so that it never comes to a rest.
    feedback: bool,
    /// The step that makes the final picture, if nothing after it needs that picture. It can draw to the scene.
    pub ending: Option<usize>,
}

/// How a pass is drawn that makes the new picture of a layer.
pub struct Target<'a> {
    /// The size of the picture.
    pub size: [u32; 2],
    pub nominal: [f32; 2],
    /// The rectangle of the layer.
    pub mesh: &'a Mesh,
    /// The matrix that fits the rectangle into the picture.
    pub fit: Matrix,
    /// Where the rectangle is in the scene, for the pass that draws it there.
    pub scene: Option<(Placement, Manner)>,
}

impl Chain {
    pub fn load(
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

        let buffers = effect.buffers.iter().filter(|buffer| buffer.conditions.allow(&switches)).map(|buffer| Slot {
            name: buffer.name.clone(),
            follows: buffer.size,
            size: [0; 2],
            nominal: [0.0; 2],
            format: buffer.format,
            repeat: buffer.repeat,
            lasting: false,
            surface: None,
            changed: false,
        });
        let mut buffers: Vec<Slot> = buffers.collect();
        buffers.iter_mut().for_each(|buffer| buffer.resize(nominal, size));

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

    /// Follows the size of the layer.
    pub fn resize(&mut self, nominal: [f32; 2], size: [u32; 2]) {
        self.buffers.iter_mut().for_each(|buffer| buffer.resize(nominal, size));
    }

    /// Says whether the picture that comes out differs from the frame before. `changed` is about the one that goes in.
    pub fn prepare(
        &mut self,
        scope: &Scope,
        drawn: &mut Drawn,
        target: &Target,
        mut changed: bool,
        behind: bool,
    ) -> bool {
        for (index, step) in self.steps.iter_mut().enumerate() {
            match step {
                Step::Draw { pass, target: buffer } => {
                    let scene = target.scene.filter(|_| Some(index) == self.ending);
                    (drawn.model, drawn.view_projection) = match (scene, &buffer) {
                        (Some((placement, _)), _) => (placement.model, placement.view_projection),
                        (None, Some(_)) => (Matrix::IDENTITY, Matrix::IDENTITY),
                        (None, None) => (Matrix::IDENTITY, target.fit),
                    };
                    pass.pass.manner = scene.map_or_else(Manner::default, |(_, manner)| manner);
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
    pub fn draw(&mut self, scope: &Scope, canvas: &mut Canvas, target: &Target, current: &mut Current) -> Result<()> {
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
pub enum Current {
    Nothing,
    /// The texture of the layer as it is in the file.
    Texture(Arc<Texture>),
    Picture(Rc<Lent>),
}

impl Current {
    pub fn bound(&self) -> Option<Bound> {
        match self {
            Self::Nothing => None,
            Self::Texture(texture) => Some(Bound { unfiltered: false, clamped: true, ..Bound::texture(texture, 0)? }),
            Self::Picture(picture) => Some(Bound::surface(picture)),
        }
    }
}
