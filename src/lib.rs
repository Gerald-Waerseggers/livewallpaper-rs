//! Plays live wallpapers on the Windows desktop.

pub mod mapped;
pub mod scene;

/// Errors are plain text: they end up in the log or in a message to the user.
pub type Result<T> = std::result::Result<T, String>;
