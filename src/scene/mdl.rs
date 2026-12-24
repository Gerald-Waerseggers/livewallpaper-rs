//! Reads the models of a scene, its bodies with three dimensions.
//!
//! A `.mdl` file starts with the mark `MDLV00xx` and a header: what each corner of a triangle has, the number of skins
//! and the number of parts. A part has its own material for each skin, a box around it, its corners and the numbers of
//! the corners of each triangle. After the parts come sections with bones, animations and the like. Each of them has a
//! mark of its own, followed by the place in the file where it ends. An empty mark is the end of the file.
//!
//! The parts can be larger than a hundred megabytes, so this only says where they are in the file.

use super::math;
use super::reader::Reader;
use crate::Result;
use std::ops::Range;
use windows::Win32::Graphics::Dxgi::Common::*;

pub struct Model {
    pub parts: Vec<Part>,
}

pub struct Part {
    /// The name of the material for each skin.
    pub materials: Vec<String>,
    /// What each corner has, as bits.
    pub format: u32,
    pub bounds: Bounds,
    /// Where the corners and the triangles are in the file.
    pub vertices: Range<usize>,
    pub indices: Range<usize>,
    /// Whether the numbers of the corners have 32 bits instead of 16.
    pub wide: bool,
}

/// The smallest and the largest place of something on each axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds(pub [f32; 3], pub [f32; 3]);

/// One piece of information about the corners.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Field {
    /// The name and the number that shaders know it by.
    pub name: &'static str,
    pub index: u32,
    pub format: DXGI_FORMAT,
    pub size: u32,
}

const fn field(name: &'static str, index: u32, format: DXGI_FORMAT, size: u32) -> Field {
    Field { name, index, format, size }
}

const VEC2: DXGI_FORMAT = DXGI_FORMAT_R32G32_FLOAT;
const VEC3: DXGI_FORMAT = DXGI_FORMAT_R32G32B32_FLOAT;
const VEC4: DXGI_FORMAT = DXGI_FORMAT_R32G32B32A32_FLOAT;

/// The bit in the format for each field, in the order in which a corner has them.
const FIELDS: [(u32, Field); 28] = [
    (0x1, field("POSITION", 0, VEC3, 12)),
    (0x10000, field("POSITION", 0, VEC4, 16)),
    (0x2000000, field("POSITION", 1, VEC3, 12)),
    (0x2, field("NORMAL", 0, VEC3, 12)),
    (0x4, field("TANGENT", 0, VEC4, 16)),
    (0x800000, field("BLENDINDICES", 0, DXGI_FORMAT_R32G32B32A32_UINT, 16)),
    (0x1000000, field("BLENDWEIGHT", 0, VEC4, 16)),
    (0x4000000, field("TEXCOORD", 7, VEC2, 8)),
    (0x8, field("TEXCOORD", 0, VEC2, 8)),
    (0x10, field("TEXCOORD", 0, VEC3, 12)),
    (0x20, field("TEXCOORD", 0, VEC4, 16)),
    (0x40, field("TEXCOORD", 1, VEC2, 8)),
    (0x80, field("TEXCOORD", 1, VEC3, 12)),
    (0x100, field("TEXCOORD", 1, VEC4, 16)),
    (0x200, field("TEXCOORD", 2, VEC2, 8)),
    (0x400, field("TEXCOORD", 2, VEC3, 12)),
    (0x800, field("TEXCOORD", 2, VEC4, 16)),
    (0x1000, field("TEXCOORD", 3, VEC2, 8)),
    (0x2000, field("TEXCOORD", 3, VEC3, 12)),
    (0x4000, field("TEXCOORD", 3, VEC4, 16)),
    (0x20000, field("TEXCOORD", 4, VEC2, 8)),
    (0x40000, field("TEXCOORD", 4, VEC3, 12)),
    (0x80000, field("TEXCOORD", 4, VEC4, 16)),
    (0x100000, field("TEXCOORD", 5, VEC2, 8)),
    (0x200000, field("TEXCOORD", 5, VEC3, 12)),
    (0x400000, field("TEXCOORD", 5, VEC4, 16)),
    (0x8000, field("COLOR", 0, VEC4, 16)),
    (0x8000000, field("COLOR", 0, DXGI_FORMAT_R8G8B8A8_UNORM, 4)),
];

/// The fields that a corner has.
pub fn fields(format: u32) -> impl Iterator<Item = Field> {
    FIELDS.into_iter().filter(move |(bit, _)| format & bit != 0).map(|(_, field)| field)
}

/// The number of bytes for one corner.
pub fn stride(format: u32) -> u32 {
    fields(format).map(|field| field.size).sum()
}

/// A part with this flag has 32 bits for each number of a corner.
const WIDE: u32 = 1;
/// A part with this flag has one more number.
const NUMBERED: u32 = 2;

impl Model {
    pub fn read(data: &[u8]) -> Result<Self> {
        let reader = &mut Reader::new(data);
        let version = reader.mark("MDLV")?;
        let format = reader.u32()?;
        let (skins, parts) = (reader.count(1)?, reader.count(8)?);
        let parts = (0..parts).map(|_| Part::read(reader, data, version, format, skins));
        Ok(Self { parts: parts.collect::<Result<_>>()? })
    }
}

impl Part {
    fn read(reader: &mut Reader, data: &[u8], version: u32, format: u32, skins: usize) -> Result<Self> {
        let materials = (0..skins).map(|_| reader.text().map(str::to_owned)).collect::<Result<_>>()?;
        let flags = if version >= 4 { reader.u32()? } else { 0 };
        if flags & NUMBERED != 0 {
            reader.u32()?;
        }
        let bounds = if version >= 17 { Some(Bounds(reader.floats()?, reader.floats()?)) } else { None };
        let format = if version >= 15 { reader.u32()? } else { format };
        let vertices = blob(reader)?;
        let indices = blob(reader)?;
        if version >= 21 {
            // Another stream of corners, and the parts of the triangles that belong together.
            if reader.u8()? != 0 {
                reader.u32()?;
                blob(reader)?;
            }
            if reader.u8()? != 0 {
                blob(reader)?;
            }
        }
        if version >= 23 {
            for _ in 0..reader.count(8)? {
                reader.bytes(8)?;
                reader.text()?;
                reader.u8()?;
                for _ in 0..2 {
                    let count = reader.count(4)?;
                    reader.bytes(count * 4)?;
                }
            }
        }
        let bounds = bounds.unwrap_or_else(|| measure(&data[vertices.clone()], format));
        Ok(Self { materials, format, bounds, vertices, indices, wide: flags & WIDE != 0 })
    }
}

/// Finds a part of the file that has its size in front of it.
fn blob(reader: &mut Reader) -> Result<Range<usize>> {
    let size = reader.count(1)?;
    let start = reader.position();
    reader.bytes(size)?;
    Ok(start..start + size)
}

/// Puts a box around the corners, for older files that do not have one.
fn measure(vertices: &[u8], format: u32) -> Bounds {
    let mut bounds = Bounds([f32::MAX; 3], [f32::MIN; 3]);
    if format & 0x10001 == 0 {
        // The place of a corner is not the first thing it has. Nothing is as far away as this.
        return Bounds([-131_072.0; 3], [131_072.0; 3]);
    }
    for vertex in vertices.chunks_exact(stride(format) as usize) {
        for (axis, &bytes) in vertex.as_chunks::<4>().0.iter().take(3).enumerate() {
            let value = f32::from_le_bytes(bytes);
            bounds.0[axis] = bounds.0[axis].min(value);
            bounds.1[axis] = bounds.1[axis].max(value);
        }
    }
    bounds
}

impl Bounds {
    /// The places of the eight corners of the box.
    pub fn corners(&self) -> [[f32; 3]; 8] {
        let Self(low, high) = self;
        std::array::from_fn(|number| {
            std::array::from_fn(|axis| if number >> axis & 1 == 0 { low[axis] } else { high[axis] })
        })
    }

    /// Whether some of the box can be on the screen. `matrix` takes it there.
    pub fn is_visible(&self, matrix: &math::Matrix) -> bool {
        let corners = self.corners().map(|corner| matrix.apply(corner));
        // The box is outside if all its corners are on the wrong side of the same edge.
        let outside = |is_outside: &dyn Fn(&[f32; 4]) -> bool| corners.iter().all(is_outside);
        !(outside(&|[x, .., w]| *x < -w)
            || outside(&|[x, .., w]| *x > *w)
            || outside(&|[_, y, _, w]| *y < -w)
            || outside(&|[_, y, _, w]| *y > *w)
            || outside(&|[_, _, z, _]| *z < 0.0)
            || outside(&|[_, _, z, w]| *z > *w))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::scene::math::Matrix;

    /// Makes the file of a triangle.
    pub fn triangle(version: u32, materials: &[&str]) -> Vec<u8> {
        let mut file = format!("MDLV{version:04}\0").into_bytes();
        let format = 0x9_u32;
        let mut number = |value: u32| file.extend(value.to_le_bytes());
        [format, materials.len() as u32, 1].into_iter().for_each(&mut number);
        materials.iter().for_each(|name| file.extend([name.as_bytes(), b"\0"].concat()));
        file.extend(0_u32.to_le_bytes());
        if version >= 17 {
            [-1.0_f32, 0.0, 0.0, 1.0, 1.0, 0.0].iter().for_each(|value| file.extend(value.to_le_bytes()));
        }
        if version >= 15 {
            file.extend(format.to_le_bytes());
        }
        let vertices: [[f32; 5]; 3] =
            [[-1.0, 0.0, 0.0, 0.0, 1.0], [1.0, 0.0, 0.0, 1.0, 1.0], [0.0, 1.0, 0.0, 0.5, 0.0]];
        file.extend(60_u32.to_le_bytes());
        vertices.iter().flatten().for_each(|value| file.extend(value.to_le_bytes()));
        file.extend([6, 0, 0, 0, 0, 0, 1, 0, 2, 0]);
        if version >= 21 {
            file.extend([0, 0]);
        }
        if version >= 23 {
            file.extend([0; 4]);
        }
        file.push(0);
        file
    }

    #[test]
    fn reads_all_versions() {
        for version in [4, 14, 16, 17, 23, 26] {
            let file = triangle(version, &["materials/a.json", "materials/b.json"]);
            let model = Model::read(&file).unwrap();
            let part = &model.parts[0];
            assert_eq!(part.materials, ["materials/a.json", "materials/b.json"], "version {version}");
            assert_eq!(part.bounds, Bounds([-1.0, 0.0, 0.0], [1.0, 1.0, 0.0]), "version {version}");
            assert_eq!((part.vertices.len(), part.indices.len(), part.wide), (60, 6, false));
            assert_eq!(&file[part.indices.clone()], [0, 0, 1, 0, 2, 0]);
        }
        assert!(Model::read(&triangle(23, &["a"])[..80]).is_err());
    }

    #[test]
    fn knows_the_fields() {
        assert_eq!([0x9, 0xb, 0xf, 0x27].map(stride), [20, 32, 48, 56]);
        let names: Vec<_> = fields(0x2f).map(|field| (field.name, field.index)).collect();
        assert_eq!(names, [("POSITION", 0), ("NORMAL", 0), ("TANGENT", 0), ("TEXCOORD", 0), ("TEXCOORD", 0)]);
    }

    #[test]
    fn sees_what_is_on_the_screen() {
        let screen = Matrix::perspective(1.0, 1.0, 0.1, 100.0);
        let seen = |x: f32, z: f32| Bounds([x, -1.0, z], [x + 1.0, 1.0, z + 1.0]).is_visible(&screen);
        assert!(seen(0.0, -10.0) && seen(-5.5, -10.0));
        assert!(!seen(-10.0, -10.0) && !seen(0.0, 5.0) && !seen(0.0, -200.0));
        // A box around the camera is in view, although none of its corners is.
        assert!(Bounds([-50.0; 3], [50.0; 3]).is_visible(&screen));
    }
}
