//! Plays scenes.

use super::screen::{FORMAT, Screen};
use super::stage::Stage;
use super::{Folders, Order};
use crate::Result;
use crate::builtin::{Builtin, Colors};
use crate::filter::Paint;
use crate::gpu::{Gpu, Surface};
use crate::scene::render::scene::{Scene, Source};
use crate::scene::script::Storage;
use crate::scene::value::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use windows::core::IUnknown;

pub struct Player {
    gpu: Gpu,
    scene: Scene,
    screen: Screen,
    folders: Folders,
    rate: f32,
    colors: Colors,
    /// What the scene is drawn to when its colors are changed afterwards.
    canvas: Option<(Paint, Surface)>,
    /// Whether the picture has to be made again although the scene did not change.
    stale: bool,
    ready: bool,
    /// The files with what the scripts keep, for this wallpaper and for all of them.
    storage: Option<(PathBuf, PathBuf)>,
}

impl Player {
    pub fn open(order: &Order, size: [u32; 2], builtin: &Builtin) -> Result<Self> {
        let gpu = Gpu::new().map_err(|error| format!("the graphics card cannot be used: {error}"))?;
        let project = &order.project;
        let folder = order.folders.storage.as_ref().filter(|_| project.id > 0);
        let storage = folder.map(|folder| folder.join(format!("{}.json", project.id)));
        let shared = folder.map(|folder| folder.join("shared.json"));
        let kept = |file: &Option<PathBuf>| {
            let data = std::fs::read(file.as_ref()?).ok()?;
            serde_json::from_slice(&data).ok()
        };
        let source = Source {
            scene: project.file.clone().ok_or("the wallpaper has no scene")?,
            assets: order.folders.assets.clone(),
            cache: order.folders.cache.clone(),
            project: project.id,
            properties: order.values.clone(),
            shortcuts: project.shortcuts(),
            storage: Storage { own: kept(&storage).unwrap_or_default(), shared: kept(&shared).unwrap_or_default() },
            quality: order.options.quality,
        };
        let mut player = Self {
            scene: Scene::open(&gpu, source, size)?,
            screen: Screen::new(&gpu, size, false)?,
            folders: order.folders.clone(),
            rate: builtin.rate,
            colors: Colors::default(),
            canvas: None,
            stale: true,
            ready: false,
            storage: storage.zip(shared),
            gpu,
        };
        player.recolor(&builtin.colors)?;
        Ok(player)
    }

    pub fn content(&self) -> IUnknown {
        self.screen.content()
    }

    fn recolor(&mut self, colors: &Colors) -> Result<()> {
        if *colors == self.colors {
            return Ok(());
        }
        if colors.is_neutral() {
            self.canvas = None;
        } else if self.canvas.is_none() {
            let paint = Paint::new(&self.gpu, &self.folders.assets, self.folders.cache.as_ref())?;
            self.canvas = Some((paint, self.surface()?));
        }
        self.colors = colors.clone();
        self.stale = true;
        Ok(())
    }

    /// Another surface with the size of the screen.
    fn surface(&self) -> Result<Surface> {
        let Surface { width, height, .. } = *self.screen.surface();
        let surface = self.gpu.surface(width, height, FORMAT, false);
        surface.map_err(|error| format!("there is no memory for the picture: {error}"))
    }

    fn keep(&self, storage: &Storage) {
        let Some((own, shared)) = &self.storage else { return };
        if let Some(folder) = own.parent() {
            _ = std::fs::create_dir_all(folder);
        }
        for (file, values) in [(own, &storage.own), (shared, &storage.shared)] {
            if let Ok(data) = serde_json::to_vec(values) {
                _ = std::fs::write(file, data);
            }
        }
    }
}

impl super::Player for Player {
    fn play(&mut self, stage: &Stage, seconds: f32) -> Result<()> {
        self.scene.point(stage.pointer());
        self.scene.advance(seconds * self.rate);
        let changed = self.scene.prepare();
        if changed || self.stale {
            match &mut self.canvas {
                Some((paint, canvas)) => {
                    if changed || !self.ready {
                        self.scene.draw(canvas);
                    }
                    paint.recolor(canvas, &self.colors, self.screen.surface())?;
                }
                None => self.scene.draw(self.screen.surface()),
            }
            self.screen.present()?;
            self.stale = false;
            self.ready = true;
        }
        if let Some(storage) = self.scene.storage() {
            self.keep(&storage);
        }
        Ok(())
    }

    fn set(&mut self, changed: &BTreeMap<String, Value>, builtin: &Builtin) -> Result<()> {
        self.scene.set_properties(changed);
        self.rate = builtin.rate;
        self.recolor(&builtin.colors)
    }

    fn set_volume(&mut self, volume: f32) {
        self.scene.set_volume(volume);
    }

    fn pause(&mut self, paused: bool) {
        self.scene.pause(paused);
    }

    fn is_ready(&self) -> bool {
        self.ready
    }

    fn picture(&mut self) -> Result<(Gpu, Surface)> {
        let surface = self.surface()?;
        match &mut self.canvas {
            Some((paint, canvas)) => paint.recolor(canvas, &self.colors, &surface)?,
            None => self.scene.draw(&surface),
        }
        Ok((self.gpu.clone(), surface))
    }

    fn problems(&mut self) -> Vec<String> {
        std::mem::take(&mut self.scene.problems)
    }
}
