//! `taskctl` - a small, dependency-free task manager for the terminal.
//!
//! The crate is split so each piece can be tested on its own:
//!
//! - [`cli`] parses arguments and renders all user-facing output.
//! - [`store`] loads and saves the task file atomically.
//! - [`task`] holds the [`task::Task`] model.
//! - [`time`] formats Unix timestamps without pulling in a date library.
//! - [`ui`] decides colour and glyphs based on the terminal.
//! - [`error`] defines [`error::AppError`] and the process exit codes.

pub mod cli;
pub mod error;
pub mod store;
pub mod task;
pub mod time;
pub mod ui;
