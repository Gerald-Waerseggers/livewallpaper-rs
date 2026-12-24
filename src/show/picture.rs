//! Shows pictures that do not move. They are drawn once, and take no work after that.

use super::Order;
use super::screen::{FORMAT, Screen};
use super::stage::Stage;
use crate::Result;
use crate::builtin::Builtin;
use crate::filter::Paint;
use crate::gpu::{Gpu, Pixels, Surface};
use crate::picture::Picture;
use crate::scene::value::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use windows::core::IUnknown;

/// How long the picture stays in memory after it was drawn, in seconds.
const KEPT: f32 = 10.0;

pub struct Player {
    gpu: Gpu,
    file: PathBuf,
    /// The picture as it is in its file. It is only there while it is needed.
    picture: Option<Surface>,
    idle: f32,
    screen: Screen,
    paint: Paint,
    builtin: Builtin,
    stale: bool,
}

impl Player {
    pub fn open(order: &Order, size: [u32; 2], builtin: &Builtin) -> Result<Self> {
        let gpu = Gpu::new().map_err(|error| format!("the graphics card cannot be used: {error}"))?;
        Ok(Self {
            file: order.project.file.clone().ok_or("the wallpaper has no picture")?,
            picture: None,
            idle: 0.0,
            screen: Screen::new(&gpu, size, false)?,
            paint: Paint::new(&gpu, &order.folders.assets, order.folders.cache.as_ref())?,
            builtin: builtin.clone(),
            stale: true,
            gpu,
        })
    }

    pub fn content(&self) -> IUnknown {
        self.screen.content()
    }

    fn load(&self) -> Result<Surface> {
        let data =
            std::fs::read(&self.file).map_err(|error| format!("cannot read {}: {error}", self.file.display()))?;
        // A graphics card does not take pictures that are larger than this.
        let Picture { width, height, pixels } = Picture::decode_within(&data, 16384)?;
        let surface = self.gpu.surface(width, height, FORMAT, true);
        let surface = surface.map_err(|error| format!("there is no memory for the picture: {error}"))?;
        let pixels = Pixels { data: &pixels, pitch: width as usize * 4, slice: 0 };
        let written = self.gpu.write(&surface, &pixels);
        written.map_err(|error| format!("the picture cannot be brought to the graphics card: {error}"))?;
        self.gpu.tidy();
        unsafe { self.gpu.context.GenerateMips(&surface.view) };
        Ok(surface)
    }

    fn draw(&mut self, to: &Surface) -> Result<()> {
        if self.picture.is_none() {
            self.picture = Some(self.load()?);
        }
        self.idle = 0.0;
        let Some(picture) = &self.picture else { return Ok(()) };
        self.paint.fit(&picture.view, [picture.width as f32, picture.height as f32], &self.builtin, to)
    }
}

impl super::Player for Player {
    fn play(&mut self, _stage: &Stage, seconds: f32) -> Result<()> {
        if self.stale {
            let to = self.screen.surface().clone();
            self.draw(&to)?;
            self.screen.present()?;
            self.stale = false;
        } else if self.picture.is_some() {
            self.idle += seconds;
            if self.idle > KEPT {
                self.picture = None;
                // The card only gives memory back when it is told to finish what it has to do.
                unsafe { self.gpu.context.Flush() };
            }
        }
        Ok(())
    }

    fn set(&mut self, _changed: &BTreeMap<String, Value>, builtin: &Builtin) -> Result<()> {
        if self.builtin != *builtin {
            self.builtin = builtin.clone();
            self.stale = true;
        }
        Ok(())
    }

    fn set_volume(&mut self, _volume: f32) {}

    /// Nothing happens until something is changed.
    fn interval(&self) -> Option<f64> {
        Some(if self.picture.is_some() { 1.0 } else { 3600.0 })
    }

    fn picture(&mut self) -> Result<(Gpu, Surface)> {
        let Surface { width, height, .. } = *self.screen.surface();
        let surface = self.gpu.surface(width, height, FORMAT, false);
        let surface = surface.map_err(|error| format!("there is no memory for the picture: {error}"))?;
        self.draw(&surface)?;
        Ok((self.gpu.clone(), surface))
    }
}
