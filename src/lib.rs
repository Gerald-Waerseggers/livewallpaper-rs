//! Plays live wallpapers from the Steam Workshop on the Windows desktop.

pub mod builtin;
pub mod gpu;
pub mod mapped;
pub mod picture;
pub mod project;
pub mod scene;

/// Errors are texts for the log and for the settings window.
pub type Result<T> = std::result::Result<T, String>;
