//! Atlas Rust SDK facade.
//!
//! Feature crates are also available independently (`atlas-common`,
//! `atlas-auth`, `atlas-web` and the optional integration crates).  Re-exports
//! make the common case feel like the Java starter dependency.
pub use atlas_auth as auth;
pub use atlas_common as common;
pub use atlas_web as web;
