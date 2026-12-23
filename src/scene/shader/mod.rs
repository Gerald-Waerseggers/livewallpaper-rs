//! The shaders of a scene: reads them, works out their settings and turns them into something the graphics card runs.

pub mod compile;
mod lighting;
pub mod preprocess;
pub mod program;
pub mod translate;
