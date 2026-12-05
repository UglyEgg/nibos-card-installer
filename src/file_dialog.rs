//! Native chooser configuration. Selection never opens a card or writes a file.
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Image,
    Checksums,
    Backup,
}

impl Kind {
    pub fn from_index(index: i32) -> Option<Self> {
        match index {
            0 => Some(Self::Image),
            1 => Some(Self::Checksums),
            2 => Some(Self::Backup),
            _ => None,
        }
    }

    pub fn dialog(self, current: &str) -> rfd::AsyncFileDialog {
        let path = Path::new(current);
        let mut dialog = rfd::AsyncFileDialog::new().set_title(match self {
            Self::Image => "Choose a nibOS image",
            Self::Checksums => "Choose the matching release SHA256SUMS",
            Self::Backup => "Choose a new whole-card backup file",
        });
        if let Some(parent) = path.parent().filter(|p| p.is_dir()) {
            dialog = dialog.set_directory(parent);
        }
        match self {
            Self::Image => dialog.add_filter("Compressed card images (*.img.xz)", &["xz"]),
            // SHA256SUMS has no extension; an extension filter would hide it.
            Self::Checksums => dialog.add_filter("All files — select SHA256SUMS", &["*"]),
            Self::Backup => dialog
                .add_filter("Card backups (*.img.xz)", &["xz"])
                .set_file_name(
                    path.file_name()
                        .and_then(|s| s.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("tf1-backup.img.xz"),
                ),
        }
    }

    pub async fn choose(self, dialog: rfd::AsyncFileDialog) -> Option<PathBuf> {
        let selected = match self {
            Self::Backup => dialog.save_file().await,
            _ => dialog.pick_file().await,
        };
        selected.map(|file| file.path().to_owned())
    }
}

pub fn selected_path(kind: Kind, path: PathBuf) -> Result<String> {
    ensure!(path.is_absolute(), "choose an absolute file path");
    let mut text = path
        .to_str()
        .context("this filename cannot be represented in the installer; choose a UTF-8 filename")?
        .to_owned();
    if kind == Kind::Backup {
        if !text.ends_with(".img.xz") {
            if text.ends_with(".xz") {
                text.truncate(text.len() - 3);
            }
            text.push_str(if text.ends_with(".img") {
                ".xz"
            } else {
                ".img.xz"
            });
        }
        // Save dialogs may offer replacement. The installer never overwrites
        // a backup, even if replacement was accepted in the host dialog.
        match std::fs::symlink_metadata(&text) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => anyhow::bail!("backup destination already exists; choose a new filename"),
            Err(e) => return Err(e).context("check chosen backup destination"),
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backup_names_are_complete_and_existing_files_are_never_overwritten() {
        let d = tempfile::tempdir().unwrap();
        for name in ["card", "card.xz", "card.img", "card.img.xz"] {
            assert_eq!(
                selected_path(Kind::Backup, d.path().join(name)).unwrap(),
                d.path().join("card.img.xz").to_str().unwrap()
            );
        }
        let path = d.path().join("card.img.xz");
        std::fs::write(&path, b"keep").unwrap();
        assert!(selected_path(Kind::Backup, path.clone()).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"keep");
    }
    #[cfg(unix)]
    #[test]
    fn backup_dangling_links_are_not_available_destinations() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("card.img.xz");
        std::os::unix::fs::symlink(d.path().join("absent"), &path).unwrap();
        assert!(selected_path(Kind::Backup, path).is_err());
    }
    #[test]
    fn open_selections_preserve_paths_with_spaces_and_reject_lossy_names() {
        let path = tempfile::tempdir()
            .unwrap()
            .path()
            .join("My images/SHA256SUMS");
        assert_eq!(
            selected_path(Kind::Checksums, path.clone()).unwrap(),
            path.to_str().unwrap()
        );
        assert!(selected_path(Kind::Image, PathBuf::from("relative.img.xz")).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let bad = PathBuf::from(std::ffi::OsString::from_vec(
                b"/example/\xff.img.xz".to_vec(),
            ));
            assert!(selected_path(Kind::Image, bad).is_err());
        }
    }
}
