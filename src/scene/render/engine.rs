//! The values that Wallpaper Engine gives to shaders by their name, such as the time or where something is.

use super::lights::{Lamp, Lights};
use crate::audio::Spectrum;
use crate::scene::math::Matrix;
use crate::scene::shader::compile::Constant;
use std::cell::Cell;

/// A value that the program knows. Most of them are described in the documentation for writing shaders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Time,
    Daytime,
    FrameTime,
    PointerPosition,
    PointerPositionLast,
    PointerState,
    ParallaxPosition,
    Audio {
        bands: usize,
        right: bool,
    },
    Model,
    ModelInverse,
    NormalModel,
    ViewProjection,
    ModelViewProjection,
    ModelViewProjectionInverse,
    /// The same three as above, but always for the layer on the screen, also while an effect works on its picture.
    AltModel,
    AltNormalModel,
    AltViewProjection,
    EffectModelViewProjection,
    /// From the screen to positions in the picture of the layer, and the other way around.
    EffectTextureProjection,
    EffectTextureProjectionInverse,
    EyePosition,
    ViewAxis(usize),
    OrientationAxis(usize),
    Screen,
    TexelSize,
    TexelSizeHalf,
    TextureResolution(usize),
    TextureTexel(usize),
    TextureMipMaps(usize),
    TextureRotation,
    TextureTranslation,
    TextureReduction,
    Color,
    Color4,
    Alpha,
    Brightness,
    RenderVar(usize),
    AmbientColor,
    SkylightColor,
    /// The first four points, for the simple lighting of older shaders.
    PointPositions,
    PointColors,
    PointColorsPremultiplied,
    /// One of the values of all lights that have a place, in the order that [`Lamp`] has them.
    Lamps(usize),
    /// The color of all lights that are far away, or the way to them.
    Suns(usize),
    LightCounts,
    HdrParams,
    DepthLinearize,
    NearFade,
    Bones,
    BonesAlpha,
    BlendMap,
    /// The rest is passed by name from the lights and models that need it.
    Extra(ExtraValue),
}

/// Values for fog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtraValue {
    FogDistanceColor,
    FogDistanceParams,
    FogHeightColor,
    FogHeightParams,
}

impl Engine {
    pub fn new(name: &str) -> Option<Self> {
        let name = name.strip_prefix("g_")?;
        if let Some(rest) = name.strip_prefix("Texture") {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            let slot = rest[..digits].parse().ok();
            return Some(match (slot, &rest[digits..]) {
                (Some(slot), "Resolution") => Self::TextureResolution(slot),
                (Some(slot), "Texel") => Self::TextureTexel(slot),
                (Some(slot), "MipMapInfo") => Self::TextureMipMaps(slot),
                (Some(0), "Rotation") => Self::TextureRotation,
                (Some(0), "Translation") => Self::TextureTranslation,
                (None, "ReductionScale") => Self::TextureReduction,
                _ => return None,
            });
        }
        if let Some(rest) = name.strip_prefix("AudioSpectrum") {
            let (bands, side) = rest.split_at_checked(2)?;
            return Some(Self::Audio { bands: bands.parse().ok()?, right: side == "Right" });
        }
        if let Some(number) = name.strip_prefix("RenderVar") {
            return number.parse().ok().filter(|&number| number < 5).map(Self::RenderVar);
        }
        Some(match name {
            "Time" => Self::Time,
            "Daytime" => Self::Daytime,
            "Frametime" => Self::FrameTime,
            "PointerPosition" => Self::PointerPosition,
            "PointerPositionLast" => Self::PointerPositionLast,
            "PointerState" => Self::PointerState,
            "ParallaxPosition" => Self::ParallaxPosition,
            "ModelMatrix" => Self::Model,
            "ModelMatrixInverse" => Self::ModelInverse,
            "NormalModelMatrix" => Self::NormalModel,
            "ViewProjectionMatrix" => Self::ViewProjection,
            "ModelViewProjectionMatrix" => Self::ModelViewProjection,
            "ModelViewProjectionMatrixInverse" => Self::ModelViewProjectionInverse,
            "AltModelMatrix" | "EffectModelMatrix" | "LayerModelMatrix" => Self::AltModel,
            "AltNormalModelMatrix" => Self::AltNormalModel,
            "AltViewProjectionMatrix" => Self::AltViewProjection,
            "EffectModelViewProjectionMatrix" => Self::EffectModelViewProjection,
            "EffectTextureProjectionMatrix" => Self::EffectTextureProjection,
            "EffectTextureProjectionMatrixInverse" => Self::EffectTextureProjectionInverse,
            "EyePosition" => Self::EyePosition,
            "ViewRight" => Self::ViewAxis(0),
            "ViewUp" => Self::ViewAxis(1),
            "ViewForward" => Self::ViewAxis(2),
            "OrientationRight" => Self::OrientationAxis(0),
            "OrientationUp" => Self::OrientationAxis(1),
            "OrientationForward" => Self::OrientationAxis(2),
            "Screen" => Self::Screen,
            "TexelSize" => Self::TexelSize,
            "TexelSizeHalf" => Self::TexelSizeHalf,
            "Color" => Self::Color,
            "Color4" => Self::Color4,
            "Alpha" | "UserAlpha" => Self::Alpha,
            "Brightness" => Self::Brightness,
            "LightAmbientColor" => Self::AmbientColor,
            "LightSkylightColor" => Self::SkylightColor,
            "LightsPosition" => Self::PointPositions,
            "LightsColorRadius" => Self::PointColors,
            "LightsColorPremultiplied" => Self::PointColorsPremultiplied,
            "LCluster_Origin" => Self::Lamps(0),
            "LCluster_Color" => Self::Lamps(1),
            "LCluster_Direction" => Self::Lamps(2),
            "LCluster_Extra" => Self::Lamps(3),
            "LCluster_Counts" => Self::LightCounts,
            "LDirectional_Color" => Self::Suns(0),
            "LDirectional_Direction" => Self::Suns(1),
            "HDRParams" => Self::HdrParams,
            "DepthLinearizeParams" => Self::DepthLinearize,
            "ParticleNearFadePlane" => Self::NearFade,
            "Bones" => Self::Bones,
            "BonesAlpha" => Self::BonesAlpha,
            "BlendMap" => Self::BlendMap,
            "FogDistanceColor" => Self::Extra(ExtraValue::FogDistanceColor),
            "FogDistanceParams" => Self::Extra(ExtraValue::FogDistanceParams),
            "FogHeightColor" => Self::Extra(ExtraValue::FogHeightColor),
            "FogHeightParams" => Self::Extra(ExtraValue::FogHeightParams),
            _ => return None,
        })
    }

    /// Whether the value is another one in each frame, so that a picture that depends on it cannot be kept.
    pub fn is_moving(self) -> bool {
        matches!(
            self,
            Self::Time
                | Self::Daytime
                | Self::FrameTime
                | Self::PointerPosition
                | Self::PointerPositionLast
                | Self::PointerState
                | Self::ParallaxPosition
                | Self::Audio { .. }
        )
    }

    /// Whether the value depends on where the layer is on the screen.
    pub fn is_place(self) -> bool {
        matches!(
            self,
            Self::AltModel
                | Self::AltNormalModel
                | Self::AltViewProjection
                | Self::ModelViewProjectionInverse
                | Self::EffectModelViewProjection
                | Self::EffectTextureProjection
                | Self::EffectTextureProjectionInverse
        )
    }
}

/// What is the same for everything in one frame.
#[derive(Clone, Debug)]
pub struct Frame {
    pub time: f32,
    /// The time of day from 0 to 1.
    pub daytime: f32,
    pub frame_time: f32,
    /// From 0 to 1, from the top left corner of the screen.
    pub pointer: [f32; 2],
    pub pointer_last: [f32; 2],
    pub pointer_down: bool,
    pub parallax: [f32; 2],
    pub spectrum: Spectrum,
    /// Whether anything that was drawn asked for the music.
    pub wants_music: Cell<bool>,
    /// The width and height in pixels.
    pub screen: [f32; 2],
    pub view: Matrix,
    pub projection: Matrix,
    pub view_projection: Matrix,
    pub eye: [f32; 3],
    pub ambient: [f32; 3],
    pub skylight: [f32; 3],
    pub lights: Lights,
    pub near: f32,
    pub far: f32,
    /// The brightness of white and the largest brightness, for screens with a high dynamic range.
    pub hdr: [f32; 2],
    pub fog_distance: [[f32; 4]; 2],
    pub fog_height: [[f32; 4]; 2],
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            time: 0.0,
            daytime: 0.0,
            frame_time: 0.0,
            pointer: [0.5; 2],
            pointer_last: [0.5; 2],
            pointer_down: false,
            parallax: [0.5; 2],
            spectrum: Spectrum::default(),
            wants_music: Cell::new(false),
            screen: [1.0; 2],
            view: Matrix::IDENTITY,
            projection: Matrix::IDENTITY,
            view_projection: Matrix::IDENTITY,
            eye: [0.0; 3],
            ambient: [0.3; 3],
            skylight: [0.3; 3],
            lights: Lights::default(),
            near: 0.01,
            far: 10000.0,
            hdr: [1.0; 2],
            fog_distance: [[0.0; 4]; 2],
            fog_height: [[0.0; 4]; 2],
        }
    }
}

/// What is different for each thing that is drawn.
#[derive(Clone, Debug)]
pub struct Drawn<'a> {
    pub model: Matrix,
    pub view_projection: Matrix,
    /// The place of the layer on the screen, which differs from `model` while an effect works on its picture.
    pub layer_model: Matrix,
    pub layer_view_projection: Matrix,
    pub layer_size: [f32; 2],
    pub color: [f32; 4],
    pub brightness: f32,
    pub render_vars: [[f32; 4]; 5],
    /// The width and height of each texture, and of the picture inside it.
    pub resolutions: [[f32; 4]; 16],
    pub mips: [f32; 16],
    /// The place of a frame in an animated texture.
    pub rotation: [f32; 4],
    pub translation: [f32; 2],
    pub orientation: [[f32; 3]; 3],
    pub bones: &'a [Matrix],
    pub bones_alpha: &'a [f32],
}

impl Default for Drawn<'_> {
    fn default() -> Self {
        Self {
            model: Matrix::IDENTITY,
            view_projection: Matrix::IDENTITY,
            layer_model: Matrix::IDENTITY,
            layer_view_projection: Matrix::IDENTITY,
            layer_size: [1.0; 2],
            color: [1.0; 4],
            brightness: 1.0,
            render_vars: [[0.0; 4]; 5],
            resolutions: [[1.0; 4]; 16],
            mips: [0.0; 16],
            rotation: [1.0, 0.0, 0.0, 1.0],
            translation: [0.0; 2],
            orientation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            bones: &[],
            bones_alpha: &[],
        }
    }
}

impl Drawn<'_> {
    /// Takes positions in the layer to the screen, where the layer goes from -1 to 1 in both directions.
    fn texture_projection(&self) -> Matrix {
        let [width, height] = self.layer_size;
        Matrix::scaled([width / 2.0, height / 2.0, 1.0]) * self.layer_model * self.layer_view_projection
    }

    /// Writes one value to where the shader expects it.
    pub fn write(&self, engine: Engine, frame: &Frame, constant: &Constant, buffer: &mut [u8]) {
        let mut put = |values: &[f32]| write_floats(constant, values, buffer);
        // Without a light, nothing shines in its place.
        let point = |index: usize| frame.lights.points.get(index).copied().unwrap_or_default();
        match engine {
            Engine::Time => put(&[frame.time]),
            Engine::Daytime => put(&[frame.daytime]),
            Engine::FrameTime => put(&[frame.frame_time]),
            Engine::PointerPosition => put(&frame.pointer),
            Engine::PointerPositionLast => put(&frame.pointer_last),
            Engine::PointerState => put(&[f32::from(u8::from(frame.pointer_down)), 0.0, 0.0, 0.0]),
            Engine::ParallaxPosition => put(&frame.parallax),
            Engine::Audio { bands, right } => {
                frame.wants_music.set(true);
                write_array(constant, frame.spectrum.side(bands, right).iter().map(|&band| [band]), buffer);
            }
            Engine::Model => write_matrix(constant, &self.model, buffer),
            Engine::ModelInverse => write_matrix(constant, &self.model.inverse(), buffer),
            Engine::NormalModel => write_matrix(constant, &normals(&self.model), buffer),
            Engine::ViewProjection => write_matrix(constant, &self.view_projection, buffer),
            Engine::ModelViewProjection => write_matrix(constant, &(self.model * self.view_projection), buffer),
            // Shaders use this one to find the pointer in the layer, so it has to be about the real screen.
            Engine::ModelViewProjectionInverse => {
                write_matrix(constant, &(self.layer_model * self.layer_view_projection).inverse(), buffer);
            }
            Engine::AltModel => write_matrix(constant, &self.layer_model, buffer),
            Engine::AltNormalModel => write_matrix(constant, &normals(&self.layer_model), buffer),
            Engine::AltViewProjection => write_matrix(constant, &self.layer_view_projection, buffer),
            Engine::EffectModelViewProjection => {
                write_matrix(constant, &(self.layer_model * self.layer_view_projection), buffer);
            }
            Engine::EffectTextureProjection => write_matrix(constant, &self.texture_projection(), buffer),
            Engine::EffectTextureProjectionInverse => {
                write_matrix(constant, &self.texture_projection().inverse(), buffer);
            }
            Engine::EyePosition => put(&frame.eye),
            Engine::ViewAxis(axis) => {
                let direction = std::array::from_fn::<_, 3, _>(|row| frame.view.0[row][axis]);
                put(&if axis == 2 { direction.map(|value| -value) } else { direction });
            }
            Engine::OrientationAxis(axis) => put(&self.orientation[axis]),
            Engine::Screen => put(&[frame.screen[0], frame.screen[1], frame.screen[0] / frame.screen[1]]),
            Engine::TexelSize => put(&[1.0 / frame.screen[0], 1.0 / frame.screen[1]]),
            Engine::TexelSizeHalf => put(&[0.5 / frame.screen[0], 0.5 / frame.screen[1]]),
            Engine::TextureResolution(slot) => put(&self.resolutions[slot.min(15)]),
            Engine::TextureTexel(slot) => {
                let [width, height, ..] = self.resolutions[slot.min(15)];
                put(&[1.0 / width, 1.0 / height, width, height]);
            }
            Engine::TextureMipMaps(slot) => put(&[self.mips[slot.min(15)]]),
            Engine::TextureRotation => put(&self.rotation),
            Engine::TextureTranslation => put(&self.translation),
            Engine::TextureReduction => put(&[1.0]),
            Engine::Color | Engine::Color4 => {
                let [red, green, blue, alpha] = self.color;
                let brightness = self.brightness;
                put(&[red * brightness, green * brightness, blue * brightness, alpha]);
            }
            Engine::Alpha => put(&[self.color[3]]),
            Engine::Brightness => put(&[self.brightness]),
            Engine::RenderVar(index) => put(&self.render_vars[index]),
            Engine::AmbientColor => put(&frame.ambient),
            Engine::SkylightColor => put(&frame.skylight),
            Engine::PointPositions => write_array(constant, [0, 1, 2, 3].map(point).map(|lamp| lamp.origin), buffer),
            Engine::PointColors => {
                let color = |Lamp { color, origin, .. }: Lamp| [color[0], color[1], color[2], origin[3]];
                write_array(constant, [0, 1, 2, 3].map(point).map(color), buffer);
            }
            Engine::PointColorsPremultiplied => {
                let strong = |Lamp { color, origin, .. }: Lamp| color.map(|part| part * origin[3] * origin[3]);
                let ([first, second, third], last) = ([0, 1, 2].map(point).map(strong), strong(point(3)));
                // The last color is spread over what is left of the other three.
                let colors = [(first, last[0]), (second, last[1]), (third, last[2])];
                write_array(constant, colors.map(|([red, green, blue, _], rest)| [red, green, blue, rest]), buffer);
            }
            Engine::Lamps(field) => {
                let field = |lamp: &Lamp| [lamp.origin, lamp.color, lamp.direction, lamp.extra][field];
                write_array(constant, frame.lights.lamps.iter().map(field), buffer);
            }
            Engine::Suns(field) => {
                let suns = frame.lights.suns.iter().map(|sun| [sun.color, sun.direction][field]);
                write_array(constant, suns, buffer);
            }
            Engine::LightCounts => {
                let Lights { lamps, spots, suns, .. } = &frame.lights;
                put(&[*spots as f32, (lamps.len() - spots) as f32, suns.len() as f32, 0.0]);
            }
            Engine::HdrParams => put(&frame.hdr),
            Engine::DepthLinearize => {
                let (near, far) = (frame.near, frame.far);
                // In a flat scene, the distance does not change what the projection does to a place.
                let flat = frame.projection.0[2][3] == 0.0;
                put(&if flat { [0.0, 1.0, near - far, far] } else { [far - near, near, 0.0, near * far] });
            }
            // Particles fade away within one unit from the camera. Flat scenes have the same distance everywhere.
            Engine::NearFade => put(&[0.0, 0.0, 0.0, 1.0]),
            Engine::Bones => {
                for (index, bone) in self.bones.iter().take(constant.elements).enumerate() {
                    let place = Constant { offset: constant.offset + index * 48, elements: 0, ..constant.clone() };
                    write_matrix(&place, bone, buffer);
                }
            }
            Engine::BonesAlpha => write_array(constant, self.bones_alpha.iter().map(|&alpha| [alpha]), buffer),
            Engine::BlendMap => {}
            Engine::Extra(extra) => put(match extra {
                ExtraValue::FogDistanceColor => &frame.fog_distance[0],
                ExtraValue::FogDistanceParams => &frame.fog_distance[1],
                ExtraValue::FogHeightColor => &frame.fog_height[0],
                ExtraValue::FogHeightParams => &frame.fog_height[1],
            }),
        }
    }
}

/// The matrix for directions that stand upright on a surface.
fn normals(model: &Matrix) -> Matrix {
    let mut matrix = *model;
    matrix.0[3] = [0.0, 0.0, 0.0, 1.0];
    matrix.inverse().transposed()
}

/// Writes up to four numbers, or as many as the constant has.
pub fn write_floats(constant: &Constant, values: &[f32], buffer: &mut [u8]) {
    for (index, &value) in values.iter().take(constant.columns.max(1)).enumerate() {
        put_number(constant, constant.offset + index * 4, value, buffer);
    }
}

fn put_number(constant: &Constant, at: usize, value: f32, buffer: &mut [u8]) {
    let bytes = if constant.whole { (value as i32).to_le_bytes() } else { value.to_le_bytes() };
    if let Some(place) = buffer.get_mut(at..at + 4) {
        place.copy_from_slice(&bytes);
    }
}

/// Each element of an array starts a new group of four numbers.
fn write_array<const N: usize>(constant: &Constant, elements: impl IntoIterator<Item = [f32; N]>, buffer: &mut [u8]) {
    for (index, element) in elements.into_iter().take(constant.elements).enumerate() {
        for (part, &value) in element.iter().take(constant.columns.max(1)).enumerate() {
            put_number(constant, constant.offset + index * 16 + part * 4, value, buffer);
        }
    }
}

/// Matrices are stored column by column, and each column starts a new group of four numbers.
fn write_matrix(constant: &Constant, matrix: &Matrix, buffer: &mut [u8]) {
    for (row, parts) in matrix.0.iter().enumerate().take(constant.rows) {
        for (column, &part) in parts.iter().enumerate().take(constant.columns) {
            put_number(constant, constant.offset + column * 16 + row * 4, part, buffer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn constant(rows: usize, columns: usize, elements: usize) -> Constant {
        Constant { name: String::new(), offset: 0, size: 64, columns, rows, elements, whole: false }
    }

    fn floats(buffer: &[u8]) -> Vec<f32> {
        buffer.as_chunks::<4>().0.iter().map(|&bytes| f32::from_le_bytes(bytes)).collect()
    }

    #[test]
    fn knows_the_names() {
        assert_eq!(Engine::new("g_Texture12Resolution"), Some(Engine::TextureResolution(12)));
        assert_eq!(Engine::new("g_AudioSpectrum32Right"), Some(Engine::Audio { bands: 32, right: true }));
        assert_eq!(Engine::new("g_RenderVar3"), Some(Engine::RenderVar(3)));
        assert_eq!(Engine::new("g_RenderVar9"), None);
        assert_eq!(Engine::new("u_speed"), None);
        assert!(Engine::new("g_Time").unwrap().is_moving() && !Engine::new("g_Color4").unwrap().is_moving());
    }

    #[test]
    fn writes_the_layout_of_the_shader_compiler() {
        let mut buffer = [0; 64];
        write_matrix(&constant(4, 4, 0), &Matrix::moved([5.0, 6.0, 7.0]), &mut buffer);
        assert_eq!(floats(&buffer)[..8], [1.0, 0.0, 0.0, 5.0, 0.0, 1.0, 0.0, 6.0]);
        let mut buffer = [0; 64];
        write_array(&constant(1, 1, 3), [[1.0], [2.0], [3.0], [4.0]], &mut buffer);
        assert_eq!(floats(&buffer), [1.0, 0., 0., 0., 2.0, 0., 0., 0., 3.0, 0., 0., 0., 0., 0., 0., 0.]);
    }

    #[test]
    fn finds_the_pointer_in_a_layer() {
        let drawn = Drawn {
            layer_size: [200.0, 100.0],
            layer_model: Matrix::moved([300.0, 150.0, 0.0]),
            layer_view_projection: Matrix::orthographic(0.0, 400.0, 0.0, 200.0, -1.0, 1.0),
            ..Drawn::default()
        };
        // The right edge of the layer is the right edge of the screen, and so is its top.
        let [x, y, _] = drawn.texture_projection().inverse().project([1.0, 1.0, 0.5]);
        assert!((x - 1.0).abs() < 1e-5 && (y - 1.0).abs() < 1e-5, "{x} {y}");
        let [x, y, _] = drawn.texture_projection().inverse().project([0.5, 0.5, 0.5]);
        assert!(x.abs() < 1e-5 && y.abs() < 1e-5, "{x} {y}");
    }
}
