//! Prints the settings that the program would take over from Wallpaper Engine.

use livewallpaper_rs::import;
use livewallpaper_rs::library::Library;

fn main() -> Result<(), String> {
    println!("{}", import::read(&Library::find(&Default::default()))?.to_toml());
    Ok(())
}
