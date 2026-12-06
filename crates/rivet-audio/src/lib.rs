#![forbid(unsafe_code)]
//! Rivet audio: a small procedural synth mixer, a synthesized soundtrack and a cpal output
//! stream.

pub mod mixer;
pub mod music;
pub mod output;
pub mod songs;

pub use mixer::{Bus, Command, EngineVoice, Mixer, Sfx, engine_rpm};
pub use output::Audio;
pub use songs::{Theme, ThemeInfo};
