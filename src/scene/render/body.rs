//! Draws the models of a scene, its bodies with three dimensions.
//!
//! A model can have several parts, each with a material of its own. Parts that hide what is behind them are drawn first
//! and leave their depth, so that the graphics card can skip whatever is behind them.

use super::canvas::Canvas;
use super::chain::{Given, Input, LayerPass, Loader, News, Owner, Placement, Scope};
use super::engine::Drawn;
use super::pass::Mesh;
use super::pipeline::Element;
use crate::Result;
use crate::gpu::Gpu;
use crate::scene::files::Files;
use crate::scene::material::Material;
use crate::scene::mdl::{self, Bounds};
use crate::scene::object::{Kind, Object};
use crate::scene::value::Value;
use crate::scene::world::{PassPlace, World};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::Mutex;
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_INDEX_BUFFER, D3D11_BIND_VERTEX_BUFFER};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R16_UINT, DXGI_FORMAT_R32_UINT};

/// The models that are in use, by the names of their files. Objects with the same file share what the graphics card has.
#[derive(Default)]
pub struct Shapes(RefCell<HashMap<String, Weak<Shape>>>);

/// A model on the graphics card.
struct Shape(Vec<ShapePart>);

struct ShapePart {
    materials: Vec<String>,
    bounds: Bounds,
    mesh: Mesh,
}

impl Shapes {
    fn get(&self, gpu: &Gpu, files: &Files, name: &str) -> Result<Rc<Shape>> {
        if let Some(shape) = self.0.borrow().get(name).and_then(Weak::upgrade) {
            return Ok(shape);
        }
        let data = files.read(name)?;
        let failed = |error: String| format!("{name}: {error}");
        let model = mdl::Model::read(&data).map_err(failed)?;
        let mut parts = Vec::with_capacity(model.parts.len());
        for part in model.parts {
            let too_large = |error| failed(format!("the model does not fit on the graphics card: {error}"));
            let stride = mdl::stride(part.format);
            let width = if part.wide { 4 } else { 2 };
            let count = part.indices.len() / width;
            if count == 0 || part.vertices.is_empty() || stride == 0 {
                continue;
            }
            let vertices = gpu.buffer(D3D11_BIND_VERTEX_BUFFER, &data[part.vertices]).map_err(too_large)?;
            let indices = gpu.buffer(D3D11_BIND_INDEX_BUFFER, &data[part.indices]).map_err(too_large)?;
            let mesh = Mesh {
                vertices,
                stride,
                elements: elements(part.format),
                indices: Some((indices, if part.wide { DXGI_FORMAT_R32_UINT } else { DXGI_FORMAT_R16_UINT })),
                start: 0,
                count: count as u32,
                topology: D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
            };
            parts.push(ShapePart { materials: part.materials, bounds: part.bounds, mesh });
        }
        let shape = Rc::new(Shape(parts));
        self.0.borrow_mut().insert(name.to_owned(), Rc::downgrade(&shape));
        Ok(shape)
    }
}

/// The fields of a corner in the form for pipelines. These lists stay forever, because pipelines tell them apart by
/// their place in memory. Models only use a few different ones.
fn elements(format: u32) -> &'static [Element] {
    static KNOWN: Mutex<Vec<(u32, &[Element])>> = Mutex::new(Vec::new());
    let mut known = KNOWN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, elements)) = known.iter().find(|(known, _)| *known == format) {
        return elements;
    }
    let mut offset = 0;
    let elements = mdl::fields(format).map(|field| {
        offset += field.size;
        Element { name: field.name, index: field.index, format: field.format, offset: offset - field.size }
    });
    let elements: &'static [Element] = Vec::leak(elements.collect());
    known.push((format, elements));
    elements
}

/// What is drawn together. A scene with depth can go through its objects twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Round {
    /// Everything at once.
    Only,
    /// All parts that hide what is behind them.
    Solid,
    /// All other parts, from the back to the front.
    Sheer,
}

impl Round {
    pub fn has(self, sheer: bool) -> bool {
        match self {
            Self::Only => true,
            Self::Solid => !sheer,
            Self::Sheer => sheer,
        }
    }
}

pub struct Body {
    parts: Vec<Part>,
    skin: i32,
    /// Keeps the model for other objects that need it later.
    _shape: Rc<Shape>,
}

struct Part {
    /// The number of the part in the file of the model.
    number: usize,
    pass: LayerPass,
    mesh: Mesh,
    /// Only there when nothing of the part can be outside of it.
    bounds: Option<Bounds>,
    sheer: bool,
    /// Whether it can be on the screen.
    visible: bool,
}

impl Body {
    /// Also returns what went wrong with single parts.
    pub fn load(loader: &Loader, shapes: &Shapes, world: &mut World, index: usize) -> Result<(Self, Vec<String>)> {
        let object = &world.objects[index];
        let (id, Kind::Model(model)) = (object.id, &object.kind) else { return Err("it is no model".to_owned()) };
        let skin = model.skin;
        let shape = shapes.get(&loader.painter.gpu, loader.files, &model.file)?;
        let mut problems = Vec::new();
        let mut parts = Vec::with_capacity(shape.0.len());
        for (number, part) in shape.0.iter().enumerate() {
            let place = PassPlace { effect: None, pass: number };
            let owner = Owner { object: index, id, place, buffers: &[] };
            let last = part.materials.len().saturating_sub(1);
            let Some(name) = part.materials.get((skin.max(0) as usize).min(last)) else { continue };
            let load = |world: &mut World| {
                let material = Material::load(loader.files, name)?;
                let mut pass = loader.pass(world, &material, &owner, &[], &[])?;
                pass.pass.cull = material.cull;
                Ok::<_, String>((pass, material.blending.is_sheer()))
            };
            match load(world) {
                Ok((pass, sheer)) => {
                    // Other shaders may move the corners to wherever they want.
                    let is_generic = pass.pass.pipeline.name.starts_with("generic");
                    let (mesh, bounds) = (part.mesh.clone(), is_generic.then_some(part.bounds));
                    parts.push(Part { number, pass, mesh, bounds, sheer, visible: false });
                }
                Err(error) => problems.push(format!("part {number}: {error}")),
            }
        }
        Ok((Self { parts, skin, _shape: shape }, problems))
    }

    /// Whether it has to be loaded again.
    pub fn is_outdated(&self, object: &Object) -> bool {
        !matches!(&object.kind, Kind::Model(model) if model.skin == self.skin)
    }

    /// The layers whose pictures cover the model.
    pub fn needs(&self) -> impl Iterator<Item = i64> {
        let inputs = self.parts.iter().flat_map(|part| part.pass.inputs.iter().flatten());
        inputs.filter_map(|input| if let Input::Layer(id) = input { Some(*id) } else { None })
    }

    pub fn has(&self, round: Round) -> bool {
        self.parts.iter().any(|part| round.has(part.sheer))
    }

    /// Changes a value of a material.
    pub fn set(&mut self, place: PassPlace, name: &str, value: &Value) {
        if let Some(part) = self.parts.iter_mut().find(|part| part.number == place.pass) {
            part.pass.pass.set(name, value);
        }
    }

    /// Says whether the parts look different than in the last frame.
    pub fn prepare(&mut self, scope: &Scope, placement: Placement, round: Round, behind: bool) -> bool {
        let Placement { model, view_projection } = placement;
        let to_screen = model * view_projection;
        let mut drawn = Drawn {
            model,
            view_projection,
            layer_model: model,
            layer_view_projection: view_projection,
            ..Drawn::default()
        };
        let mut changed = false;
        for part in self.parts.iter_mut().filter(|part| round.has(part.sheer)) {
            let visible = part.bounds.is_none_or(|bounds| bounds.is_visible(&to_screen));
            changed |= visible != part.visible;
            part.visible = visible;
            if visible {
                let news = News { previous: false, behind, buffers: &[], nominal: scope.frame.screen };
                changed |= part.pass.prepare(scope, &mut drawn, &news);
            }
        }
        changed
    }

    pub fn draw(&mut self, scope: &Scope, canvas: &mut Canvas, round: Round) -> Result<()> {
        for part in self.parts.iter_mut().filter(|part| part.visible && round.has(part.sheer)) {
            part.pass.draw(scope, canvas, None, Given::default(), &part.mesh)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_the_fields_only_once() {
        let first = elements(0xf);
        assert_eq!(first.iter().map(|element| element.offset).collect::<Vec<_>>(), [0, 12, 24, 40]);
        assert!(std::ptr::eq(first, elements(0xf)) && !std::ptr::eq(first, elements(0x9)));
    }
}
