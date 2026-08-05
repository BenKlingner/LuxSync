pub mod cli;
pub mod config;
pub mod diff;
pub mod gui;
pub mod install;
pub mod kind;
pub mod models;
pub mod scan;
pub mod sync_file;
pub mod sync_store;

#[cfg(feature = "cloud")]
pub mod cloud;

pub use cli::run;
