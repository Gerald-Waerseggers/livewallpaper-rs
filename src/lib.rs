//! Plays live wallpapers from the Steam Workshop on the Windows desktop.

pub mod audio;
pub mod builtin;
pub mod desktop;
pub mod display;
pub mod filter;
pub mod gpu;
pub mod mapped;
pub mod media;
pub mod picture;
pub mod project;
pub mod quality;
pub mod scene;
pub mod show;
pub mod sound;
pub mod video;

/// Errors are texts for the log and for the settings window.
pub type Result<T> = std::result::Result<T, String>;
