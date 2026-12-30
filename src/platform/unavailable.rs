//! Fail-closed boundaries for platforms whose native card adapters are not implemented.
use crate::{
    compat::PreserveProof,
    image::CheckedImage,
    target::{InventoryEntry, Target},
    write::{DataMode, Progress},
};
use anyhow::{Result, bail};
use std::{io::Write, sync::atomic::AtomicBool};

fn unsupported<T>() -> Result<T> {
    bail!(
        "Physical card operations are not implemented on {}; image inspection is available, but writing, backup and eject are disabled",
        std::env::consts::OS
    )
}
pub mod target_backend {
    use super::*;
    pub fn inventory() -> Result<Vec<InventoryEntry>> {
        unsupported()
    }
    pub fn discover() -> Result<Vec<Target>> {
        unsupported()
    }
    pub fn revalidate(_: &Target) -> Result<Target> {
        unsupported()
    }
}
pub mod backend {
    use super::*;
    #[derive(Clone, Copy)]
    pub enum Operation {
        Write,
        Backup,
    }
    pub fn command(_: Operation) -> Result<std::process::Command> {
        unsupported()
    }
    pub fn inventory() -> Result<Vec<InventoryEntry>> {
        #[cfg(any(target_os = "macos", windows))]
        return Ok(
            crate::platform::inventory::collect(&crate::cancel::Token::default())?
                .desktop_inventory(),
        );
        #[cfg(not(any(target_os = "macos", windows)))]
        unsupported()
    }
    pub fn eject(_: &Target) -> Result<()> {
        unsupported()
    }
}
pub mod eject {
    use super::*;
    pub fn eject(_: &Target) -> Result<()> {
        unsupported()
    }
}
pub mod block {
    use super::*;
    pub fn probe_block(_: &Target, _: &CheckedImage) -> Result<PreserveProof> {
        unsupported()
    }
    pub fn stream_backup_block_cancellable(
        _: &Target,
        _: impl Write,
        _: &AtomicBool,
    ) -> Result<()> {
        unsupported()
    }
    pub fn write_block(
        _: &Target,
        _: &CheckedImage,
        _: DataMode,
        _: Option<&str>,
        _: &AtomicBool,
        _: impl FnMut(Progress),
    ) -> Result<()> {
        unsupported()
    }
}
pub mod helper {
    use super::*;
    pub use crate::protocol::{BackupRequest, PROTOCOL_VERSION, WriteRequest};
    pub fn run_stdin(_: bool) -> Result<()> {
        unsupported()
    }
    pub fn backup_request(_: &str, _: &AtomicBool) -> Result<()> {
        unsupported()
    }
}
pub mod broker {
    use super::*;
    pub fn client(_: bool) -> Result<()> {
        unsupported()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unavailable_adapter_never_constructs_an_elevated_command_or_discovers_devices() {
        for op in [backend::Operation::Write, backend::Operation::Backup] {
            assert!(backend::command(op).is_err());
        }
        assert!(target_backend::inventory().is_err());
        assert!(target_backend::discover().is_err());
        // No input read, path resolution or authorization occurs for legacy helper commands.
        assert!(helper::backup_request("not json", &AtomicBool::new(false)).is_err());
    }
}
