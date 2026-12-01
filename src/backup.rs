//! Atomic, verified whole-card backup to an unprivileged user's destination.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::ffi::CString;
use std::fs::{self, OpenOptions};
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
        ensure!(!sidecar.exists(), "backup checksum file already exists");
        let output = self.output.clone();
        self.staged
            .persist_noclobber(&output)
            .context("publish verified backup")?;
        let result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&sidecar)
                .context("create backup checksum file")?;
            let manifest = serde_json::json!({
                "format": "nibos-card-backup-v1",
                "archive": output.file_name().context("backup has no filename")?.to_string_lossy(),
                "archive_sha256": self.archive_sha256.clone(),
                "raw_sha256": self.raw_sha256.clone(),
                "raw_bytes": self.bytes,
            });
            writeln!(file, "{manifest}")?;
            file.sync_all()?;
            Ok::<_, anyhow::Error>(())
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(&output);
            let _ = fs::remove_file(&sidecar);
            return Err(error);
        }
        Ok(self.raw_sha256)
    }
}

pub fn stage_from<R: Read>(
    mut source: R,
    expected_bytes: u64,
    output: &Path,
    mut progress: impl FnMut(u64, u64),
) -> Result<StagedBackup> {
    check_destination(output, expected_bytes)?;
    let parent = output.parent().unwrap();
    let staged = NamedTempFile::new_in(parent).context("create backup staging file")?;
    let mut encoder = XzEncoder::new(staged.as_file().try_clone()?, 1);
    let mut raw_hash = Sha256::new();
    let mut buffer = vec![0_u8; CHUNK];
    let mut done = 0_u64;
    while done < expected_bytes {
        let n = source
            .read(&mut buffer[..(expected_bytes - done).min(CHUNK as u64) as usize])
            .context("read selected card for backup")?;
        ensure!(n > 0, "card ended before its reported capacity");
        encoder
            .write_all(&buffer[..n])
            .context("compress card backup")?;
        raw_hash.update(&buffer[..n]);
        done += n as u64;
        progress(done, expected_bytes);
    }
    let file = encoder.finish().context("finish compressed backup")?;
    file.sync_all().context("sync staged backup")?;
    let raw_sha256 = format!("{:x}", raw_hash.finalize());
    let mut archive_hash = Sha256::new();
    std::io::copy(&mut staged.reopen()?, &mut archive_hash).context("hash compressed backup")?;
    let archive_sha256 = format!("{:x}", archive_hash.finalize());
    let mut decoder = XzDecoder::new(staged.reopen()?);
    let mut verified = Sha256::new();
    let mut verified_bytes = 0_u64;
    loop {
        let n = decoder
            .read(&mut buffer)
            .context("verify compressed backup")?;
        if n == 0 {
            break;
        }
        verified.update(&buffer[..n]);
        verified_bytes += n as u64;
    }
    ensure!(
        verified_bytes == expected_bytes && format!("{:x}", verified.finalize()) == raw_sha256,
        "backup verification failed"
    );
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
    fn refuses_destination_without_full_card_capacity() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("card.img.xz");
        assert!(check_destination(&output, u64::MAX / 2).is_err());
        assert!(!output.exists());
    }
}
