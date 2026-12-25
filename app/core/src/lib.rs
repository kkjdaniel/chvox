//! Live voice changer: talk, and another voice says your words a moment later.
//!
//! Microphone -> `streamer` -> `vox` -> `audio::Player` for the cable and the headset.
pub mod audio;
pub mod download;
pub mod engine;
pub mod keys;
pub mod models;
pub mod session;
pub mod settings;
pub mod streamer;
pub mod system;
pub mod update;
pub mod voices;
pub mod vox;
pub mod words;
