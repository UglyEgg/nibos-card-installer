//! Compile the actual portable policy and native metadata code without a GUI.
//! No source copy or replacement implementation of the production checks.
#[path = "../../../src/platform/unix.rs"]
mod unix;
pub use unix::{PipeRead, available_space, ensure_unprivileged_gui, open_regular};

#[cfg(any(target_os = "macos", test))]
#[path = "../../../src/platform/metadata_process.rs"]
pub(crate) mod metadata_process;
#[path = "../../../src/platform/topology.rs"]
pub mod topology;
#[path = "../../../src/platform/topology_source/mod.rs"]
pub mod topology_source;

#[cfg(target_os = "macos")]
pub use crate::{macos_claim, macos_claimed_io, macos_lease, macos_media, native_io};
