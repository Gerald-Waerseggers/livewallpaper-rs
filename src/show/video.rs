//! Plays videos.

use super::screen::{FORMAT, Screen};
use super::stage::Stage;
use super::{Bell, Order};
use crate::Result;
use crate::builtin::Builtin;
use crate::filter::Paint;
use crate::gpu::{Gpu, Surface};
use crate::scene::value::Value;
use crate::video::{Event, Video};
use std::collections::BTreeMap;
use std::sync::Arc;
use windows::core::IUnknown;

pub struct Player {
    gpu: Gpu,
    video: Video,
    screen: Screen,
    paint: Paint,
    builtin: Builtin,
    /// The last frame in the size of the video. It is only needed when the frames cannot go to the screen as they are.
    frame: Option<Surface>,
    /// The seconds from one frame to the next.
    interval: Option<f64>,
    /// Whether a frame was expected that is not there yet.
    waiting: bool,
    /// Whether the last frame has to be shown again in another way.
    stale: bool,
    ready: bool,
    finished: bool,
    /// Whether the video stands still at its end.
    over: bool,
}

impl Player {
    pub fn open(order: &Order, size: [u32; 2], builtin: &Builtin, bell: &Arc<Bell>) -> Result<Self> {
        let gpu = Gpu::new().map_err(|error| format!("the graphics card cannot be used: {error}"))?;
        let file = order.project.file.as_ref().ok_or("the wallpaper has no video")?;
        if !file.exists() {
            return Err(format!("{} is missing", file.display()));
        }
        let bell = bell.clone();
        let video = Video::open(&gpu, file, move || bell.ring())?;
        video.repeat(order.options.repeat);
        Ok(Self {
            screen: Screen::new(&gpu, size, false)?,
            paint: Paint::new(&gpu, &order.folders.assets, order.folders.cache.as_ref())?,
            gpu,
            video,
            builtin: builtin.clone(),
            frame: None,
            interval: None,
            waiting: true,
            stale: false,
            ready: false,
            finished: false,
            over: false,
        })
    }

    pub fn content(&self) -> IUnknown {
        self.screen.content()
    }

    /// The part of the video that fills the screen, if it does that without another shape or other colors.
    fn plain_part(&self) -> Option<[f32; 4]> {
        let [width, height] = self.video.size().map(|side| side.max(1) as f32);
        let screen = self.screen.surface();
        let shape = screen.width as f32 / screen.height as f32;
        let [left, bottom, right, top] =
            self.builtin.fit.edges([width, height], [screen.width as f32, screen.height as f32]);
        let covers = left >= 0.0 && bottom >= 0.0 && right <= width && top <= height;
        let keeps_shape = ((right - left) / (top - bottom) / shape - 1.0).abs() < 0.002;
        (covers && keeps_shape && self.builtin.colors.is_neutral()).then_some([
            left / width,
            1.0 - top / height,
            right / width,
            1.0 - bottom / height,
        ])
    }

    /// Puts the frame that is due, or the last one, into a picture for the screen.
    fn draw(&mut self, to: &Surface) -> Result<()> {
        if let Some(part) = self.plain_part() {
            self.frame = None;
            return self.video.draw(to, part);
        }
        let frame = match &self.frame {
            Some(frame) => frame,
            None => {
                let [width, height] = self.video.size();
                let frame = self.gpu.surface(width, height, FORMAT, false);
                self.frame.insert(frame.map_err(|error| format!("there is no memory for the video: {error}"))?)
            }
        };
        self.video.draw(frame, [0.0, 0.0, 1.0, 1.0])?;
        self.paint.fit(&frame.view, [frame.width as f32, frame.height as f32], &self.builtin, to)
    }
}

impl super::Player for Player {
    fn play(&mut self, _stage: &Stage, _seconds: f32) -> Result<()> {
        let events: Vec<_> = self.video.events().collect();
        for event in events {
            match event {
                Event::Loaded => {
                    self.interval = self.video.frame_rate().map(|rate| 1.0 / rate);
                    self.video.set_rate(f64::from(self.builtin.rate.max(0.05)));
                    self.video.play();
                }
                Event::Ready => {}
                Event::Finished => (self.finished, self.over) = (true, true),
                Event::Failed(error) => return Err(error),
            }
        }
        self.waiting = !self.video.has_frame();
        if !self.waiting || (self.stale && self.ready) {
            let to = self.screen.surface().clone();
            self.draw(&to)?;
            self.screen.present()?;
            (self.ready, self.stale) = (true, false);
        }
        Ok(())
    }

    fn set(&mut self, _changed: &BTreeMap<String, Value>, builtin: &Builtin) -> Result<()> {
        if self.builtin.rate != builtin.rate {
            self.video.set_rate(f64::from(builtin.rate.max(0.05)));
        }
        self.builtin = builtin.clone();
        self.stale = true;
        Ok(())
    }

    fn set_volume(&mut self, volume: f32) {
        self.video.set_volume(volume);
    }

    fn repeat(&mut self, repeat: bool) {
        self.video.repeat(repeat);
        if repeat && std::mem::take(&mut self.over) {
            self.video.play();
        }
    }

    fn pause(&mut self, paused: bool) {
        if paused {
            self.video.pause();
        } else if !self.over {
            self.video.play();
        }
    }

    fn is_ready(&self) -> bool {
        self.ready
    }

    fn interval(&self) -> Option<f64> {
        // Once a frame is late, it is asked for with each picture of the display.
        let interval = if self.ready && self.waiting { 0.0 } else { self.interval? };
        Some(interval / f64::from(self.builtin.rate.max(0.05)))
    }

    fn has_finished(&mut self) -> bool {
        std::mem::take(&mut self.finished)
    }

    fn picture(&mut self) -> Result<(Gpu, Surface)> {
        let Surface { width, height, .. } = *self.screen.surface();
        let surface = self.gpu.surface(width, height, FORMAT, false);
        let surface = surface.map_err(|error| format!("there is no memory for the picture: {error}"))?;
        self.draw(&surface)?;
        Ok((self.gpu.clone(), surface))
    }
}
