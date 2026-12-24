//! Lists all wallpapers that the program finds.
//!
//! `cargo run --release --example library`

use livewallpaper_rs::library::Library;
use livewallpaper_rs::settings;

fn main() {
    let start = std::time::Instant::now();
    let library = Library::find(&settings::Library::default());
    let items = library.all();
    println!("{} wallpapers after {:?}, Wallpaper Engine is in {:?}", items.len(), start.elapsed(), library.engine);
    for item in items {
        let size = item.size.map_or(String::new(), |size| format!("{:.1} MB", size as f64 / 1e6));
        let project = item.project;
        println!(
            "{:>10}  {:?} {:?} {size} \"{}\" {:?}",
            item.name, item.origin, project.kind, project.title, item.problem
        );
    }
}
