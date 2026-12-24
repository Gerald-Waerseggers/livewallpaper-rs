//! One step of drawing: a shader with its textures and values.

use super::engine::{Drawn, Frame, write_floats};
use super::pipeline::{Element, Pipeline};
use super::states::States;
use super::texture::Texture;
use crate::Result;
use crate::gpu::{Gpu, Surface};
use crate::scene::material::{Blending, Material};
use crate::scene::shader::translate::Stage;
use crate::scene::value::Value;
use std::rc::Rc;
use windows::Win32::Graphics::Direct3D::{
    D3D_PRIMITIVE_TOPOLOGY, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

pub struct Pass {
    pub pipeline: Rc<Pipeline>,
    pub manner: Manner,
    pub cull: bool,
    pub color_write: bool,
    /// One for each stage of the pipeline.
    values: Vec<Values>,
}

/// How colors get into a picture that already shows something.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Manner {
    pub blending: Blending,
    /// Whether what is closer stays.
    pub depth_test: bool,
    /// Whether things that are drawn later can be behind this.
    pub depth_write: bool,
}

impl Manner {
    pub fn of(material: &Material) -> Self {
        let Material { blending, depth_test, depth_write, .. } = *material;
        Self { blending, depth_test, depth_write }
    }
}

/// The constants of one stage.
struct Values {
    data: Vec<u8>,
    /// What the graphics card has.
    sent: Vec<u8>,
    buffer: Option<ID3D11Buffer>,
}

/// A texture that is given to a shader.
#[derive(Clone)]
pub struct Bound {
    pub view: ID3D11ShaderResourceView,
    /// The size of the texture, and of the picture inside it.
    pub resolution: [f32; 4],
    pub mips: usize,
    pub unfiltered: bool,
    pub clamped: bool,
}

impl Bound {
    pub fn surface(surface: &Surface) -> Self {
        let (width, height) = (surface.width as f32, surface.height as f32);
        Self {
            view: surface.view.clone(),
            resolution: [width, height, width, height],
            mips: surface.mips as usize,
            unfiltered: false,
            clamped: true,
        }
    }

    pub fn texture(texture: &Texture, image: usize) -> Option<Self> {
        Some(Self {
            view: texture.view(image)?.clone(),
            resolution: texture.resolution,
            mips: texture.mips,
            unfiltered: texture.unfiltered,
            clamped: texture.clamped,
        })
    }
}

/// The corners of something to draw.
#[derive(Clone)]
pub struct Mesh {
    pub vertices: ID3D11Buffer,
    pub stride: u32,
    pub elements: &'static [Element],
    pub indices: Option<(ID3D11Buffer, DXGI_FORMAT)>,
    /// The first corner to draw, or the first index.
    pub start: u32,
    pub count: u32,
    pub topology: D3D_PRIMITIVE_TOPOLOGY,
}

/// A place and a position in a texture.
pub static FLAT: [Element; 2] = [
    Element { name: "POSITION", index: 0, format: DXGI_FORMAT_R32G32B32_FLOAT, offset: 0 },
    Element { name: "TEXCOORD", index: 0, format: DXGI_FORMAT_R32G32_FLOAT, offset: 12 },
];

impl Mesh {
    /// A rectangle around the middle. The texture covers it from the top left corner until `end`.
    pub fn rectangle(gpu: &Gpu, [width, height]: [f32; 2], end: [f32; 2]) -> Result<Self> {
        Self::area(gpu, [-width / 2.0, height / 2.0, width / 2.0, -height / 2.0], end)
    }

    /// A rectangle that is given by its left, top, right and bottom edge.
    pub fn area(gpu: &Gpu, [left, top, right, bottom]: [f32; 4], end: [f32; 2]) -> Result<Self> {
        let corners: [[f32; 5]; 4] = [
            [left, top, 0.0, 0.0, 0.0],
            [left, bottom, 0.0, 0.0, end[1]],
            [right, top, 0.0, end[0], 0.0],
            [right, bottom, 0.0, end[0], end[1]],
        ];
        let bytes: Vec<u8> = corners.iter().flatten().flat_map(|value| value.to_le_bytes()).collect();
        let vertices = gpu.buffer(D3D11_BIND_VERTEX_BUFFER, &bytes);
        Ok(Self {
            vertices: vertices.map_err(|error| format!("a rectangle cannot be made: {error}"))?,
            stride: 20,
            elements: &FLAT,
            indices: None,
            start: 0,
            count: 4,
            topology: D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
        })
    }

    pub fn triangles(vertices: ID3D11Buffer, stride: u32, elements: &'static [Element], indices: ID3D11Buffer) -> Self {
        Self {
            vertices,
            stride,
            elements,
            indices: Some((indices, DXGI_FORMAT_R16_UINT)),
            start: 0,
            count: 0,
            topology: D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
        }
    }
}

/// What all passes share.
pub struct Painter {
    pub gpu: Gpu,
    pub states: States,
    /// For everything that a shader reads from a mesh that does not have it.
    zeros: ID3D11Buffer,
    /// A rectangle that covers whatever is drawn to.
    pub everything: Mesh,
}

impl Painter {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let failed = |error| format!("the graphics card cannot be set up: {error}");
        Ok(Self {
            gpu: gpu.clone(),
            states: States::new(gpu).map_err(failed)?,
            zeros: gpu.buffer(D3D11_BIND_VERTEX_BUFFER, &[0; 64]).map_err(failed)?,
            everything: Mesh::rectangle(gpu, [2.0, 2.0], [1.0, 1.0])?,
        })
    }

    /// Everything that follows is drawn to `surface`.
    pub fn draw_to(&self, surface: &Surface, depth: Option<&ID3D11DepthStencilView>) {
        let viewport = D3D11_VIEWPORT {
            Width: surface.width as f32,
            Height: surface.height as f32,
            MaxDepth: 1.0,
            ..Default::default()
        };
        unsafe {
            // Direct3D refuses to draw to something that is still bound as a texture.
            crate::gpu::unbind(&self.gpu.context, 16);
            self.gpu.context.OMSetRenderTargets(Some(&[Some(surface.target.clone())]), depth);
            self.gpu.context.RSSetViewports(Some(&[viewport]));
        }
    }
}

impl Pass {
    pub fn new(pipeline: Rc<Pipeline>) -> Self {
        let values =
            pipeline.stages.iter().map(|stage| Values { data: vec![0; stage.size], sent: Vec::new(), buffer: None });
        let mut pass = Self {
            values: values.collect(),
            pipeline: pipeline.clone(),
            manner: Manner::default(),
            cull: false,
            color_write: true,
        };
        for parameter in &pipeline.parameters {
            let value = crate::scene::material::default_value(&parameter.default);
            if !value.is_none() {
                pass.set_uniform(&parameter.uniform, &value);
            }
        }
        pass
    }

    /// Sets a value by the name that materials use. Says whether the shader has such a value.
    pub fn set(&mut self, material: &str, value: &Value) -> bool {
        let pipeline = self.pipeline.clone();
        let mut found = false;
        // Two values of a shader may have the same name for materials.
        for parameter in pipeline.parameters.iter().filter(|known| known.material.eq_ignore_ascii_case(material)) {
            found |= self.set_uniform(&parameter.uniform, value);
        }
        found
    }

    /// Sets a value by the name that the shader uses itself.
    pub fn set_uniform(&mut self, name: &str, value: &Value) -> bool {
        let floats = value.as_floats::<4>();
        let mut found = false;
        for (stage, values) in self.pipeline.stages.iter().zip(&mut self.values) {
            for constant in stage.constants.iter().filter(|constant| constant.name == name) {
                write_floats(constant, &floats, &mut values.data);
                found = true;
            }
        }
        found
    }

    /// What a value is at the moment, by the name that materials use.
    pub fn get(&self, material: &str) -> Option<Value> {
        let parameter = self.pipeline.parameters.iter().find(|known| known.material.eq_ignore_ascii_case(material))?;
        for (stage, values) in self.pipeline.stages.iter().zip(&self.values) {
            let Some(constant) = stage.constants.iter().find(|constant| constant.name == parameter.uniform) else {
                continue;
            };
            let numbers = values.data[constant.offset..].as_chunks::<4>().0.iter().take(constant.columns);
            let mut vector = crate::scene::value::Vector::default();
            for (part, &bytes) in vector.parts.iter_mut().zip(numbers) {
                *part = if constant.whole { i32::from_le_bytes(bytes) as f32 } else { f32::from_le_bytes(bytes) };
                vector.count += 1;
            }
            return Some(if vector.count == 1 {
                Value::Number(f64::from(vector.parts[0]))
            } else {
                Value::Vector(vector)
            });
        }
        // The shader does not use it, but it still has a value for anyone who asks.
        Some(crate::scene::material::default_value(&parameter.default))
    }

    /// Works out all values that the program gives to the shader. Says whether any value differs from the last time
    /// that the pass was drawn.
    pub fn prepare(&mut self, frame: &Frame, drawn: &Drawn) -> bool {
        let mut changed = false;
        for (stage, values) in self.pipeline.stages.iter().zip(&mut self.values) {
            for &(engine, index) in &stage.engine {
                drawn.write(engine, frame, &stage.constants[index], &mut values.data);
            }
            changed |= values.sent != values.data;
        }
        changed
    }

    /// Draws a mesh. `inputs` holds the texture for each place.
    pub fn draw(&mut self, painter: &Painter, inputs: &[Option<Bound>], mesh: &Mesh) -> Result<()> {
        let (gpu, states) = (&painter.gpu, &painter.states);
        let context = &gpu.context;
        let layout = self.pipeline.layout(gpu, mesh.elements)?;
        let failed = |error| format!("shader {} cannot be used: {error}", self.pipeline.name);
        for (stage, values) in self.pipeline.stages.iter().zip(&mut self.values) {
            if !values.data.is_empty() {
                let buffer = match &values.buffer {
                    Some(buffer) => buffer,
                    None => {
                        let buffer = gpu.changing_buffer(D3D11_BIND_CONSTANT_BUFFER, values.data.len());
                        values.buffer.insert(buffer.map_err(failed)?)
                    }
                };
                if values.sent != values.data {
                    gpu.fill(buffer, &values.data).map_err(failed)?;
                    values.sent.clone_from(&values.data);
                }
            }
            let buffer = [values.buffer.clone()];
            unsafe {
                match stage.stage {
                    Stage::Vertex => context.VSSetConstantBuffers(0, Some(&buffer)),
                    Stage::Geometry => context.GSSetConstantBuffers(0, Some(&buffer)),
                    Stage::Pixel => context.PSSetConstantBuffers(0, Some(&buffer)),
                }
            }
            for &slot in &stage.textures {
                let input = inputs.get(slot).and_then(Option::as_ref);
                let view = [input.map(|input| input.view.clone())];
                let sampler = match input {
                    Some(input) => states.sampler(input.unfiltered, input.clamped),
                    None => states.sampler(false, false),
                };
                let sampler = [Some(sampler.clone())];
                unsafe {
                    match stage.stage {
                        Stage::Vertex => {
                            context.VSSetShaderResources(slot as u32, Some(&view));
                            context.VSSetSamplers(slot as u32, Some(&sampler));
                        }
                        Stage::Geometry => {
                            context.GSSetShaderResources(slot as u32, Some(&view));
                            context.GSSetSamplers(slot as u32, Some(&sampler));
                        }
                        Stage::Pixel => {
                            context.PSSetShaderResources(slot as u32, Some(&view));
                            context.PSSetSamplers(slot as u32, Some(&sampler));
                        }
                    }
                }
            }
        }
        let Manner { blending, depth_test, depth_write } = self.manner;
        let state = states.blending(gpu, blending, self.color_write).map_err(failed)?;
        let vertices = [Some(mesh.vertices.clone()), Some(painter.zeros.clone())];
        unsafe {
            context.IASetInputLayout(&layout);
            context.IASetPrimitiveTopology(mesh.topology);
            context.IASetVertexBuffers(
                0,
                2,
                Some(vertices.as_ptr()),
                Some([mesh.stride, 0].as_ptr()),
                Some([0, 0].as_ptr()),
            );
            context.VSSetShader(&self.pipeline.vertex, None);
            context.GSSetShader(self.pipeline.geometry.as_ref(), None);
            context.PSSetShader(&self.pipeline.pixel, None);
            context.OMSetBlendState(&state, None, u32::MAX);
            // What is behind something see-through still has to show.
            context.OMSetDepthStencilState(states.depth(depth_test, depth_write && !blending.is_sheer()), 0);
            context.RSSetState(states.culling(self.cull));
            match &mesh.indices {
                Some((indices, format)) => {
                    context.IASetIndexBuffer(indices, *format, 0);
                    context.DrawIndexed(mesh.count, mesh.start, 0);
                }
                None => context.Draw(mesh.count, mesh.start),
            }
        }
        Ok(())
    }
}
