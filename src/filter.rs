//! Works on whole pictures: puts one into another, and changes its colors on the way.

use crate::Result;
use crate::builtin::{Builtin, Colors};
use crate::gpu::{Gpu, Surface, made, unbind};
use crate::scene::render::texture::Texture;
use crate::scene::shader::compile::compile;
use crate::scene::shader::translate::Stage;
use std::path::{Path, PathBuf};
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;

/// One triangle that is large enough for the whole picture. `place` goes from 0 to 1 over the picture.
const EVERYTHING: &str = "
void main(uint corner : SV_VertexID, out float4 position : SV_Position, out float2 place : TEXCOORD0) {
    place = float2(corner & 1, corner >> 1) * 2;
    position = float4(place.x * 2 - 1, 1 - place.y * 2, 0, 1);
}";

/// The brightness, the contrast, the saturation and the hue work in the same order as in Wallpaper Engine.
const PAINT: &str = "
float4 g_Part;   // The left, top, right and bottom edge of what is shown of the picture.
float4 g_Bars;   // The color around the picture.
float4 g_Params;
float g_Amount;
Texture2D g_Picture : register(t0);
Texture3D g_Table : register(t1);
SamplerState g_Smooth : register(s0);

float4 main(float4 position : SV_Position, float2 place : TEXCOORD0) : SV_Target {
    float2 at = lerp(g_Part.xy, g_Part.zw, place);
    float3 color = g_Picture.Sample(g_Smooth, at).rgb;
    if (any(at < 0) || any(at > 1))
        color = g_Bars.rgb;
    if (any(g_Params != float4(1, 1, 1, 0))) {
        color = lerp(0.5, color, g_Params.y);
        float most = max(color.r, max(color.g, color.b)), least = min(color.r, min(color.g, color.b));
        float range = most - least, hue = 0;
        if (range > 0) {
            if (most == color.r) hue = (color.g - color.b) / range;
            else if (most == color.g) hue = (color.b - color.r) / range + 2;
            else hue = (color.r - color.g) / range + 4;
        }
        float strength = most > 0 ? range / most * g_Params.z : 0;
        float3 wheel = saturate(abs(frac(hue / 6 + g_Params.w + float3(0, 2, 1) / 3) * 6 - 3) - 1);
        color = most * g_Params.x * lerp(1, wheel, saturate(strength));
    }
    if (g_Amount > 0)
        color = lerp(color, g_Table.Sample(g_Smooth, color).rgb, g_Amount);
    return float4(color, 1);
}";

/// A shader that is run for each pixel of a picture.
pub struct Filter {
    gpu: Gpu,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    constants: ID3D11Buffer,
    /// The first one stops at the edges of a picture, and the second one starts again on the other side.
    samplers: [Option<ID3D11SamplerState>; 2],
    culling: ID3D11RasterizerState,
}

impl Filter {
    /// Compiles a shader. Its constants take `size` bytes.
    pub fn new(gpu: &Gpu, hlsl: &str, size: usize, cache: Option<&PathBuf>) -> Result<Self> {
        let failed = |error: windows::core::Error| format!("the graphics card does not take a shader: {error}");
        let vertex = compile(EVERYTHING, Stage::Vertex, cache)?;
        let pixel = compile(hlsl, Stage::Pixel, cache)?;
        let device = &gpu.device;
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
        let culling =
            D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, ..Default::default() };
        let create = || {
            Ok(Self {
                gpu: gpu.clone(),
                vertex: made(|shader| unsafe { device.CreateVertexShader(&vertex.code, None, Some(shader)) })?,
                pixel: made(|shader| unsafe { device.CreatePixelShader(&pixel.code, None, Some(shader)) })?,
                constants: gpu.changing_buffer(D3D11_BIND_CONSTANT_BUFFER, size)?,
                samplers: [sampler(D3D11_TEXTURE_ADDRESS_CLAMP)?, sampler(D3D11_TEXTURE_ADDRESS_WRAP)?],
                culling: made(|state| unsafe { device.CreateRasterizerState(&culling, Some(state)) })?,
            })
        };
        create().map_err(failed)
    }

    pub fn draw(&self, to: &Surface, inputs: &[Option<ID3D11ShaderResourceView>], constants: &[f32]) -> Result<()> {
        let bytes: Vec<u8> = constants.iter().flat_map(|number| number.to_le_bytes()).collect();
        self.gpu.fill(&self.constants, &bytes).map_err(|error| error.to_string())?;
        let (width, height) = (to.width as f32, to.height as f32);
        let viewport = D3D11_VIEWPORT { Width: width, Height: height, MaxDepth: 1.0, ..Default::default() };
        let context = &self.gpu.context;
        unsafe {
            unbind(context, 16);
            context.OMSetRenderTargets(Some(&[Some(to.target.clone())]), None);
            context.OMSetBlendState(None, None, u32::MAX);
            context.OMSetDepthStencilState(None, 0);
            context.RSSetViewports(Some(&[viewport]));
            context.RSSetState(&self.culling);
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.GSSetShader(None, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            context.PSSetShaderResources(0, Some(inputs));
            context.PSSetSamplers(0, Some(&self.samplers));
            context.Draw(3, 0);
            unbind(context, inputs.len());
        }
        Ok(())
    }
}

/// Puts a picture on the screen in the way that the user likes: which part of it, and in which colors.
pub struct Paint {
    filter: Filter,
    /// The folder with the files of Wallpaper Engine, which has the tables for colors.
    assets: PathBuf,
    /// The name of the table, and the table itself if there is one with this name.
    table: (String, Option<Texture>),
}

impl Paint {
    pub fn new(gpu: &Gpu, assets: &Path, cache: Option<&PathBuf>) -> Result<Self> {
        let filter = Filter::new(gpu, PAINT, 64, cache)?;
        Ok(Self { filter, assets: assets.to_owned(), table: Default::default() })
    }

    /// Draws a picture that fits already, and only changes its colors.
    pub fn recolor(&mut self, picture: &Surface, colors: &Colors, to: &Surface) -> Result<()> {
        self.draw(&picture.view, [0.0, 0.0, 1.0, 1.0], [0.0; 3], colors, to)
    }

    /// Draws the part of a picture that the screen shows.
    pub fn fit(
        &mut self,
        picture: &ID3D11ShaderResourceView,
        size: [f32; 2],
        builtin: &Builtin,
        to: &Surface,
    ) -> Result<()> {
        let [left, bottom, right, top] = builtin.fit.edges(size, [to.width as f32, to.height as f32]);
        let part = [left / size[0], 1.0 - top / size[1], right / size[0], 1.0 - bottom / size[1]];
        self.draw(picture, part, builtin.bars, &builtin.colors, to)
    }

    fn draw(
        &mut self,
        picture: &ID3D11ShaderResourceView,
        part: [f32; 4],
        [red, green, blue]: [f32; 3],
        colors: &Colors,
        to: &Surface,
    ) -> Result<()> {
        if self.table.0 != colors.table {
            let file = self.assets.join(format!("materials/lut/{}.tex", colors.table));
            let table = if colors.table.is_empty() { None } else { Texture::load(&self.filter.gpu, &file).ok() };
            self.table = (colors.table.clone(), table);
        }
        let table = self.table.1.as_ref().and_then(|table| table.view(0));
        let amount = if table.is_some() { colors.amount } else { 0.0 };
        let mut constants = Vec::from(part);
        constants.extend([red, green, blue, 1.0]);
        constants.extend(colors.params);
        constants.extend([amount, 0.0, 0.0, 0.0]);
        self.filter.draw(to, &[Some(picture.clone()), table.cloned()], &constants)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::Pixels;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;

    /// Paints a single pixel.
    fn painted(color: [u8; 4], colors: &Colors) -> [u8; 4] {
        let gpu = Gpu::new().unwrap();
        let level = Pixels { data: &color, pitch: 4, slice: 4 };
        let picture = gpu.texture(1, 1, DXGI_FORMAT_R8G8B8A8_UNORM, &[level]).unwrap();
        let to = gpu.surface(1, 1, DXGI_FORMAT_R8G8B8A8_UNORM, false).unwrap();
        let mut paint = Paint::new(&gpu, Path::new("nowhere"), None).unwrap();
        paint.draw(&picture, [0.0, 0.0, 1.0, 1.0], [0.0; 3], colors, &to).unwrap();
        gpu.read(&to).unwrap()[..].try_into().unwrap()
    }

    #[test]
    fn changes_colors() {
        let change = |params| Colors { params, ..Colors::default() };
        assert_eq!(painted([200, 100, 50, 255], &Colors::default()), [200, 100, 50, 255]);
        // A third of a turn makes green out of red.
        assert_eq!(painted([200, 100, 50, 255], &change([1.0, 1.0, 1.0, 1.0 / 3.0])), [50, 200, 100, 255]);
        assert_eq!(painted([200, 100, 50, 255], &change([0.5, 1.0, 1.0, 0.0])), [100, 50, 25, 255]);
        assert_eq!(painted([200, 100, 50, 255], &change([1.0, 1.0, 0.0, 0.0])), [200, 200, 200, 255]);
        let [red, ..] = painted([200, 100, 50, 255], &change([1.0, 0.5, 1.0, 0.0]));
        assert!(red.abs_diff(164) <= 1, "{red}");
    }
}
