//! Shared base for the app, the worker and the AI tool.
pub mod client;
pub mod download;
pub mod files;
#[cfg(not(feature = "installed"))]
pub mod guard;
pub mod hash;
pub mod json;
pub mod lang;
pub mod link;
pub mod log;
pub mod model;
pub mod signature;
pub mod skill;
pub mod time;
