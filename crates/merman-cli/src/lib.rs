//! Command implementation for the `merman-cli` executable.
//!
//! Rust integrations use the `merman` crate.

#![allow(
    clippy::result_large_err,
    reason = "CliError preserves the facade's rich render diagnostics for command-line callers."
)]

mod app;
#[cfg(feature = "markdown")]
mod batch;
mod capabilities;
mod cli;
mod commands;
mod config;
mod diagnostics;
mod error;
#[cfg(feature = "fixes")]
mod fix;
mod input;
mod invocation;
mod io;
#[cfg(feature = "markdown")]
mod markdown;
#[cfg(feature = "network-icons")]
mod network;
#[cfg(any(feature = "svg", feature = "ascii"))]
mod operation;
mod output;
#[cfg(any(feature = "svg", feature = "ascii"))]
mod render;
mod resources;
mod runtime;
#[cfg(feature = "rustdoc")]
mod rustdoc;
#[cfg(any(feature = "svg", feature = "ascii"))]
mod theme;
#[cfg(feature = "markdown")]
mod transaction;

#[doc(hidden)]
pub use app::run_system;
