//! Cinder: a fast, lightweight terminal emulator.

pub mod app;
pub mod cli;
pub mod color;
pub mod config;
pub mod font;
pub mod gl;
pub mod keys;
pub mod pty;
pub mod render;
pub mod term;

/// Version and git revision, as printed by `cinder --version`.
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("CINDER_GIT_REV"), ")");
