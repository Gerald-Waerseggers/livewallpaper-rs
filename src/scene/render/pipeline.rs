//! Shaders on the graphics card, together with what they want to be given.

use super::engine::Engine;
use crate::Result;
use crate::gpu::{Gpu, made};
use crate::scene::files::Files;
use crate::scene::shader::compile::{Constant, compile};
use crate::scene::shader::program::{Combos, Parameter, Program, Sampler};
use crate::scene::shader::translate::{Stage, Variable, semantic};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::PCSTR;

/// One combination of the switches of a shader.
pub struct Pipeline {
    pub name: String,
    pub vertex: ID3D11VertexShader,
    pub geometry: Option<ID3D11GeometryShader>,
    pub pixel: ID3D11PixelShader,
    code: Vec<u8>,
    attributes: Vec<Variable>,
    layouts: RefCell<Vec<(&'static [Element], ID3D11InputLayout)>>,
    pub stages: Vec<StageNeeds>,
    pub parameters: Vec<Parameter>,
    pub samplers: Vec<Sampler>,
    /// The number of places for textures that are used.
    pub slots: usize,
}

/// What one stage of a shader wants to be given.
pub struct StageNeeds {
    pub stage: Stage,
    /// The size of all constants together.
    pub size: usize,
    pub constants: Vec<Constant>,
    /// The constants that the program knows, by their place in the list above.
    pub engine: Vec<(Engine, usize)>,
    pub textures: Vec<usize>,
}

/// One piece of information about each corner of a mesh.
#[derive(Debug)]
pub struct Element {
    /// The name with a zero at the end, such as `POSITION`.
    pub name: &'static str,
    pub index: u32,
    pub format: DXGI_FORMAT,
    pub offset: u32,
}

/// All shaders of a scene. Layers often use the same ones.
pub struct Library {
    gpu: Gpu,
    /// Where compiled shaders are kept for the next time.
    folder: Option<PathBuf>,
    project: u64,
    programs: RefCell<HashMap<String, Rc<Program>>>,
    pipelines: RefCell<HashMap<(String, Combos), Rc<Pipeline>>>,
}

impl Library {
    pub fn new(gpu: &Gpu, folder: Option<PathBuf>, project: u64) -> Self {
        Self { gpu: gpu.clone(), folder, project, programs: RefCell::default(), pipelines: RefCell::default() }
    }

    pub fn program(&self, files: &Files, name: &str) -> Result<Rc<Program>> {
        if let Some(program) = self.programs.borrow().get(name) {
            return Ok(program.clone());
        }
        let program = Rc::new(Program::load(files, name, self.project)?);
        self.programs.borrow_mut().insert(name.to_owned(), program.clone());
        Ok(program)
    }

    pub fn pipeline(&self, files: &Files, program: &Program, combos: Combos) -> Result<Rc<Pipeline>> {
        let key = (program.name.clone(), combos);
        if let Some(pipeline) = self.pipelines.borrow().get(&key) {
            return Ok(pipeline.clone());
        }
        let pipeline = Rc::new(self.build(files, program, &key.1)?);
        self.pipelines.borrow_mut().insert(key, pipeline.clone());
        Ok(pipeline)
    }

    fn build(&self, files: &Files, program: &Program, combos: &Combos) -> Result<Pipeline> {
        let variant = program.variant(files, combos)?;
        let compiled = |stage: Stage, hlsl: &str| {
            compile(hlsl, stage, self.folder.as_ref())
                .map_err(|error| format!("{stage:?} shader {} does not work: {error}", program.name))
        };
        let vertex = compiled(Stage::Vertex, &variant.vertex.hlsl)?;
        let pixel = compiled(Stage::Pixel, &variant.pixel.hlsl)?;
        let geometry = match &variant.geometry {
            Some(geometry) => Some(compiled(Stage::Geometry, &geometry.hlsl)?),
            None => None,
        };
        let device = &self.gpu.device;
        let create = || {
            let vertex = made(|shader| unsafe { device.CreateVertexShader(&vertex.code, None, Some(shader)) })?;
            let pixel = made(|shader| unsafe { device.CreatePixelShader(&pixel.code, None, Some(shader)) })?;
            let create = |code: &[u8]| made(|shader| unsafe { device.CreateGeometryShader(code, None, Some(shader)) });
            let geometry = geometry.as_ref().map(|geometry| create(&geometry.code)).transpose()?;
            windows::core::Result::Ok((vertex, pixel, geometry))
        };
        let (vertex_shader, pixel_shader, geometry_shader) =
            create().map_err(|error| format!("shader {} cannot be loaded: {error}", program.name))?;

        let code = vertex.code.clone();
        let stages = [(Stage::Vertex, Some(vertex)), (Stage::Geometry, geometry), (Stage::Pixel, Some(pixel))];
        let stages: Vec<_> = stages
            .into_iter()
            .filter_map(|(stage, shader)| Some((stage, shader?)))
            .map(|(stage, shader)| StageNeeds {
                stage,
                size: shader.size,
                engine: shader
                    .constants
                    .iter()
                    .enumerate()
                    // A shader may offer a value under a name that the program knows. Then the material decides.
                    .filter(|(_, constant)| !program.parameters.iter().any(|known| known.uniform == constant.name))
                    .filter_map(|(index, constant)| Some((Engine::new(&constant.name)?, index)))
                    .collect(),
                constants: shader.constants,
                textures: shader.textures.iter().map(|&(slot, _)| slot).collect(),
            })
            .collect();
        let slots = stages.iter().flat_map(|stage| &stage.textures).max().map_or(0, |slot| slot + 1);
        Ok(Pipeline {
            name: program.name.clone(),
            vertex: vertex_shader,
            geometry: geometry_shader,
            pixel: pixel_shader,
            code,
            attributes: variant.vertex.attributes,
            layouts: RefCell::default(),
            stages,
            parameters: program.parameters.clone(),
            samplers: program.samplers.clone(),
            slots,
        })
    }
}

impl Pipeline {
    /// Says how to read the corners of a mesh. What the mesh does not have comes from a second buffer with zeros.
    pub fn layout(&self, gpu: &Gpu, elements: &'static [Element]) -> Result<ID3D11InputLayout> {
        let known = self.layouts.borrow().iter().find(|(known, _)| std::ptr::eq(*known, elements)).cloned();
        if let Some((_, layout)) = known {
            return Ok(layout);
        }
        let semantics: Vec<_> = self.attributes.iter().filter_map(|attribute| semantic(&attribute.name)).collect();
        let names: Vec<_> = semantics
            .iter()
            .map(|semantic| {
                let name = semantic.trim_end_matches(|letter: char| letter.is_ascii_digit());
                (format!("{name}\0"), semantic[name.len()..].parse::<u32>().unwrap_or_default())
            })
            .collect();
        let whole = |index: usize| self.attributes[index].kind.starts_with(['u', 'i']);
        let descriptions: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(number, (name, index))| {
                let element = elements
                    .iter()
                    .find(|element| element.name == name.trim_end_matches('\0') && element.index == *index);
                let missing =
                    if whole(number) { DXGI_FORMAT_R32G32B32A32_UINT } else { DXGI_FORMAT_R32G32B32A32_FLOAT };
                D3D11_INPUT_ELEMENT_DESC {
                    SemanticName: PCSTR(name.as_ptr()),
                    SemanticIndex: *index,
                    Format: element.map_or(missing, |element| element.format),
                    InputSlot: u32::from(element.is_none()),
                    AlignedByteOffset: element.map_or(0, |element| element.offset),
                    InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                    InstanceDataStepRate: 0,
                }
            })
            .collect();
        let layout = made(|layout| unsafe { gpu.device.CreateInputLayout(&descriptions, &self.code, Some(layout)) })
            .map_err(|error| format!("shader {} does not fit to its mesh: {error}", self.name))?;
        self.layouts.borrow_mut().push((elements, layout.clone()));
        Ok(layout)
    }

    /// Whether a picture that this draws may be another one in the next frame.
    pub fn is_moving(&self) -> bool {
        self.stages.iter().any(|stage| stage.engine.iter().any(|(engine, _)| engine.is_moving()))
    }

    /// Whether a picture that this draws depends on where the layer is.
    pub fn is_placed(&self) -> bool {
        self.stages.iter().any(|stage| stage.engine.iter().any(|(engine, _)| engine.is_place()))
    }
}
