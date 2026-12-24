//! The graphics card: a Direct3D 11 device and the few kinds of things that are made with it.

use crate::upload::{Block, Strips};
use std::mem::ManuallyDrop;
use std::sync::Arc;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Interface, Result};

#[derive(Clone)]
pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    strips: Arc<Strips>,
}

/// A picture on the graphics card that can be drawn to and read from.
#[derive(Clone)]
pub struct Surface {
    pub texture: ID3D11Texture2D,
    pub view: ID3D11ShaderResourceView,
    pub target: ID3D11RenderTargetView,
    pub width: u32,
    pub height: u32,
    pub format: DXGI_FORMAT,
    pub mips: u32,
}

/// The pixels of one level of a texture.
pub struct Pixels<'a> {
    pub data: &'a [u8],
    /// The bytes in one row of pixels, or of blocks for compressed formats.
    pub pitch: usize,
    /// The bytes in one slice of a texture with three dimensions.
    pub slice: usize,
}

/// Waits for the function to fill in the thing that it makes.
pub fn made<T>(make: impl FnOnce(*mut Option<T>) -> Result<()>) -> Result<T> {
    let mut thing = None;
    make(&mut thing)?;
    thing.ok_or_else(windows::core::Error::empty)
}

impl Gpu {
    pub fn new() -> Result<Self> {
        // Video needs a device that can decode it. A device without that is good enough for everything else.
        let video = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
        Self::with(D3D_DRIVER_TYPE_HARDWARE, video)
            .or_else(|_| Self::with(D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_BGRA_SUPPORT))
            .or_else(|_| Self::with(D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT))
    }

    fn with(
        kind: windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE,
        flags: D3D11_CREATE_DEVICE_FLAG,
    ) -> Result<Self> {
        let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        let mut context = None;
        let device = made(|device| unsafe {
            let (context, levels) = (Some(&raw mut context), Some(&levels[..]));
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                flags,
                levels,
                D3D11_SDK_VERSION,
                Some(device),
                None,
                context,
            )
        })?;
        let context = context.ok_or_else(windows::core::Error::empty)?;
        // Media Foundation uses the device from threads of its own.
        let _ = unsafe { context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true) };
        Ok(Self { device, context, strips: Arc::default() })
    }

    pub fn surface(&self, width: u32, height: u32, format: DXGI_FORMAT, mipmapped: bool) -> Result<Surface> {
        let (width, height) = (width.max(1), height.max(1));
        let mips = if mipmapped { u32::BITS - width.max(height).leading_zeros() } else { 1 };
        let flags = if mipmapped { D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32 } else { 0 };
        let description = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: mips,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: flags,
        };
        let texture = made(|texture| unsafe { self.device.CreateTexture2D(&description, None, Some(texture)) })?;
        self.surface_of(texture)
    }

    /// Makes a texture that exists already, such as the next picture for the screen, ready to draw to.
    pub fn surface_of(&self, texture: ID3D11Texture2D) -> Result<Surface> {
        let mut description = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut description) };
        let target = made(|target| unsafe { self.device.CreateRenderTargetView(&texture, None, Some(target)) })?;
        let view = made(|view| unsafe { self.device.CreateShaderResourceView(&texture, None, Some(view)) })?;
        let (width, height, format) = (description.Width, description.Height, description.Format);
        Ok(Surface { texture, view, target, width, height, format, mips: description.MipLevels })
    }

    /// A buffer for finding out what is in front. Only the scenes with depth need one.
    pub fn depth(&self, width: u32, height: u32) -> Result<ID3D11DepthStencilView> {
        let description = D3D11_TEXTURE2D_DESC {
            Width: width.max(1),
            Height: height.max(1),
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_D32_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_DEPTH_STENCIL.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let texture = made(|texture| unsafe { self.device.CreateTexture2D(&description, None, Some(texture)) })?;
        made(|view| unsafe { self.device.CreateDepthStencilView(&texture, None, Some(view)) })
    }

    /// Makes a texture from the pixels of all its levels.
    pub fn texture(
        &self,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
        levels: &[Pixels],
    ) -> Result<ID3D11ShaderResourceView> {
        let description = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: levels.len() as u32,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let texture = made(|texture| unsafe { self.device.CreateTexture2D(&description, None, Some(texture)) })?;
        self.strips.bring(self, &texture, [width, height], format, levels)?;
        made(|view| unsafe { self.device.CreateShaderResourceView(&texture, None, Some(view)) })
    }

    /// Replaces the largest level of a surface.
    pub fn write(&self, surface: &Surface, pixels: &Pixels) -> Result<()> {
        let Surface { texture, width, height, format, .. } = surface;
        self.strips.bring(self, texture, [*width, *height], *format, std::slice::from_ref(pixels))
    }

    /// Frees what is only there to make textures, when no more of them are needed for a while.
    pub fn tidy(&self) {
        self.strips.clear();
    }

    /// Makes a texture with three dimensions, which is how colors are looked up by their red, green and blue.
    pub fn cube(&self, size: [u32; 3], format: DXGI_FORMAT, pixels: &Pixels) -> Result<ID3D11ShaderResourceView> {
        let [width, height, depth] = size;
        let description = D3D11_TEXTURE3D_DESC {
            Width: width,
            Height: height,
            Depth: depth,
            MipLevels: 1,
            Format: format,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.data.as_ptr().cast(),
            SysMemPitch: pixels.pitch as u32,
            SysMemSlicePitch: pixels.slice as u32,
        };
        let texture = made(|texture| unsafe { self.device.CreateTexture3D(&description, Some(&data), Some(texture)) })?;
        made(|view| unsafe { self.device.CreateShaderResourceView(&texture, None, Some(view)) })
    }

    /// A buffer with contents that never change.
    pub fn buffer(&self, kind: D3D11_BIND_FLAG, data: &[u8]) -> Result<ID3D11Buffer> {
        let description = D3D11_BUFFER_DESC {
            ByteWidth: data.len() as u32,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: kind.0 as u32,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: data.as_ptr().cast(), ..Default::default() };
        made(|buffer| unsafe { self.device.CreateBuffer(&description, Some(&data), Some(buffer)) })
    }

    /// A buffer that is filled again and again with [`Gpu::fill`].
    pub fn changing_buffer(&self, kind: D3D11_BIND_FLAG, size: usize) -> Result<ID3D11Buffer> {
        let description = D3D11_BUFFER_DESC {
            ByteWidth: size.next_multiple_of(16) as u32,
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: kind.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            ..Default::default()
        };
        made(|buffer| unsafe { self.device.CreateBuffer(&description, None, Some(buffer)) })
    }

    pub fn fill(&self, buffer: &ID3D11Buffer, data: &[u8]) -> Result<()> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context.Map(buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), mapped.pData.cast(), data.len());
            self.context.Unmap(buffer, 0);
        }
        Ok(())
    }

    /// Copies a surface back from the graphics card, row by row without gaps.
    pub fn read(&self, surface: &Surface) -> Result<Vec<u8>> {
        let mut description = D3D11_TEXTURE2D_DESC::default();
        unsafe { surface.texture.GetDesc(&mut description) };
        description.MipLevels = 1;
        description.Usage = D3D11_USAGE_STAGING;
        description.BindFlags = 0;
        description.MiscFlags = 0;
        description.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let copy = made(|copy| unsafe { self.device.CreateTexture2D(&description, None, Some(copy)) })?;
        let row = surface.width as usize * Block::of(surface.format).bytes;
        let mut pixels = Vec::with_capacity(row * surface.height as usize);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context.CopySubresourceRegion(&copy, 0, 0, 0, 0, &surface.texture, 0, None);
            self.context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            for index in 0..surface.height as usize {
                let start = mapped.pData.cast::<u8>().add(index * mapped.RowPitch as usize);
                pixels.extend_from_slice(std::slice::from_raw_parts(start, row));
            }
            self.context.Unmap(&copy, 0);
        }
        Ok(pixels)
    }
}

/// Makes sure that nothing keeps using a view after a pass.
pub fn unbind(context: &ID3D11DeviceContext, slots: usize) {
    const NOTHING: [Option<ID3D11ShaderResourceView>; 16] = [const { None }; 16];
    let nothing = ManuallyDrop::new(NOTHING);
    unsafe {
        context.PSSetShaderResources(0, Some(&nothing[..slots.min(16)]));
        context.VSSetShaderResources(0, Some(&nothing[..slots.min(16)]));
    }
}
