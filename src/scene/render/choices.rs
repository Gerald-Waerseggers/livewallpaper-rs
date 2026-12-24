//! Textures that change while a scene runs: the pictures and videos that the user chose for it, and the pictures of the
//! songs that are played.

use super::texture::Texture;
use crate::Result;
use crate::gpu::{Gpu, Surface};
use crate::media::Cover;
use crate::scene::files::Files;
use crate::scene::material::UserTexture;
use crate::scene::object::Playback;
use crate::scene::tex;
use crate::video::{Event, Video};
use std::path::Path;
use std::sync::Arc;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;

/// All textures that materials want from the user or the music.
#[derive(Default)]
pub struct Choices(Vec<Choice>);

struct Choice {
    name: UserTexture,
    /// The file of a property.
    file: String,
    texture: Option<Arc<Texture>>,
    film: Option<Film>,
    /// Whether it is another texture than in the frame before.
    changed: bool,
}

impl Choices {
    pub fn get(&self, name: &UserTexture) -> Option<&Arc<Texture>> {
        self.find(name)?.texture.as_ref()
    }

    pub fn has_changed(&self, name: &UserTexture) -> bool {
        self.find(name).is_some_and(|choice| choice.changed)
    }

    fn find(&self, name: &UserTexture) -> Option<&Choice> {
        self.0.iter().find(|choice| choice.name == *name)
    }

    /// Whether anything wants to know what the songs look like.
    pub fn wants_covers(&self) -> bool {
        self.0.iter().any(|choice| matches!(choice.name, UserTexture::Thumbnail { .. }))
    }

    /// Gets a texture that a material wants. `file` is the value of the property.
    pub fn want(&mut self, gpu: &Gpu, files: &Files, name: &UserTexture, file: &str) -> Result<()> {
        if self.find(name).is_some() {
            return Ok(());
        }
        let mut choice = Choice { name: name.clone(), file: String::new(), texture: None, film: None, changed: false };
        let result = choice.open(gpu, files, file);
        self.0.push(choice);
        result
    }

    /// Looks for other files in the properties, and for new frames of videos.
    pub fn follow(&mut self, gpu: &Gpu, files: &Files, file_of: impl Fn(&str) -> String) -> Vec<String> {
        let mut problems = Vec::new();
        for choice in &mut self.0 {
            choice.changed = false;
            if let UserTexture::Property(name) = &choice.name {
                let file = file_of(name);
                if file != choice.file {
                    problems.extend(choice.open(gpu, files, &file).err());
                }
            }
            if let Some(film) = &mut choice.film {
                let was_there = choice.texture.is_some();
                match film.advance(gpu, None) {
                    Ok(()) => choice.texture = film.texture.clone().or(choice.texture.take()),
                    Err(error) => {
                        problems.push(format!("{}: {error}", choice.file));
                        choice.film = None;
                    }
                }
                choice.changed |= !was_there && choice.texture.is_some();
            }
        }
        problems
    }

    /// Takes the picture of the next song. The one before moves on, so that wallpapers can fade from one to the other.
    pub fn show(&mut self, gpu: &Gpu, cover: Option<&Cover>) -> Result<()> {
        let is = |choice: &Choice, wanted: bool| matches!(choice.name, UserTexture::Thumbnail { previous } if previous == wanted);
        let new = match cover {
            Some(cover) => Some(Arc::new(Texture::from_picture(gpu, "the picture of a song", &cover.picture)?)),
            None => None,
        };
        let old = self.0.iter_mut().find(|choice| is(choice, false)).and_then(|choice| {
            choice.changed = true;
            std::mem::replace(&mut choice.texture, new)
        });
        if let Some(choice) = self.0.iter_mut().find(|choice| is(choice, true)) {
            choice.changed = true;
            choice.texture = old;
        }
        Ok(())
    }

    pub fn pause(&self, paused: bool) {
        self.0.iter().filter_map(|choice| choice.film.as_ref()).for_each(|film| film.pause(paused));
    }
}

impl Choice {
    fn open(&mut self, gpu: &Gpu, files: &Files, file: &str) -> Result<()> {
        file.clone_into(&mut self.file);
        (self.texture, self.film, self.changed) = (None, None, true);
        if file.is_empty() || self.name == (UserTexture::Thumbnail { previous: false }) {
            return Ok(());
        }
        let path = Path::new(file);
        let extension = path.extension().map(|extension| extension.to_string_lossy().to_lowercase());
        let kind = extension.as_deref().unwrap_or_default();
        if !path.is_absolute() {
            // Scenes can bring such files themselves.
            let name = format!("materials/{}.tex", file.trim_start_matches("materials/").trim_end_matches(".tex"));
            self.texture = Some(Arc::new(Texture::read(gpu, file, &files.read(&name)?)?));
        } else if matches!(kind, "mp4" | "webm" | "m4v" | "mov" | "mkv" | "avi" | "wmv") {
            self.film = Some(Film::new(Video::open(gpu, path, || {})?));
        } else if kind == "tex" {
            self.texture = Some(Arc::new(Texture::load(gpu, path)?));
        } else {
            self.texture = Some(Arc::new(Texture::open(gpu, path)?));
        }
        Ok(())
    }
}

/// A video that plays in a texture.
pub struct Film {
    video: Video,
    surface: Option<Surface>,
    /// There as soon as there is something to see.
    pub texture: Option<Arc<Texture>>,
    /// What the video was told the last time.
    playing: bool,
    rate: f32,
    looped: bool,
    jumps: u32,
}

impl Film {
    pub fn new(video: Video) -> Self {
        video.set_volume(0.0);
        video.repeat(true);
        video.play();
        Self { video, surface: None, texture: None, playing: true, rate: 1.0, looped: true, jumps: 0 }
    }

    /// Plays a video that is packed into a texture of the scene.
    pub fn from_texture(gpu: &Gpu, files: &Files, texture: &Arc<Texture>) -> Result<Self> {
        let data = files.read(&super::texture::file_name(&texture.name))?;
        let file = tex::Texture::read(&data)?;
        let video = file.images.first().and_then(|mips| mips.first()).ok_or("the texture has no video")?;
        let mut film = Self::new(Video::read(gpu, &video.data()?.into_owned().into(), || {})?);
        film.texture = Some(texture.clone());
        Ok(film)
    }

    /// Shows the next frame if there is one. `playback` has what scripts want from the video, and gets to know where
    /// it is.
    pub fn advance(&mut self, gpu: &Gpu, playback: Option<&mut Playback>) -> Result<()> {
        if let Some(texture) = &self.texture {
            texture.set_fresh(false);
        }
        for event in self.video.events() {
            if let Event::Failed(error) = event {
                return Err(error);
            }
        }
        if let Some(playback) = playback {
            self.follow(playback);
        }
        if !self.video.has_frame() {
            return Ok(());
        }
        let surface = match &mut self.surface {
            Some(surface) => surface,
            empty => {
                let [width, height] = self.video.size();
                let surface = gpu.surface(width.max(1), height.max(1), DXGI_FORMAT_R8G8B8A8_UNORM, false);
                let surface = surface.map_err(|error| format!("there is no memory for the video: {error}"))?;
                match &self.texture {
                    Some(texture) => texture.show(&surface),
                    None => self.texture = Some(Arc::new(Texture::from_surface("a video", &surface))),
                }
                empty.insert(surface)
            }
        };
        self.video.draw(surface, [0.0, 0.0, 1.0, 1.0])?;
        if let Some(texture) = &self.texture {
            texture.set_fresh(true);
        }
        Ok(())
    }

    fn follow(&mut self, playback: &mut Playback) {
        if playback.jumps != self.jumps {
            self.jumps = playback.jumps;
            self.video.seek(playback.seconds.into());
        }
        if playback.rate != self.rate {
            self.rate = playback.rate;
            self.video.set_rate(self.rate.into());
        }
        if playback.looped != self.looped {
            self.looped = playback.looped;
            self.video.repeat(self.looped);
        }
        if playback.playing != self.playing {
            self.playing = playback.playing;
            self.pause(false);
        }
        let duration = self.video.duration();
        if duration.is_finite() {
            (playback.duration, playback.seconds) = (duration as f32, self.video.position() as f32);
        }
    }

    /// Stops the video, or lets it go on if nothing else has stopped it.
    pub fn pause(&self, paused: bool) {
        if paused || !self.playing { self.video.pause() } else { self.video.play() }
    }
}
