//! Windows test glue: compile the actual GUI-side primitives without Slint.
#[path = "../../../src/platform/windows.rs"]
pub mod windows;
pub use crate::windows_helper_entry;
pub use windows::{PipeRead, ensure_unprivileged_gui, open_regular};
#[path = "../../../src/platform/metadata_process.rs"]
pub(crate) mod metadata_process;
pub use crate::windows_helper_trust;

#[path = "../../../src/platform/windows_launcher.rs"]
pub mod windows_launcher;

pub use crate::windows_bootstrap_gate;

#[path = "../../../src/platform/windows_control.rs"]
pub mod windows_control;

#[path = "../../../src/platform/windows_storage.rs"]
pub mod windows_storage;

#[path = "../../../src/platform/windows_media.rs"]
pub mod windows_media;

pub use crate::{native_io, sector_io};

#[path = "../../../src/platform/topology.rs"]
pub mod topology;
#[path = "../../../src/platform/topology_source/mod.rs"]
pub mod topology_source;
