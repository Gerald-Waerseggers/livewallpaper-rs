//! Finds out what plays in a layer without getting it ready for drawing.

use super::files::Files;
use super::material::{Material, Model};
use super::object::{Kind, Medium, Object, Playback};
use super::tex::{Packing, Texture};

/// The frames or the video in the texture of a layer.
pub fn playback(files: &Files, object: &Object) -> Option<Playback> {
    let Kind::Image(image) = &object.kind else { return None };
    let mut material = Material::load(files, &Model::load(files, &image.model).ok()?.material).ok()?;
    material.change(&image.instance);
    let name = material.textures.first()?.as_ref()?;
    let data = files.read(&format!("materials/{name}.tex")).ok()?;
    let texture = Texture::read(&data).ok()?;
    if texture.packing == Packing::Mp4 {
        return Some(Playback::new(Medium::Video));
    }
    frames(texture.frames.iter().map(|frame| frame.seconds))
}

/// The playback of a texture with frames, given by how long each of them is shown.
pub fn frames(lengths: impl Iterator<Item = f32>) -> Option<Playback> {
    let mut playback = Playback::new(Medium::Frames);
    for length in lengths {
        playback.frames.push(playback.duration);
        playback.duration += length;
    }
    (!playback.frames.is_empty()).then_some(playback)
}
