//! Brings pixels to the graphics card.
//!
//! Direct3D would also take all pixels of a texture at once. But then the driver copies them to memory of its own until
//! the graphics card has fetched them, and it does not free that memory again for a long time. With a few large
//! textures that is several hundred megabytes. Here they go in small portions through a strip that is used again and
//! again, which is even faster.

use crate::gpu::{Gpu, Pixels, made};
use std::sync::{Mutex, PoisonError};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Result;

/// How large a strip is.
const BYTES: usize = 4 << 20;

/// The strips that exist already. There is one for each format, because Direct3D does not convert them.
#[derive(Default)]
pub struct Strips(Mutex<Vec<Strip>>);

struct Strip {
    texture: ID3D11Texture2D,
    format: DXGI_FORMAT,
    width: u32,
    /// How many rows of blocks it has.
    rows: u32,
}

/// The smallest part of a picture that can be on its own.
pub struct Block {
    /// How many pixels it is wide and high.
    pub side: u32,
    pub bytes: usize,
}

impl Block {
    pub fn of(format: DXGI_FORMAT) -> Self {
        let (side, bytes) = match format {
            DXGI_FORMAT_BC1_UNORM => (4, 8),
            DXGI_FORMAT_BC2_UNORM | DXGI_FORMAT_BC3_UNORM | DXGI_FORMAT_BC7_UNORM => (4, 16),
            DXGI_FORMAT_R8_UNORM => (1, 1),
            DXGI_FORMAT_R8G8_UNORM | DXGI_FORMAT_R16_FLOAT => (1, 2),
            DXGI_FORMAT_R16G16B16A16_FLOAT => (1, 8),
            _ => (1, 4),
        };
        Self { side, bytes }
    }
}

impl Strips {
    /// Fills the levels of a texture, from the largest one on. Any thread can do this.
    pub fn bring(
        &self,
        gpu: &Gpu,
        to: &ID3D11Texture2D,
        size: [u32; 2],
        format: DXGI_FORMAT,
        levels: &[Pixels],
    ) -> Result<()> {
        let Block { side, bytes } = Block::of(format);
        let blocks = |length: u32, level: usize| (length >> level).max(1).div_ceil(side);
        let length = |level: usize| blocks(size[0], level) as usize * bytes;
        for (level, pixels) in levels.iter().enumerate() {
            let last = (blocks(size[1], level) as usize - 1) * pixels.pitch;
            if pixels.data.len() < last + length(level) {
                return Err(E_INVALIDARG.into());
            }
        }

        let mut strips = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let index = match strips.iter().position(|strip| strip.format == format && strip.width >= size[0]) {
            Some(index) => index,
            None => {
                strips.retain(|strip| strip.format != format);
                strips.push(Strip::new(&gpu.device, size[0], format)?);
                strips.len() - 1
            }
        };
        let strip = &strips[index];
        let rows = |level: usize| (0..blocks(size[1], level)).map(move |row| (level, row));
        let rows: Vec<_> = (0..levels.len()).flat_map(rows).collect();
        for rows in rows.chunks(strip.rows as usize) {
            let mut memory = D3D11_MAPPED_SUBRESOURCE::default();
            // This waits until the graphics card has fetched what was there before.
            unsafe { gpu.context.Map(&strip.texture, 0, D3D11_MAP_WRITE, 0, Some(&mut memory))? };
            for (index, &(level, row)) in rows.iter().enumerate() {
                let from = &levels[level].data[row as usize * levels[level].pitch..][..length(level)];
                unsafe {
                    let to = memory.pData.cast::<u8>().add(index * memory.RowPitch as usize);
                    std::ptr::copy_nonoverlapping(from.as_ptr(), to, from.len());
                }
            }
            unsafe { gpu.context.Unmap(&strip.texture, 0) };
            let mut top = 0;
            for piece in rows.chunk_by(|one, next| one.0 == next.0) {
                let (level, row) = piece[0];
                let (right, bottom) = (blocks(size[0], level) * side, top + piece.len() as u32 * side);
                let area = D3D11_BOX { left: 0, top, front: 0, right, bottom, back: 1 };
                let (level, place) = (level as u32, row * side);
                unsafe {
                    gpu.context.CopySubresourceRegion(to, level, 0, place, 0, &strip.texture, 0, Some(&area));
                }
                top = bottom;
            }
        }
        Ok(())
    }

    /// Frees all strips.
    pub fn clear(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }
}

impl Strip {
    fn new(device: &ID3D11Device, width: u32, format: DXGI_FORMAT) -> Result<Self> {
        let Block { side, bytes } = Block::of(format);
        // Most textures are not wider than this.
        let width = width.max(4096).next_multiple_of(side);
        let rows = (BYTES / ((width / side) as usize * bytes)).max(16) as u32;
        let description = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: rows * side,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            MiscFlags: 0,
        };
        let texture = made(|texture| unsafe { device.CreateTexture2D(&description, None, Some(texture)) })?;
        Ok(Self { texture, format, width, rows })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brings_all_pixels() {
        let gpu = Gpu::new().unwrap();
        // More than fits on a strip, with rows that have a gap between them.
        let [width, height] = [4099, 517];
        let pitch = width as usize * 4 + 12;
        let data: Vec<u8> = (0..pitch * height as usize).map(|index| (index * 31 % 251) as u8).collect();
        let surface = gpu.surface(width, height, DXGI_FORMAT_R8G8B8A8_UNORM, false).unwrap();
        gpu.write(&surface, &Pixels { data: &data, pitch, slice: 0 }).unwrap();
        let rows = data.chunks(pitch).flat_map(|row| &row[..width as usize * 4]);
        assert!(gpu.read(&surface).unwrap().iter().eq(rows));
        let short = Pixels { data: &data[..pitch * 516], pitch, slice: 0 };
        assert!(gpu.write(&surface, &short).is_err());
    }

    #[test]
    fn brings_all_levels() {
        let gpu = Gpu::new().unwrap();
        // Four blocks in the first level, and one in each of the others.
        let blocks: Vec<Vec<u8>> = [4, 1, 1, 1].map(|count| vec![0; count * 8]).to_vec();
        let mut levels: Vec<_> = blocks.iter().map(|data| Pixels { data, pitch: 16, slice: 0 }).collect();
        assert!(gpu.texture(8, 8, DXGI_FORMAT_BC1_UNORM, &levels).is_ok());
        levels.insert(0, Pixels { data: &blocks[0], pitch: 16, slice: 0 });
        assert!(gpu.texture(16, 16, DXGI_FORMAT_BC1_UNORM, &levels).is_err());
        gpu.tidy();
    }
}
