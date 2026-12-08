//! Shared logic for `cas`: where things live, which accounts exist, what is
//! shared between them, and the last usage each one reported.
//!
//! Nothing here reads or writes Claude credentials. An account is a
//! `CLAUDE_CONFIG_DIR` folder that Claude Code itself logged in to.

pub mod fmt;
pub mod links;
pub mod paths;
pub mod poll;
pub mod profile;
pub mod select;
pub mod settings;
pub mod setup;
pub mod state;
pub mod switch;
pub mod trust;

pub use paths::Paths;
pub use profile::{Config, Profile, DEFAULT};
