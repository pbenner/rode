//! Native host services, independent of GUI and persistent session ownership.
#![warn(missing_docs)]
pub mod agent_catalog;
pub mod agent_commands;
pub mod agent_files;
pub mod agent_styles;
pub mod agent_undo;
/// Pinned bubblewrap fallback available through the native helper's early dispatch.
pub use rode_bwrap as bwrap;
pub mod command;
pub mod connection;
mod coordinator;
pub mod debugger;
pub mod directory_watch;
pub mod environment;
pub mod extensions;
pub mod files;
pub mod gpu;
pub mod host_identity;
pub mod landlock;
pub mod languages;
pub mod latex;
pub mod locking;
pub mod marp;
pub mod mise;
pub mod paths;
pub mod persistence;
pub mod private_tmp;
pub mod project;
pub mod runtime_cache;
pub mod sandbox;
pub mod shared_folders;
pub mod slurm;
pub mod supervisor;
pub mod temporary;
pub mod transfer;
pub mod vault;
