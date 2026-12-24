//! endlaser: generative, music-driven laser shows.

// Unsafe code could forge a `SafeFrame` past the safety stage. The one
// exception (mapping font files) is marked where it stands.
#![deny(unsafe_code)]

pub mod analysis;
pub mod app;
pub mod audio;
pub mod decode;
pub mod effects;
pub mod egg;
pub mod flight;
pub mod font;
#[cfg(test)]
mod guard;
#[cfg(test)]
mod hostile_tests;
pub mod laser;
pub mod lasercube;
pub mod lasers;
pub mod lrclib;
pub mod lyrics;
pub mod matrix;
pub mod midi;
pub mod neon;
pub mod now_playing;
pub mod outputs;
pub mod render;
pub mod safety;
#[cfg(test)]
mod safety_tests;
pub mod scan;
pub mod settings;
pub mod show;
pub mod smil;
pub mod songs;
pub mod songtext;
pub mod splash;
pub mod svg;
pub mod title;
pub mod trench;
pub mod zone_dialog;
