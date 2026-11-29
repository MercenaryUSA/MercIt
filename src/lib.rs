//! MercIt: fast, keyboard-first screen capture and annotation for Windows.
//!
//! Platform-independent modules (geometry, pixel effects, annotation model,
//! session logic, settings) are unit tested on any OS. Everything touching Win32
//! lives under [`win`].

pub mod annotation;
pub mod filename;
pub mod geometry;
pub mod hotkey;
pub mod icon_art;
pub mod image;
pub mod session;
pub mod settings;
pub mod toolbar;

#[cfg(windows)]
pub mod win;
