//! Puts the icon and the manifest into the programs.

fn main() {
    for file in ["program.rc", "program.manifest", "livewallpaper-rs.ico"] {
        println!("cargo::rerun-if-changed=assets/{file}");
    }
    let programs = ["livewallpaper-rs", "livewallpaper-rs-settings"];
    embed_resource::compile_for("assets/program.rc", programs, embed_resource::NONE).manifest_required().unwrap();
    embed_resource::compile_for_examples("assets/program.rc", embed_resource::NONE).manifest_required().unwrap();
}
