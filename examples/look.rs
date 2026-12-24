//! Prints what the program knows about other programs, and what it would do about them.

use livewallpaper_rs::arrangement::places;
use livewallpaper_rs::display;
use livewallpaper_rs::rules::{Eyes, Known, judge, programs};
use livewallpaper_rs::settings::{Settings, default_path};
use livewallpaper_rs::show::stage::SpotKind;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn main() -> Result<(), String> {
    let file = std::env::args().nth(1).map(PathBuf::from).or_else(default_path);
    let settings = file.map(|file| Settings::load(&file)).transpose()?.flatten().unwrap_or_default();
    let displays = display::all();
    for display in &displays {
        println!("{display:?}");
    }
    let areas: Vec<_> = displays.iter().map(|display| display.area).collect();
    let mut eyes = Eyes::default();
    // Some things only count after a while.
    for _ in 0..3 {
        let started = Instant::now();
        let situation = eyes.look(&settings, &areas, Known::default(), started);
        let time = started.elapsed();
        println!("{situation:#?}\nlooked for {time:?}");
        let places = places(&settings.desktop, &displays, &SpotKind::Desktop);
        println!("{:?}", judge(&settings, &places, &situation));
        std::thread::sleep(Duration::from_millis(700));
    }
    println!("{:?}", programs());
    Ok(())
}
