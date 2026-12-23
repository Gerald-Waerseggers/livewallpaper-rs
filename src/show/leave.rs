//! The transition from one wallpaper to the next.
//!
//! The next wallpaper is already there, behind the one that leaves. So all that is left to do is to make the last
//! picture of the old one disappear in a nice way. The shaders for that come with Wallpaper Engine.

use super::Folders;
use super::pace::Pace;
use super::screen::{FORMAT, Screen};
use super::stage::Stage;
use crate::Result;
use crate::filter::Filter;
use crate::gpu::{Gpu, Surface, made, unbind};
use crate::scene::render::texture::Texture;
use crate::scene::shader::compile::compile;
use crate::scene::shader::translate::Stage as Kind;
use std::time::Instant;
use windows::Win32::Graphics::Direct3D::{D3D11_PRIMITIVE_TOPOLOGY_POINTLIST, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::System::Performance::QueryPerformanceCounter;
use windows::core::s;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Transition {
    /// One of [`NAMES`].
    pub effect: usize,
    pub seconds: f32,
}

/// What the transitions are called. Their numbers are the ones of Wallpaper Engine.
pub const NAMES: [&str; 27] = [
    "Fade",
    "Mosaic",
    "Diffuse",
    "Horizontal slide",
    "Vertical slide",
    "Horizontal fade",
    "Vertical fade",
    "Cloud blend",
    "Burnt paper",
    "Circular blend",
    "Zipper",
    "Door",
    "Lines",
    "Zoom",
    "Drip",
    "Pixelate",
    "Bricks",
    "Paint",
    "Fade to black",
    "Twister",
    "Black hole",
    "CRT",
    "Radial wipe",
    "Glass shatter",
    "Bullets",
    "Ice",
    "Boilover",
];

const FADE: usize = 0;
const BRICKS: usize = 16;
const GLASS: usize = 23;

impl Transition {
    pub fn is_visible(&self) -> bool {
        self.seconds > 0.0
    }
}

const FADE_SHADER: &str = "
float g_Rest;
Texture2D g_Picture : register(t0);
SamplerState g_Smooth : register(s0);
float4 main(float4 position : SV_Position, float2 place : TEXCOORD0) : SV_Target {
    return float4(g_Picture.Sample(g_Smooth, place).rgb, 1) * g_Rest;
}";

pub struct Leave {
    gpu: Gpu,
    picture: Surface,
    screen: Screen,
    effect: Effect,
    seconds: f32,
}

enum Effect {
    Fade(Filter),
    Shader(Box<Shader>),
}

/// One of the effects that come with Wallpaper Engine.
struct Shader {
    vertex: ID3D11VertexShader,
    geometry: Option<ID3D11GeometryShader>,
    pixel: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    constants: ID3D11Buffer,
    vertices: ID3D11Buffer,
    count: u32,
    samplers: [Option<ID3D11SamplerState>; 2],
    blending: ID3D11BlendState,
    culling: ID3D11RasterizerState,
    /// Noise and clouds.
    textures: [Option<Texture>; 2],
    chance: [f32; 3],
}

/// What the shaders know, in the order in which they have it.
#[derive(Clone, Copy)]
#[repr(C)]
struct Constants {
    progress: f32,
    chance: [f32; 3],
    aspect: f32,
    size: [f32; 2],
    unused: f32,
    view: [[f32; 4]; 4],
    view_inverse: [[f32; 4]; 4],
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
struct Vertex {
    position: [f32; 3],
    place: [f32; 2],
    center: [f32; 3],
    normal: [f32; 3],
}

impl Leave {
    pub fn new(gpu: &Gpu, picture: &Surface, transition: &Transition, folders: &Folders) -> Result<Self> {
        let failed = |error: windows::core::Error| format!("the transition cannot be shown: {error}");
        let size = [picture.width, picture.height];
        // Some effects blur the picture with its smaller sizes.
        let copy = gpu.surface(size[0], size[1], FORMAT, true).map_err(failed)?;
        unsafe {
            gpu.context.CopySubresourceRegion(&copy.texture, 0, 0, 0, 0, &picture.texture, 0, None);
            gpu.context.GenerateMips(&copy.view);
        }
        let shader = match transition.effect {
            FADE => None,
            // Without the files of Wallpaper Engine there is only the simplest effect.
            effect => Shader::new(gpu, effect, folders, size).ok(),
        };
        let effect = match shader {
            Some(shader) => Effect::Shader(Box::new(shader)),
            None => Effect::Fade(Filter::new(gpu, FADE_SHADER, 16, folders.cache.as_ref())?),
        };
        let screen = Screen::new(gpu, size, true)?;
        Ok(Self { gpu: gpu.clone(), picture: copy, screen, effect, seconds: transition.seconds })
    }

    /// Shows the transition, and returns when there is nothing left to see. `begin` is called as soon as the first
    /// picture is on the screen, so that there is never a gap before it.
    pub fn run(&self, stage: &Stage, refresh: f64, begin: impl FnOnce()) -> Result<()> {
        let failed = |error: windows::core::Error| format!("the transition cannot be shown: {error}");
        self.draw(0.0, self.screen.surface())?;
        self.screen.present()?;
        stage.set_content(Some(&self.screen.content()))?;
        begin();
        let mut pace = Pace::new(120.0_f64.min(refresh), refresh).map_err(failed)?;
        let start = Instant::now();
        pace.start();
        loop {
            if super::wait(&[pace.timer()]).is_none() {
                continue;
            }
            pace.next(None);
            let progress = start.elapsed().as_secs_f32() / self.seconds;
            if progress >= 1.0 || !stage.follow() {
                return Ok(());
            }
            self.draw(progress, self.screen.surface())?;
            self.screen.present()?;
        }
    }

    /// Whether the effect could not be loaded, so that the picture only fades away.
    pub fn is_plain(&self) -> bool {
        matches!(self.effect, Effect::Fade(_))
    }

    pub fn draw(&self, progress: f32, to: &Surface) -> Result<()> {
        match &self.effect {
            Effect::Fade(filter) => filter.draw(to, &[Some(self.picture.view.clone())], &[1.0 - progress]),
            Effect::Shader(shader) => shader.draw(&self.gpu, &self.picture, progress, to),
        }
    }
}

impl Shader {
    fn new(gpu: &Gpu, effect: usize, folders: &Folders, [width, height]: [u32; 2]) -> Result<Self> {
        let failed = |error: windows::core::Error| format!("the transition cannot be shown: {error}");
        let load = |kind: Kind, extension: &str| {
            let file = folders.assets.join("shaders/HLSL/dx11playlisttransition").with_extension(extension);
            let text = std::fs::read_to_string(&file).map_err(|error| format!("{}: {error}", file.display()))?;
            compile(&format!("#define FADEEFFECT {effect}\n{text}"), kind, folders.cache.as_ref())
        };
        let vertex = load(Kind::Vertex, "vert")?;
        let geometry = if effect == BRICKS { Some(load(Kind::Geometry, "geom")?) } else { None };
        let pixel = load(Kind::Pixel, "frag")?;
        let aspect = width as f32 / height as f32;
        let mut now = 0;
        _ = unsafe { QueryPerformanceCounter(&mut now) };
        let mut chance = Chance(now as u64);
        let vertices = match effect {
            // The geometry shader makes all bricks out of one point.
            BRICKS => vec![Vertex::flat(0.0, 0.0)],
            GLASS => shards(aspect, &mut chance),
            _ => [[-1.0, 1.0], [1.0, 1.0], [-1.0, -1.0], [1.0, 1.0], [1.0, -1.0], [-1.0, -1.0]]
                .map(|[x, y]| Vertex::flat(x, y))
                .to_vec(),
        };
        let device = &gpu.device;
        let element = |name, index, format, offset| D3D11_INPUT_ELEMENT_DESC {
            SemanticName: name,
            SemanticIndex: index,
            Format: format,
            AlignedByteOffset: offset,
            ..Default::default()
        };
        let elements = [
            element(s!("POSITION"), 0, DXGI_FORMAT_R32G32B32_FLOAT, 0),
            element(s!("TEXCOORD"), 0, DXGI_FORMAT_R32G32_FLOAT, 12),
            element(s!("TEXCOORD"), 1, DXGI_FORMAT_R32G32B32_FLOAT, 20),
            element(s!("NORMAL"), 0, DXGI_FORMAT_R32G32B32_FLOAT, 32),
        ];
        let sampler = |address| {
            let description = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: address,
                AddressV: address,
                AddressW: address,
                MaxLOD: D3D11_FLOAT32_MAX,
                ..Default::default()
            };
            made(|state| unsafe { device.CreateSamplerState(&description, Some(state)) }).map(Some)
        };
        // Pieces of glass can lie on top of each other.
        let mut blending = D3D11_BLEND_DESC::default();
        blending.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let culling =
            D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, ..Default::default() };
        let texture = |name: &str| Texture::load(gpu, &folders.assets.join("materials/util").join(name)).ok();
        let mut create = || unsafe {
            Ok(Self {
                vertex: made(|shader| device.CreateVertexShader(&vertex.code, None, Some(shader)))?,
                geometry: match &geometry {
                    Some(code) => Some(made(|shader| device.CreateGeometryShader(&code.code, None, Some(shader)))?),
                    None => None,
                },
                pixel: made(|shader| device.CreatePixelShader(&pixel.code, None, Some(shader)))?,
                layout: made(|layout| device.CreateInputLayout(&elements, &vertex.code, Some(layout)))?,
                constants: gpu.changing_buffer(D3D11_BIND_CONSTANT_BUFFER, size_of::<Constants>())?,
                vertices: gpu.buffer(D3D11_BIND_VERTEX_BUFFER, bytes(&vertices))?,
                count: vertices.len() as u32,
                samplers: [sampler(D3D11_TEXTURE_ADDRESS_CLAMP)?, sampler(D3D11_TEXTURE_ADDRESS_WRAP)?],
                blending: made(|state| device.CreateBlendState(&blending, Some(state)))?,
                culling: made(|state| device.CreateRasterizerState(&culling, Some(state)))?,
                textures: [texture("noise.tex"), texture("clouds_256.tex")],
                chance: [chance.next(), chance.next(), chance.next()],
            })
        };
        create().map_err(failed)
    }

    fn draw(&self, gpu: &Gpu, picture: &Surface, progress: f32, to: &Surface) -> Result<()> {
        let (width, height) = (to.width as f32, to.height as f32);
        let aspect = width / height;
        // The camera looks at the glass from the front. What is farther away than the glass gets smaller.
        let (depth, middle) = (-0.4, 0.5);
        let view =
            [[1.0 / aspect, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 0.0, depth], [0.0, 0.0, middle, 1.0]];
        let constants = Constants {
            progress,
            chance: self.chance,
            aspect,
            size: [width, height],
            unused: 0.0,
            view: transposed(view),
            view_inverse: Default::default(),
        };
        gpu.fill(&self.constants, bytes(&[constants])).map_err(|error| error.to_string())?;
        let viewport = D3D11_VIEWPORT { Width: width, Height: height, MaxDepth: 1.0, ..Default::default() };
        let view = |texture: &Option<Texture>| texture.as_ref().and_then(|texture| texture.view(0)).cloned();
        let inputs = [Some(picture.view.clone()), view(&self.textures[0]), view(&self.textures[1])];
        let constants = [Some(self.constants.clone())];
        let topology = match self.geometry {
            Some(_) => D3D11_PRIMITIVE_TOPOLOGY_POINTLIST,
            None => D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
        };
        let context = &gpu.context;
        unsafe {
            unbind(context, 16);
            context.ClearRenderTargetView(&to.target, &[0.0; 4]);
            context.OMSetRenderTargets(Some(&[Some(to.target.clone())]), None);
            context.OMSetBlendState(&self.blending, None, u32::MAX);
            context.OMSetDepthStencilState(None, 0);
            context.RSSetViewports(Some(&[viewport]));
            context.RSSetState(&self.culling);
            context.IASetInputLayout(&self.layout);
            context.IASetPrimitiveTopology(topology);
            let (stride, offset) = (size_of::<Vertex>() as u32, 0);
            context.IASetVertexBuffers(0, 1, Some(&Some(self.vertices.clone())), Some(&stride), Some(&offset));
            context.VSSetShader(&self.vertex, None);
            context.VSSetConstantBuffers(0, Some(&constants));
            context.GSSetShader(self.geometry.as_ref(), None);
            context.GSSetConstantBuffers(0, Some(&constants));
            context.PSSetShader(&self.pixel, None);
            context.PSSetConstantBuffers(0, Some(&constants));
            context.PSSetShaderResources(0, Some(&inputs));
            context.PSSetSamplers(0, Some(&self.samplers));
            context.Draw(self.count, 0);
            unbind(context, inputs.len());
            context.GSSetShader(None, None);
        }
        Ok(())
    }
}

fn transposed(matrix: [[f32; 4]; 4]) -> [[f32; 4]; 4] {
    std::array::from_fn(|row| std::array::from_fn(|column| matrix[column][row]))
}

/// The memory of plain numbers.
fn bytes<T: Copy>(values: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(values.as_ptr().cast(), size_of_val(values)) }
}

/// Random numbers from 0 to 1. This is SplitMix64.
struct Chance(u64);

impl Chance {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mixed = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d049bb133111eb);
        ((mixed ^ (mixed >> 31)) >> 40) as f32 / (1 << 24) as f32
    }
}

impl Vertex {
    /// A corner of a flat picture, with places from -1 to 1.
    fn flat(x: f32, y: f32) -> Self {
        let place = [x * 0.5 + 0.5, 0.5 - y * 0.5];
        Self { position: [x, y, 0.0], place, center: [0.0; 3], normal: [0.0, 0.0, 1.0] }
    }
}

/// Breaks a pane of glass into pieces. Each piece is everything that is nearer to its center than to any other.
fn shards(aspect: f32, chance: &mut Chance) -> Vec<Vertex> {
    const ACROSS: usize = 11;
    const DOWN: usize = 7;
    /// How thick the glass is.
    const DEPTH: f32 = 0.02;
    let centers: Vec<[f32; 2]> = (0..ACROSS * DOWN)
        .map(|index| {
            let (x, y) = ((index % ACROSS) as f32, (index / ACROSS) as f32);
            let x = (x + 0.1 + 0.8 * chance.next()) / ACROSS as f32;
            let y = (y + 0.1 + 0.8 * chance.next()) / DOWN as f32;
            [(x * 2.0 - 1.0) * aspect, y * 2.0 - 1.0]
        })
        .collect();
    let mut vertices = Vec::new();
    for (index, &center) in centers.iter().enumerate() {
        let mut corners = vec![[-aspect, -1.0], [aspect, -1.0], [aspect, 1.0], [-aspect, 1.0]];
        for (_, &other) in centers.iter().enumerate().filter(|(other, _)| *other != index) {
            corners = nearer(&corners, center, other);
        }
        let vertex = |[x, y]: [f32; 2], z: f32, normal: [f32; 3]| Vertex {
            position: [x, y, z],
            center: [center[0], center[1], 0.0],
            normal,
            ..Vertex::flat(x / aspect, y)
        };
        for (corner, &from) in corners.iter().enumerate() {
            let to = corners[(corner + 1) % corners.len()];
            let side = [to[1] - from[1], from[0] - to[0]];
            let length = side[0].hypot(side[1]).max(1e-6);
            let normal = [side[0] / length, side[1] / length, 0.0];
            let [a, b] = [vertex(from, -DEPTH, normal), vertex(to, -DEPTH, normal)];
            let [c, d] = [vertex(from, 0.0, normal), vertex(to, 0.0, normal)];
            vertices.extend([a, b, c, c, b, d]);
        }
        for corner in 1..corners.len().saturating_sub(1) {
            let front = [corners[0], corners[corner], corners[corner + 1]];
            vertices.extend(front.map(|corner| vertex(corner, 0.0, [0.0, 0.0, 1.0])));
        }
    }
    vertices
}

/// Cuts off the part of a shape that is nearer to `other` than to `center`.
fn nearer(corners: &[[f32; 2]], center: [f32; 2], other: [f32; 2]) -> Vec<[f32; 2]> {
    let away = [other[0] - center[0], other[1] - center[1]];
    let middle = [(other[0] + center[0]) / 2.0, (other[1] + center[1]) / 2.0];
    let beyond = |[x, y]: [f32; 2]| (x - middle[0]) * away[0] + (y - middle[1]) * away[1];
    let mut kept = Vec::with_capacity(corners.len() + 1);
    for (index, &from) in corners.iter().enumerate() {
        let to = corners[(index + 1) % corners.len()];
        let (start, end) = (beyond(from), beyond(to));
        if start <= 0.0 {
            kept.push(from);
        }
        if (start < 0.0 && end > 0.0) || (start > 0.0 && end < 0.0) {
            let part = start / (start - end);
            kept.push([from[0] + (to[0] - from[0]) * part, from[1] + (to[1] - from[1]) * part]);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breaks_glass_without_gaps() {
        let aspect = 1.6;
        let vertices = shards(aspect, &mut Chance(7));
        let front = vertices.chunks(3).filter(|corners| corners.iter().all(|corner| corner.normal[2] == 1.0));
        let area = |corners: &[Vertex]| {
            let [a, b, c] = [0, 1, 2].map(|index| corners[index].position);
            ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])) / 2.0
        };
        let sum: f32 = front.map(area).sum();
        assert!((sum - 4.0 * aspect).abs() < 0.001, "{sum}");
    }

    #[test]
    fn gives_random_numbers() {
        let mut chance = Chance(1);
        let numbers: Vec<_> = (0..1000).map(|_| chance.next()).collect();
        let mean = numbers.iter().sum::<f32>() / 1000.0;
        assert!((0.45..0.55).contains(&mean) && numbers.iter().all(|number| (0.0..1.0).contains(number)));
    }
}
