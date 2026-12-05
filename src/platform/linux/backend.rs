//! Native authorization selection. Packaged GUI code never elevates its own image.
use anyhow::{Context, Result, ensure};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path};
use std::process::Command;

pub const HOST_HELPER: &str = "/usr/local/libexec/nibos-card-helper";
#[derive(Clone, Copy)]
pub enum Operation {
    Write,
    Backup,
}
impl Operation {
    pub(crate) fn argument(self) -> &'static str {
        match self {
            Self::Write => "--write-helper-stdin",
            Self::Backup => "--backup-helper-stdin",
        }
    }
}

fn trusted_metadata(meta: &fs::Metadata) -> bool {
    meta.uid() == 0 && meta.permissions().mode() & 0o022 == 0 && !meta.file_type().is_symlink()
}

/// All path components must be administrator-controlled, including the executable.
pub fn validate_installed_helper(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute()
            && path
                .components()
                .all(|c| matches!(c, Component::RootDir | Component::Normal(_))),
        "invalid installed helper path"
    );
    for (index, ancestor) in path.ancestors().enumerate() {
        let meta = fs::symlink_metadata(ancestor).with_context(|| {
            format!("inspect installed helper component {}", ancestor.display())
        })?;
        ensure!(
            trusted_metadata(&meta),
            "helper path must be root-owned, non-writable by other users, and contain no symlinks"
        );
        if index == 0 {
            ensure!(
                meta.is_file() && meta.permissions().mode() & 0o111 != 0,
                "installed helper is not executable"
            );
        } else {
            ensure!(meta.is_dir(), "helper ancestor is not a directory");
        }
    }
    Ok(())
}

pub fn command(operation: Operation) -> Result<Command> {
    if Path::new("/.flatpak-info").exists() {
        let mut command = Command::new(std::env::current_exe()?);
        command.arg(match operation {
            Operation::Write => "--broker-write-stdin",
            Operation::Backup => "--broker-backup-stdin",
        });
        return Ok(command);
    }
    #[cfg(feature = "dev-self-helper")]
    let executable = std::env::current_exe()?;
    #[cfg(not(feature = "dev-self-helper"))]
    let executable = {
        validate_installed_helper(Path::new(HOST_HELPER)).context(
            "install the matching administrator-owned card helper before writing; the desktop app remains unprivileged")?;
        std::path::PathBuf::from(HOST_HELPER)
    };
    let mut command = Command::new("/usr/bin/pkexec");
    command.arg(executable).arg(operation.argument());
    Ok(command)
}

pub(crate) fn native_command(operation: Operation) -> Result<Command> {
    validate_installed_helper(Path::new(HOST_HELPER))?;
    let mut command = Command::new("/usr/bin/pkexec");
    command.arg(HOST_HELPER).arg(operation.argument());
    Ok(command)
}
pub fn inventory() -> Result<Vec<crate::target::InventoryEntry>> {
    if Path::new("/.flatpak-info").exists() {
        crate::broker::inventory()
    } else {
        crate::target::inventory()
    }
}
pub fn eject(target: &crate::target::Target) -> Result<()> {
    if Path::new("/.flatpak-info").exists() {
        crate::broker::eject(target)
    } else {
        crate::eject::eject(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn user_owned_symlink_and_writable_helper_paths_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("helper");
        fs::write(&binary, b"fixture only").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(validate_installed_helper(&binary).is_err());
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(&binary, &alias).unwrap();
        assert!(validate_installed_helper(&alias).is_err());
        assert!(validate_installed_helper(Path::new("relative-helper")).is_err());
        assert!(validate_installed_helper(Path::new("/usr/local/../helper")).is_err());
    }
    #[test]
    fn only_fixed_operations_are_constructed() {
        assert_eq!(Operation::Write.argument(), "--write-helper-stdin");
        assert_eq!(Operation::Backup.argument(), "--backup-helper-stdin");
    }
}
