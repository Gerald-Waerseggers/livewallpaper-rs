//! Shows what is in a scene package. `describe <package>` lists the files, `describe <package> <name>` prints one of
//! them, and `describe <package> --out <folder>` writes all of them to a folder.

use livewallpaper_rs::Result;
use livewallpaper_rs::scene::pkg::Package;
use std::io::Write;
use std::path::Path;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        [package] => {
            let package = Package::open(Path::new(package))?;
            println!("version {}", package.version());
            for (name, size) in package.list() {
                println!("{size:>12}  {name}");
            }
        }
        [package, "--out", folder] => {
            let package = Package::open(Path::new(package))?;
            for (name, _) in package.list() {
                // The names come from the Workshop, so none of them may lead out of the folder.
                let inside = Path::new(name).components().all(|part| matches!(part, std::path::Component::Normal(_)));
                if !inside {
                    println!("skipped {name}");
                    continue;
                }
                let path = Path::new(folder).join(name);
                std::fs::create_dir_all(path.parent().unwrap()).map_err(|error| error.to_string())?;
                std::fs::write(&path, &*package.get(name).unwrap()).map_err(|error| error.to_string())?;
            }
        }
        [package, name] => {
            let package = Package::open(Path::new(package))?;
            let contents = package.get(name).ok_or("there is no such file in the package")?;
            std::io::stdout().write_all(&contents).map_err(|error| error.to_string())?;
        }
        _ => return Err("usage: describe <package> [<name> | --out <folder>]".to_owned()),
    }
    Ok(())
}
