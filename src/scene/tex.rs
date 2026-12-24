//! Reads the textures of a scene.
//!
//! A `.tex` file starts with the marks `TEXV0005` and `TEXI0001` and a header: the pixel format, flags, the size of
//! the texture (often padded to a power of two) and the size of the picture inside it. `TEXB000x` is followed by the
//! pictures, each with its smaller copies (mipmaps). Their pixels are stored as they are, packed with LZ4, or as a
//! whole PNG, JPEG or MP4 file. Animated textures end with `TEXS000x` and the place of each frame in the pictures.

use super::reader::Reader;
use crate::Result;
use std::borrow::Cow;

/// The pixel formats, with the numbers that the files and the shaders use for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Format {
    Rgba8 = 0,
    Dxt5 = 4,
    Dxt3 = 6,
    Dxt1 = 7,
    Rg8 = 8,
    R8 = 9,
    Rg16f = 10,
    R16f = 11,
    Bc7 = 12,
    Rgb10a2 = 13,
    Rgba16f = 14,
    Rgb16f = 15,
}

impl Format {
    fn new(number: u32) -> Result<Self> {
        Ok(match number {
            0 => Self::Rgba8,
            4 => Self::Dxt5,
            6 => Self::Dxt3,
            7 => Self::Dxt1,
            8 => Self::Rg8,
            9 => Self::R8,
            10 => Self::Rg16f,
            11 => Self::R16f,
            12 => Self::Bc7,
            13 => Self::Rgb10a2,
            14 => Self::Rgba16f,
            15 => Self::Rgb16f,
            _ => return Err(format!("texture format {number} is not known")),
        })
    }

    /// The bytes in one pixel, or in one block of 4 x 4 pixels for the compressed formats.
    pub fn unit(self) -> usize {
        match self {
            Self::R8 => 1,
            Self::Rg8 | Self::R16f => 2,
            Self::Rgba8 | Self::Rg16f | Self::Rgb10a2 => 4,
            Self::Rgb16f => 6,
            Self::Rgba16f | Self::Dxt1 => 8,
            Self::Dxt5 | Self::Dxt3 | Self::Bc7 => 16,
        }
    }

    pub fn in_blocks(self) -> bool {
        matches!(self, Self::Dxt1 | Self::Dxt3 | Self::Dxt5 | Self::Bc7)
    }

    /// The bytes in one row of pixels or blocks, and the number of those rows.
    pub fn layout(self, width: u32, height: u32) -> (usize, usize) {
        let (columns, rows) = if self.in_blocks() { (width.div_ceil(4), height.div_ceil(4)) } else { (width, height) };
        (columns as usize * self.unit(), rows as usize)
    }
}

/// What the header says about how to use the texture.
#[derive(Clone, Copy, Debug, Default)]
pub struct Flags(u32);

impl Flags {
    /// Which of the four colors are masks for a material, as bits.
    pub fn masks(self) -> u32 {
        self.0 >> 20 & 15
    }

    /// Show the pixels as squares instead of blending between them.
    pub fn unfiltered(self) -> bool {
        self.0 & 1 != 0
    }

    /// Continue the pixels of the edge outside the texture instead of repeating the texture.
    pub fn clamped(self) -> bool {
        self.0 & 2 != 0
    }

    pub fn animated(self) -> bool {
        self.0 & 4 != 0
    }

    /// The texture is a cube of colors. Its slices are next to each other in the picture.
    fn cube(self) -> bool {
        self.0 & 0x40 != 0
    }
}

/// How the pixels in the file are packed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Packing {
    /// In the pixel format of the header.
    Plain,
    /// A complete picture file, such as PNG or JPEG. Holds the number that FreeImage gives the file format.
    Picture(i32),
    Mp4,
}

pub struct Texture<'a> {
    pub format: Format,
    pub flags: Flags,
    /// The size with padding. The positions that shaders use refer to this one.
    pub width: u32,
    pub height: u32,
    /// The size of the picture in the top left corner.
    pub image_width: u32,
    pub image_height: u32,
    /// The number of slices of a texture with three dimensions, and 1 for all others.
    pub depth: u32,
    pub packing: Packing,
    pub images: Vec<Vec<Mip<'a>>>,
    pub frames: Vec<Frame>,
    /// The size of an animated picture, where the file gives one.
    pub frame_size: Option<(u32, u32)>,
}

pub struct Mip<'a> {
    pub width: u32,
    pub height: u32,
    /// The size after unpacking, for pixels that are packed with LZ4.
    unpacked: Option<usize>,
    data: &'a [u8],
}

/// One frame of an animated texture: a rectangle in one of the pictures, which may lie on its side.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub image: usize,
    pub seconds: f32,
    pub x: f32,
    pub y: f32,
    /// Where the frame's own horizontal and vertical edges go in the picture.
    pub across: [f32; 2],
    pub down: [f32; 2],
}

impl<'a> Texture<'a> {
    pub fn read(data: &'a [u8]) -> Result<Self> {
        let reader = &mut Reader::new(data);
        reader.mark("TEXV")?;
        reader.mark("TEXI")?;
        let format = Format::new(reader.u32()?)?;
        let flags = Flags(reader.u32()?);
        let [width, height, image_width, image_height] = [reader.u32()?, reader.u32()?, reader.u32()?, reader.u32()?];
        let depth = if flags.cube() { reader.u32()?.max(1) } else { 1 };
        // The average color of the picture, which nothing here needs.
        reader.u32()?;

        let version = reader.mark("TEXB")?;
        let count = reader.count(4)?;
        let picture = if version >= 3 { reader.i32()? } else { -1 };
        let video = version >= 4 && reader.u32()? == 1;
        let packing = match picture {
            -1 if video => Packing::Mp4,
            35 => Packing::Mp4,
            -1 => Packing::Plain,
            number => Packing::Picture(number),
        };
        let mut images = Vec::with_capacity(count);
        for _ in 0..count {
            let mips = reader.count(8)?;
            let mips = (0..mips).map(|_| Mip::read(reader, version, packing, flags.cube()));
            images.push(mips.collect::<Result<Vec<_>>>()?);
        }

        let mut frames = Vec::new();
        let mut frame_size = None;
        if flags.animated() && reader.left() > 0 {
            let version = reader.mark("TEXS")?;
            let count = reader.count(32)?;
            if version >= 3 {
                frame_size = Some((reader.u32()?, reader.u32()?));
            }
            for _ in 0..count {
                frames.push(Frame::read(reader, version)?);
            }
        }
        Ok(Self { format, flags, width, height, image_width, image_height, depth, packing, images, frames, frame_size })
    }
}

impl<'a> Mip<'a> {
    fn read(reader: &mut Reader<'a>, version: u32, packing: Packing, cube: bool) -> Result<Self> {
        if version >= 4 && packing == Packing::Mp4 {
            // Two numbers, a condition as JSON text and another number.
            reader.u32()?;
            reader.u32()?;
            reader.text()?;
            reader.u32()?;
        }
        let (width, height) = (reader.u32()?, reader.u32()?);
        if cube {
            reader.u32()?;
        }
        let unpacked = if version >= 2 {
            let packed = reader.u32()? == 1;
            let size = reader.u32()? as usize;
            packed.then_some(size)
        } else {
            None
        };
        let size = reader.u32()? as usize;
        Ok(Self { width, height, unpacked, data: reader.bytes(size)? })
    }

    pub fn data(&self) -> Result<Cow<'a, [u8]>> {
        let Some(size) = self.unpacked else { return Ok(Cow::Borrowed(self.data)) };
        let limit = 16 * self.width as usize * self.height as usize + 1024;
        if size > limit.max(self.data.len() * 256) {
            return Err(format!("a texture of {} x {} cannot need {size} bytes", self.width, self.height));
        }
        let data = lz4_flex::block::decompress(self.data, size);
        data.map(Cow::Owned).map_err(|error| format!("a texture cannot be unpacked: {error}"))
    }
}

impl Frame {
    fn read(reader: &mut Reader, version: u32) -> Result<Self> {
        let image = reader.u32()? as usize;
        let seconds = reader.f32()?;
        // The first version stores whole numbers.
        let mut number = || if version == 1 { reader.i32().map(|number| number as f32) } else { reader.f32() };
        let [x, y, width, width_y, height_x, height] =
            [number()?, number()?, number()?, number()?, number()?, number()?];
        Ok(Self { image, seconds, x, y, across: [width, width_y], down: [height_x, height] })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(file: &mut Vec<u8>, numbers: &[i32]) {
        numbers.iter().for_each(|number| file.extend(number.to_le_bytes()));
    }

    /// A picture of 2 x 1 pixels in a texture of 4 x 1.
    fn small(version: &[u8], rest: &[i32], pixels: &[u8]) -> Vec<u8> {
        let mut file = b"TEXV0005\0TEXI0001\0".to_vec();
        number(&mut file, &[0, 2, 4, 1, 2, 1, 0]);
        file.extend(version);
        number(&mut file, rest);
        file.extend(pixels);
        file
    }

    #[test]
    fn reads_plain_pixels() {
        let pixels: Vec<u8> = (0..16).collect();
        let file = small(b"TEXB0003\0", &[1, -1, 1, 4, 1, 0, 0, 16], &pixels);
        let texture = Texture::read(&file).unwrap();
        assert_eq!((texture.format, texture.packing), (Format::Rgba8, Packing::Plain));
        assert_eq!((texture.width, texture.image_width), (4, 2));
        assert!(texture.flags.clamped() && !texture.flags.animated());
        assert_eq!(texture.images[0][0].data().unwrap(), pixels);
    }

    #[test]
    fn unpacks_lz4() {
        // One literal, eleven copies of it, and four literals, because a block has to end with some.
        let packed = [0x17, 7, 1, 0, 0x40, 7, 7, 7, 7];
        let file = small(b"TEXB0002\0", &[1, 1, 4, 1, 1, 16, 9], &packed);
        let texture = Texture::read(&file).unwrap();
        assert_eq!(texture.images[0][0].data().unwrap(), vec![7; 16]);
    }

    #[test]
    fn refuses_files_that_lie_about_their_size() {
        assert!(Texture::read(&small(b"TEXB0003\0", &[1_000_000, -1], &[])).is_err());
        assert!(Texture::read(&small(b"TEXB0003\0", &[1, -1, 1, 4, 1, 0, 0, 100], &[0; 16])).is_err());
        let file = small(b"TEXB0002\0", &[1, 1, 4, 1, 1, i32::MAX, 4], &[0x1b, 7, 1, 0]);
        assert!(Texture::read(&file).unwrap().images[0][0].data().is_err());
    }

    #[test]
    fn measures_blocks() {
        assert_eq!(Format::Dxt1.layout(5, 4), (16, 1));
        assert_eq!(Format::Rg8.layout(5, 4), (10, 4));
    }
}
