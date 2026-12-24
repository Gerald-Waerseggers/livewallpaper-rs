//! Draws a scene without showing it, and saves the picture.
//!
//! `cargo run --release --example screenshot -- <scene> <picture.png> [--size 1920x1080] [--time 5] [--set name=value]`
//!
//! `--only 12,15` draws nothing but the layers with these numbers. `--glow off`, `--glow simple` and `--glow full` choose
//! what happens to bright things.

use livewallpaper_rs::gpu::Gpu;
use livewallpaper_rs::picture::Picture;
use livewallpaper_rs::project::Project;
use livewallpaper_rs::quality::Quality;
use livewallpaper_rs::scene::render::scene::{Scene, Source};
use livewallpaper_rs::scene::value::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;

fn main() -> Result<(), String> {
    let mut names = Vec::new();
    let (mut size, mut time, mut properties) = ([1920, 1080], 5.0, BTreeMap::new());
    let mut only: Option<Vec<i64>> = None;
    let mut quality = Quality::default();
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        let mut value = || arguments.next().ok_or(format!("{argument} needs a value"));
        match argument.as_str() {
            "--size" => {
                let value = value()?;
                let (width, height) = value.split_once('x').ok_or("the size looks like 1920x1080")?;
                size = [width, height].map(|side| side.parse().unwrap_or(1080));
            }
            "--glow" => quality.glow = value()?.parse()?,
            "--time" => time = value()?.parse::<f32>().map_err(|error| error.to_string())?,
            "--only" => only = Some(value()?.split(',').filter_map(|id| id.parse().ok()).collect()),
            "--set" => {
                let value = value()?;
                let (name, value) = value.split_once('=').ok_or("a property looks like name=value")?;
                properties.insert(name.to_owned(), Value::Text(value.to_owned()));
            }
            _ => names.push(argument),
        }
    }
    let [scene, picture] = &names[..] else { return Err("give a scene and the name of a picture".to_owned()) };
    let assets = PathBuf::from(r"C:\Program Files (x86)\Steam\steamapps\common\wallpaper_engine\assets");
    let gpu = Gpu::new().map_err(|error| error.to_string())?;
    let start = Instant::now();
    let project = Project::of(scene.as_ref())?;
    let mut all = project.defaults();
    all.extend(properties);
    let source = Source {
        scene: project.file.clone().ok_or("this is only a preset")?,
        assets,
        cache: Some("target/shaders".into()),
        project: project.id,
        properties: all,
        shortcuts: project.shortcuts(),
        storage: Default::default(),
        quality,
    };
    let mut scene = Scene::open(&gpu, source, size)?;
    println!("loaded in {:?}", start.elapsed());
    if let Some(only) = only {
        let objects = &scene.world.objects;
        scene.world.order.retain(|&index| only.contains(&objects[index].id));
    }
    let surface =
        gpu.surface(size[0], size[1], DXGI_FORMAT_R8G8B8A8_UNORM, false).map_err(|error| error.to_string())?;
    let (mut drawn, frames) = (0, (time * 30.0) as usize);
    let start = Instant::now();
    for _ in 0..frames {
        scene.advance(1.0 / 30.0);
        if scene.prepare() {
            scene.draw(&surface);
            drawn += 1;
        }
    }
    println!("{drawn} of {frames} frames drawn in {:?}", start.elapsed());
    let pixels = gpu.read(&surface).map_err(|error| error.to_string())?;
    println!("finished after {:?}", start.elapsed());
    scene.problems.sort();
    scene.problems.dedup();
    scene.problems.iter().take(30).for_each(|problem| println!("  {problem}"));
    Picture { width: size[0], height: size[1], pixels }.save(picture.as_ref())
}
