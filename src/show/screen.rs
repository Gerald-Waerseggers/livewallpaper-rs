//! The pictures on their way from the graphics card to the windows.

use crate::Result;
use crate::gpu::{Gpu, Surface};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{IUnknown, Interface};

/// The format of all pictures that are shown.
pub const FORMAT: DXGI_FORMAT = DXGI_FORMAT_R8G8B8A8_UNORM;

pub struct Screen {
    swap: IDXGISwapChain1,
    /// The next picture. It is always the same surface for Direct3D, although there are two that take turns.
    surface: Surface,
}

impl Screen {
    /// `see_through` pictures show what is behind them where they are not opaque.
    pub fn new(gpu: &Gpu, size: [u32; 2], see_through: bool) -> Result<Self> {
        let create = || unsafe {
            let device: IDXGIDevice1 = gpu.device.cast()?;
            let factory: IDXGIFactory2 = device.GetAdapter()?.GetParent()?;
            let description = DXGI_SWAP_CHAIN_DESC1 {
                Width: size[0],
                Height: size[1],
                Format: FORMAT,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT | DXGI_USAGE_SHADER_INPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: if see_through { DXGI_ALPHA_MODE_PREMULTIPLIED } else { DXGI_ALPHA_MODE_IGNORE },
                ..Default::default()
            };
            let swap = factory.CreateSwapChainForComposition(&gpu.device, &description, None)?;
            device.SetMaximumFrameLatency(1)?;
            let surface = gpu.surface_of(swap.GetBuffer::<ID3D11Texture2D>(0)?)?;
            Ok(Self { swap, surface })
        };
        create().map_err(|error: windows::core::Error| format!("the picture cannot be shown: {error}"))
    }

    /// What the windows have to show.
    pub fn content(&self) -> IUnknown {
        self.swap.clone().into()
    }

    /// What to draw to.
    pub fn surface(&self) -> &Surface {
        &self.surface
    }

    /// Shows what has been drawn. After this the surface has to be drawn completely again.
    pub fn present(&self) -> Result<()> {
        let result = unsafe { self.swap.Present(0, DXGI_PRESENT::default()) };
        result.ok().map_err(|error| format!("the picture cannot be shown: {error}"))
    }
}
