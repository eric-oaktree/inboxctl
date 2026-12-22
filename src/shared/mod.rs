//! Modules that belong to no one program.
//!
//! Everything under `shared/` is written to be copied into another
//! project as a directory: nothing here names anything outside it. The
//! one rule, kept by `tests/shared_isolation.rs`, is that no file below
//! this one reaches past it — no `crate::` path but `crate::shared::`,
//! and no `super::` chain that climbs above `shared`. What a module needs
//! from the program arrives as an argument, a type parameter, or a hook the
//! program installs at startup.
//!
//! Text a module writes for the reader — a parser's error —
//! travels with the module rather than living in the
//! program's `labels`, since a module that cannot be copied without its
//! copy is not a module that can be copied.
//!
//! The program's name comes from `CARGO_PKG_NAME`, so a copy of a module
//! names the program it is compiled into without being edited.

pub mod ansi;
pub mod color;
pub mod config_file;
pub mod debug_log;
pub mod dirs;
pub mod editor_command;
pub mod flags;
pub mod installation;
pub mod login_env;
pub mod rules_engine;
pub mod text_edit;
pub mod version;

#[cfg(feature = "gui")]
pub mod clipboard;
#[cfg(feature = "gui")]
pub mod draw;
#[cfg(all(feature = "gui", feature = "external-editors"))]
pub mod editor_backend;
#[cfg(feature = "gui")]
pub mod font;
#[cfg(feature = "gui")]
pub mod keys;
#[cfg(feature = "gui")]
pub mod present;
#[cfg(feature = "gui")]
pub mod widgets;

/// The program these modules are compiled into, as its package manifest
/// names it. Directories and diagnostics are named after it.
pub const APP_NAME: &str = env!("CARGO_PKG_NAME");
