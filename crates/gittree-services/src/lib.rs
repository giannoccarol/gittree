//! Application services of GitTree built on top of `gittree-core`.

pub mod agents;
pub mod ai;
pub mod deep_link;
pub mod diagnostics;
pub mod executables;
pub mod hosting;
pub mod http;
pub mod keyring;
pub mod logging;
pub mod pty;
pub mod registry;
pub mod scanner;
pub mod single_instance;
pub mod storage;
pub mod terminal;
pub mod updates;
pub mod vault;
pub mod workspace;

pub use gittree_core::{Error, Result};

pub const VERSION: &str = env!("GITTREE_VERSION");
