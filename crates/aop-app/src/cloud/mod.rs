//! The account and live collaboration.
//!
//! Signing in (device keys, OAuth with PKCE, the token store) is the shell's,
//! in `alterion_shell::cloud`, and is re-exported here whole so the rest of
//! the crate reaches it as `crate::cloud` as it always has. What is Open
//! Project's own is the collaboration on top of it: the sync client, the live
//! socket, the links a shared plan travels as, and the local bookkeeping that
//! keeps a plan and its server in step.

pub use alterion_shell::cloud::*;

pub mod collab;
pub mod dunespan;
pub mod health;
pub mod link;
pub mod live;
pub mod local;
pub mod share;
pub mod work;
