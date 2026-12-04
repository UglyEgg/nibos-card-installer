//! Verified whole-card backup with exclusive archive and manifest publication.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::ffi::CString;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;
use xz2::{read::XzDecoder, write::XzEncoder};

const CHUNK: usize = 4 * 1024 * 1024;
const SPARE: u64 = 1024 * 1024 * 1024;

pub fn check_destination(output: &Path, expected_bytes: u64) -> Result<()> {
    ensure!(expected_bytes > 0, "card capacity is zero");
    ensure!(
        output.extension().is_some_and(|ext| ext == "xz"),
        "backup name must end in .img.xz"
    );
    ensure!(!output.exists(), "backup file already exists");
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .context("backup needs a destination directory")?;
    ensure!(
        parent.is_dir(),
        "backup destination directory does not exist"
    );
    let path =
        CString::new(parent.as_os_str().as_bytes()).context("invalid backup destination path")?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: statvfs writes to the supplied valid pointer and reads a terminated path.
    let result = unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) };
    ensure!(result == 0, "cannot check backup destination capacity");
    // SAFETY: statvfs succeeded and initialized the structure.
    let stat = unsafe { stat.assume_init() };
    let available = stat.f_bavail.saturating_mul(stat.f_frsize);
    ensure!(
        available >= expected_bytes.saturating_add(SPARE),
        "backup destination needs at least the card capacity plus 1 GiB free"
    );
    Ok(())
}

pub struct StagedBackup {
    staged: NamedTempFile,
    output: PathBuf,
    raw_sha256: String,
    archive_sha256: String,
    bytes: u64,
}

impl StagedBackup {
    pub fn publish(self) -> Result<String> {
        let sidecar = self.output.with_extension("xz.manifest.json");
        let parent = self
            .output
            .parent()
            .context("backup has no destination directory")?;
        let mut metadata = NamedTempFile::new_in(parent).context("stage backup checksum file")?;
        let manifest = serde_json::json!({
            "format": "nibos-card-backup-v1",
            "archive": self.output.file_name().context("backup has no filename")?.to_string_lossy(),
            "archive_sha256": self.archive_sha256.clone(),
            "raw_sha256": self.raw_sha256.clone(),
            "raw_bytes": self.bytes,
        });
        writeln!(metadata, "{manifest}").context("write staged backup checksum file")?;
        metadata
            .as_file()
            .sync_all()
            .context("sync staged backup checksum file")?;

        // Both inodes are complete before either final name is acquired. A failed
        // no-replace publication owns only its staging file, never the rejected name.
        self.staged
            .persist_noclobber(&self.output)
            .context("publish verified backup")?;
        if let Err(error) = metadata.persist_noclobber(&sidecar) {
            // The archive name was acquired above. The colliding manifest was not.
            fs::remove_file(&self.output).context(
                "backup manifest publication failed and archive rollback failed; a verified archive remains without its manifest",
            )?;
            return Err(error).context("publish backup checksum file");
        }
        Ok(self.raw_sha256)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Capturing { done: u64, total: u64 },
    Flushing,
    Hashing { done: u64, total: u64 },
    Verifying { done: u64, total: u64 },
}
pub fn stage_from<R: Read>(
    source: R,
    expected_bytes: u64,
    output: &Path,
    mut progress: impl FnMut(u64, u64),
) -> Result<StagedBackup> {
    stage_cancellable(
        source,
        expected_bytes,
        output,
        &crate::cancel::Token::default(),
        |event| {
            if let Progress::Capturing { done, total } = event {
                progress(done, total);
            }
        },
    )
}
pub fn stage_cancellable<R: Read>(
    mut source: R,
    expected_bytes: u64,
    output: &Path,
    cancel: &crate::cancel::Token,
    mut progress: impl FnMut(Progress),
) -> Result<StagedBackup> {
    cancel.check()?;
    check_destination(output, expected_bytes)?;
    let parent = output.parent().unwrap();
    let staged = NamedTempFile::new_in(parent).context("create backup staging file")?;
    let mut encoder = XzEncoder::new(staged.as_file().try_clone()?, 1);
    let mut raw_hash = Sha256::new();
    let mut buffer = vec![0_u8; CHUNK];
    let mut done = 0_u64;
    progress(Progress::Capturing {
        done: 0,
        total: expected_bytes,
    });
    while done < expected_bytes {
        cancel.check()?;
        let n = source
            .read(&mut buffer[..(expected_bytes - done).min(CHUNK as u64) as usize])
            .context("read selected card for backup")?;
        ensure!(n > 0, "card ended before its reported capacity");
        encoder
            .write_all(&buffer[..n])
            .context("compress card backup")?;
        raw_hash.update(&buffer[..n]);
        done += n as u64;
        progress(Progress::Capturing {
            done,
            total: expected_bytes,
        });
    }
    cancel.check()?;
    progress(Progress::Flushing);
    let file = encoder.finish().context("finish compressed backup")?;
    file.sync_all().context("sync staged backup")?;
    let raw_sha256 = format!("{:x}", raw_hash.finalize());
    let mut archive_hash = Sha256::new();
    let mut archive = staged.reopen()?;
    let total = archive.metadata()?.len();
    let mut done = 0;
    progress(Progress::Hashing { done, total });
    loop {
        cancel.check()?;
        let n = archive
            .read(&mut buffer)
            .context("hash compressed backup")?;
        if n == 0 {
            break;
        }
        archive_hash.update(&buffer[..n]);
        done += n as u64;
        progress(Progress::Hashing { done, total });
    }
    let archive_sha256 = format!("{:x}", archive_hash.finalize());
    let mut decoder = XzDecoder::new(staged.reopen()?);
    let mut verified = Sha256::new();
    let mut verified_bytes = 0_u64;
    progress(Progress::Verifying {
        done: 0,
        total: expected_bytes,
    });
    loop {
        cancel.check()?;
        let n = decoder
            .read(&mut buffer)
            .context("verify compressed backup")?;
        if n == 0 {
            break;
        }
        verified.update(&buffer[..n]);
        verified_bytes += n as u64;
        progress(Progress::Verifying {
            done: verified_bytes,
            total: expected_bytes,
        });
    }
    ensure!(
        verified_bytes == expected_bytes && format!("{:x}", verified.finalize()) == raw_sha256,
        "backup verification failed"
    );
    cancel.check()?;
    Ok(StagedBackup {
        staged,
        output: output.to_owned(),
        raw_sha256,
        archive_sha256,
        bytes: expected_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn publishes_only_verified_complete_backup() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("card.img.xz");
        let raw = vec![0x5a; 64 * 1024];
        let staged = stage_from(
            Cursor::new(raw.clone()),
            raw.len() as u64,
            &output,
            |_, _| {},
        )
        .unwrap();
        assert!(!output.exists());
        let hash = staged.publish().unwrap();
        assert_eq!(hash, format!("{:x}", Sha256::digest(&raw)));
        assert!(output.exists());
        let mut restored = Vec::new();
        XzDecoder::new(fs::File::open(&output).unwrap())
            .read_to_end(&mut restored)
            .unwrap();
        assert_eq!(restored, raw);
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(output.with_extension("xz.manifest.json")).unwrap())
                .unwrap();
        assert_eq!(manifest["raw_sha256"], hash);
        assert_eq!(manifest["raw_bytes"], raw.len());
    }

    #[test]
    fn short_read_leaves_no_published_backup() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("card.img.xz");
        assert!(stage_from(Cursor::new([1_u8; 32]), 64, &output, |_, _| {}).is_err());
        assert!(!output.exists());
    }

    #[test]
    fn publication_rejects_foreign_manifest_names_without_touching_them() {
        use std::os::unix::fs::symlink;
        for kind in ["file", "symlink", "dangling-symlink", "directory"] {
            let dir = tempfile::tempdir().unwrap();
            let output = dir.path().join("card.img.xz");
            let sidecar = output.with_extension("xz.manifest.json");
            let target = dir.path().join("foreign-target");
            fs::write(&target, b"FOREIGN-TARGET").unwrap();
            let staged = stage_from(Cursor::new([7; 64]), 64, &output, |_, _| {}).unwrap();
            match kind {
                "file" => fs::write(&sidecar, b"FOREIGN-MANIFEST").unwrap(),
                "symlink" => symlink(&target, &sidecar).unwrap(),
                "dangling-symlink" => symlink(dir.path().join("absent"), &sidecar).unwrap(),
                _ => fs::create_dir(&sidecar).unwrap(),
            }
            assert!(staged.publish().is_err(), "{kind}");
            assert!(!output.exists());
            assert!(sidecar.symlink_metadata().is_ok(), "{kind} must survive");
            assert_eq!(fs::read(&target).unwrap(), b"FOREIGN-TARGET");
            if kind == "file" {
                assert_eq!(fs::read(&sidecar).unwrap(), b"FOREIGN-MANIFEST");
            }
            if kind.contains("symlink") {
                assert!(sidecar.is_symlink());
            }
            if kind == "directory" {
                assert!(sidecar.is_dir());
            }
            // Retry after the owner resolves the collision; no stale staged files remain.
            if kind == "directory" {
                fs::remove_dir(&sidecar).unwrap();
            } else {
                fs::remove_file(&sidecar).unwrap();
            }
            stage_from(Cursor::new([7; 64]), 64, &output, |_, _| {})
                .unwrap()
                .publish()
                .unwrap();
            assert!(output.exists() && sidecar.is_file());
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
        }
    }

    #[test]
    fn competing_publications_preserve_one_complete_pair() {
        use std::sync::{Arc, Barrier};
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("card.img.xz");
        let barrier = Arc::new(Barrier::new(3));
        let mut children = Vec::new();
        for byte in [0x17, 0x63] {
            let staged = stage_from(Cursor::new([byte; 1024]), 1024, &output, |_, _| {}).unwrap();
            let barrier = barrier.clone();
            children.push(std::thread::spawn(move || {
                barrier.wait();
                staged.publish().is_ok()
            }));
        }
        barrier.wait();
        let winners = children
            .into_iter()
            .map(|child| child.join().expect("publisher thread panicked"))
            .filter(|ok| *ok)
            .count();
        assert_eq!(winners, 1);
        let mut raw = Vec::new();
        XzDecoder::new(fs::File::open(&output).unwrap())
            .read_to_end(&mut raw)
            .unwrap();
        assert!(raw == vec![0x17; 1024] || raw == vec![0x63; 1024]);
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(output.with_extension("xz.manifest.json")).unwrap())
                .unwrap();
        assert_eq!(
            manifest["raw_sha256"],
            format!("{:x}", Sha256::digest(&raw))
        );
        assert_eq!(
            manifest["archive_sha256"],
            format!("{:x}", Sha256::digest(fs::read(&output).unwrap()))
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn refuses_destination_without_full_card_capacity() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("card.img.xz");
        assert!(check_destination(&output, u64::MAX / 2).is_err());
        assert!(!output.exists());
    }
    #[test]
    fn cancellation_in_every_backup_phase_removes_staging_without_publication() {
        for phase in 0..4 {
            let dir = tempfile::tempdir().unwrap();
            let output = dir.path().join("new.img.xz");
            let old = dir.path().join("old.img.xz");
            std::fs::write(&old, b"keep").unwrap();
            let token = crate::cancel::Token::default();
            let signal = token.clone();
            let result = stage_cancellable(
                Cursor::new(vec![7; 65536]),
                65536,
                &output,
                &token,
                |event| {
                    if matches!(
                        (phase, event),
                        (0, Progress::Capturing { .. })
                            | (1, Progress::Flushing)
                            | (2, Progress::Hashing { .. })
                            | (3, Progress::Verifying { .. })
                    ) {
                        signal.request();
                    }
                },
            );
            let error = result.err().expect("cancelled staging must not succeed");
            assert!(crate::cancel::is_cancelled(&error), "{error:#}");
            assert!(!output.exists());
            assert!(!output.with_extension("xz.manifest.json").exists());
            assert_eq!(std::fs::read(old).unwrap(), b"keep");
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }
    #[test]
    fn cancel_before_publication_drops_verified_staging_and_late_cancel_cannot_interrupt_commit() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("card.img.xz");
        let token = crate::cancel::Token::default();
        let staged =
            stage_cancellable(Cursor::new(vec![7; 4096]), 4096, &output, &token, |_| {}).unwrap();
        token.request();
        assert!(token.commit().is_err());
        drop(staged);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        let token = crate::cancel::Token::default();
        let staged =
            stage_cancellable(Cursor::new(vec![7; 4096]), 4096, &output, &token, |_| {}).unwrap();
        token.commit().unwrap();
        assert!(!token.request());
        staged.publish().unwrap();
        assert!(output.exists());
        assert!(output.with_extension("xz.manifest.json").exists());
    }
}
