//! Domain models and Git capabilities of GitTree.
//!
//! Everything here is blocking and free of UI types: callers run it on a
//! worker thread. Input that comes from the user or from repository content is
//! validated at the public functions of this crate (ADR-0002, ADR-0004).

pub mod error;
pub mod git;
pub mod remote_url;
pub mod validate;

pub use error::{Error, Result};
