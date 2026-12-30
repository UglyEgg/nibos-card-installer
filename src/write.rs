use crate::compat::{probe, verify_preserved};
use crate::image::{CheckedImage, PreparedSource};
use crate::provision;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, Ordering};

const CHUNK: usize = 4 * 1024 * 1024;
const MIB: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DataMode {
    Fresh,
    Preserve,
}

#[derive(Clone, Copy)]
pub(crate) struct WriteOptions<'a> {
    pub(crate) data_mode: DataMode,
    pub(crate) provision_text: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    StagingImage,
    Preparing,
    Writing,
    Flushing,
    Verifying,
    Provisioning,
    VerifyingProvision,
    Complete,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StagingImage => "staging image",
            Self::Preparing => "preparing",
            Self::Writing => "writing",
            Self::Flushing => "flushing",
            Self::Verifying => "verifying",
            Self::Provisioning => "provisioning",
            Self::VerifyingProvision => "verifying provision",
            Self::Complete => "complete",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Progress {
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
}

pub(crate) fn cancelled(flag: &AtomicBool) -> Result<()> {
    if flag.load(Ordering::Relaxed) {
        bail!("write cancelled; the card may be incomplete")
    }
    Ok(())
}

fn zero_at<D: Write + Seek>(device: &mut D, offset: u64, size: u64) -> Result<()> {
    device.seek(SeekFrom::Start(offset))?;
    let zeros = vec![0_u8; 1024 * 1024];
    let mut left = size;
    while left > 0 {
        let n = left.min(zeros.len() as u64) as usize;
        device
            .write_all(&zeros[..n])
            .context("clear stale card metadata")?;
        left -= n as u64;
    }
    Ok(())
}

fn verify_zero_at<D: Read + Seek>(device: &mut D, offset: u64, size: u64) -> Result<()> {
    device.seek(SeekFrom::Start(offset))?;
    let mut buffer = vec![0_u8; 1024 * 1024];
    let mut left = size;
    while left > 0 {
        let n = left.min(buffer.len() as u64) as usize;
        device
            .read_exact(&mut buffer[..n])
            .context("read cleared card metadata")?;
        ensure!(
            buffer[..n].iter().all(|byte| *byte == 0),
            "stale card metadata survived write"
        );
        left -= n as u64;
    }
    Ok(())
}

/// The only byte-writing routine. The caller owns a bound, exclusive target handle.
/// A failed call leaves the destination explicitly incomplete; it cannot roll back bytes.
pub fn write_to<D: Read + Write + Seek>(
    device: &mut D,
    device_size: u64,
    image: &CheckedImage,
    cancel: &AtomicBool,
    progress: impl FnMut(Progress),
) -> Result<()> {
    write_to_mode(
        device,
        device_size,
        image,
        DataMode::Fresh,
        cancel,
        progress,
    )
}

pub fn write_to_mode<D: Read + Write + Seek>(
    device: &mut D,
    device_size: u64,
    image: &CheckedImage,
    mode: DataMode,
    cancel: &AtomicBool,
    progress: impl FnMut(Progress),
) -> Result<()> {
    write_to_mode_with_provision(device, device_size, image, mode, None, cancel, progress)
}

pub fn write_to_mode_with_provision<D: Read + Write + Seek>(
    device: &mut D,
    device_size: u64,
    image: &CheckedImage,
    mode: DataMode,
    provision_text: Option<&str>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(Progress),
) -> Result<()> {
    write_to_with_flush(
        device,
        device_size,
        image,
        WriteOptions {
            data_mode: mode,
            provision_text,
        },
        cancel,
        &mut progress,
        |device| device.flush().context("flush card writes"),
    )
}

fn write_to_with_flush<D: Read + Write + Seek>(
    device: &mut D,
    device_size: u64,
    image: &CheckedImage,
    options: WriteOptions<'_>,
    cancel: &AtomicBool,
    progress: impl FnMut(Progress),
    flush: impl FnMut(&mut D) -> Result<()>,
) -> Result<()> {
    let prepared = PreparedImage {
        image,
        source: PreparedSource::new(image, cancel)?,
    };
    write_prepared(
        device,
        device_size,
        prepared,
        options,
        cancel,
        progress,
        flush,
    )
}

pub(crate) struct PreparedImage<'a> {
    pub(crate) image: &'a CheckedImage,
    pub(crate) source: PreparedSource,
}

pub(crate) fn write_prepared<D: Read + Write + Seek>(
    device: &mut D,
    device_size: u64,
    prepared: PreparedImage<'_>,
    options: WriteOptions<'_>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(Progress),
    mut flush: impl FnMut(&mut D) -> Result<()>,
) -> Result<()> {
    let PreparedImage { image, source } = prepared;
    let mut decoder = source.into_decoder()?;
    ensure!(
        device_size >= image.data_start + MIB,
        "card has no room for its data partition"
    );
    ensure!(
        image.raw_bytes < image.data_start,
        "image overlaps data partition"
    );
    cancelled(cancel)?;
    progress(Progress {
        phase: Phase::Preparing,
        done: 0,
        total: image.raw_bytes,
    });
    cancelled(cancel)?;

    // Reject incompatible data before touching the card.
    let proof = if options.data_mode == DataMode::Preserve {
        Some(probe(device, device_size, image)?)
    } else {
        None
    };
    if options.data_mode == DataMode::Fresh {
        zero_at(device, image.data_start, MIB)?;
        zero_at(device, device_size - MIB, MIB)?;
    } else {
        // Only the backup GPT is outside p6. Clearing a whole MiB here would
        // overwrite the end of a full-sized data partition.
        zero_at(device, device_size - 33 * 512, 33 * 512)?;
    }
    cancelled(cancel)?;

    device.seek(SeekFrom::Start(0))?;
    let mut buffer = vec![0_u8; CHUNK];
    let mut raw_hash = Sha256::new();
    let mut written = 0_u64;
    loop {
        cancelled(cancel)?;
        let n = decoder
            .read(&mut buffer)
            .context("decompress image during write")?;
        if n == 0 {
            break;
        }
        written = written
            .checked_add(n as u64)
            .context("image size overflow")?;
        ensure!(written <= image.raw_bytes, "image grew after review");
        raw_hash.update(&buffer[..n]);
        device
            .write_all(&buffer[..n])
            .context("write image to card")?;
        progress(Progress {
            phase: Phase::Writing,
            done: written,
            total: image.raw_bytes,
        });
    }
    ensure!(written == image.raw_bytes, "image shortened after review");
    ensure!(
        format!("{:x}", raw_hash.finalize()) == image.raw_sha256,
        "image changed after review"
    );
    progress(Progress {
        phase: Phase::Flushing,
        done: written,
        total: image.raw_bytes,
    });
    flush(device)?;
    cancelled(cancel)?;

    device.seek(SeekFrom::Start(0))?;
    let mut read_hash = Sha256::new();
    let mut left = image.raw_bytes;
    while left > 0 {
        cancelled(cancel)?;
        let n = left.min(CHUNK as u64) as usize;
        device
            .read_exact(&mut buffer[..n])
            .context("read card for verification")?;
        read_hash.update(&buffer[..n]);
        left -= n as u64;
        progress(Progress {
            phase: Phase::Verifying,
            done: image.raw_bytes - left,
            total: image.raw_bytes,
        });
    }
    ensure!(
        format!("{:x}", read_hash.finalize()) == image.raw_sha256,
        "read-back differs from the image"
    );
    if let Some(proof) = proof {
        verify_preserved(device, &proof)?;
        verify_zero_at(device, device_size - 33 * 512, 33 * 512)?;
    } else {
        verify_zero_at(device, image.data_start, MIB)?;
        verify_zero_at(device, device_size - MIB, MIB)?;
    }
    if let Some(text) = options.provision_text {
        cancelled(cancel)?;
        progress(Progress {
            phase: Phase::Provisioning,
            done: 0,
            total: 1,
        });
        cancelled(cancel)?;
        provision::write_and_verify(device, image, text, &mut flush)?;
        progress(Progress {
            phase: Phase::VerifyingProvision,
            done: 1,
            total: 1,
        });
    }
    cancelled(cancel)?;
    progress(Progress {
        phase: Phase::Complete,
        done: image.raw_bytes,
        total: image.raw_bytes,
    });
    Ok(())
}

pub use crate::platform::block::{probe_block, stream_backup_block_cancellable, write_block};

#[cfg(any(target_os = "linux", test))]
pub(crate) fn finish_with_cleanup(
    result: Result<()>,
    cleanup: impl FnOnce() -> Result<()>,
) -> Result<()> {
    match result {
        Ok(()) => Ok(()),
        Err(error) => match cleanup() {
            Ok(()) => Err(error),
            Err(cleanup) => Err(error.context(format!(
                "cleanup sync also failed: {cleanup:#}; card may be incomplete"
            ))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{Edition, PartitionSpan};
    use std::io::Cursor;
    use xz2::write::XzEncoder;

    fn test_image(raw: &[u8], data_start: u64) -> (tempfile::TempDir, CheckedImage) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dslot-test-rg-ds-plus.img.xz");
        let file = File::create(&path).unwrap();
        let mut encoder = XzEncoder::new(file, 1);
        encoder.write_all(raw).unwrap();
        encoder.finish().unwrap();
        let image = CheckedImage {
            path: path.clone(),
            compressed_sha256: format!("{:x}", Sha256::digest(std::fs::read(&path).unwrap())),
            raw_sha256: format!("{:x}", Sha256::digest(raw)),
            raw_bytes: raw.len() as u64,
            data_start,
            system_partitions: [PartitionSpan {
                start_lba: 1,
                end_lba: 2,
            }; 5],
            edition: Edition::DSlot,
            version: "test".into(),
        };
        (dir, image)
    }

    #[test]
    fn fresh_write_clears_old_data_and_verifies() {
        let raw = vec![0x5a; 4096];
        let (_dir, image) = test_image(&raw, 8192);
        let mut output = Cursor::new(vec![0x33; 3 * MIB as usize]);
        let mut phases = Vec::new();
        write_to(&mut output, 3 * MIB, &image, &AtomicBool::new(false), |p| {
            phases.push(p.phase)
        })
        .unwrap();
        assert_eq!(&output.get_ref()[..raw.len()], &raw);
        assert!(
            output.get_ref()[8192..8192 + MIB as usize]
                .iter()
                .all(|v| *v == 0)
        );
        assert_eq!(phases.last(), Some(&Phase::Complete));
    }

    #[test]
    fn cancellation_before_write_preserves_destination() {
        let (_dir, image) = test_image(&[7; 4096], 8192);
        let mut output = Cursor::new(vec![0x33; 3 * MIB as usize]);
        let result = write_to(&mut output, 3 * MIB, &image, &AtomicBool::new(true), |_| {});
        assert!(result.is_err());
        assert!(output.get_ref().iter().all(|v| *v == 0x33));
    }

    #[test]
    fn cancellation_at_each_reported_phase_never_acknowledges_completion() {
        let mut raw = vec![0_u8; 18 * MIB as usize];
        fatfs::format_volume(
            Cursor::new(&mut raw[MIB as usize..17 * MIB as usize]),
            fatfs::FormatVolumeOptions::new(),
        )
        .unwrap();
        let (_dir, mut image) = test_image(&raw, 20 * MIB);
        image.system_partitions[1] = PartitionSpan {
            start_lba: MIB / 512,
            end_lba: 17 * MIB / 512 - 1,
        };
        for phase in [
            Phase::Preparing,
            Phase::Writing,
            Phase::Flushing,
            Phase::Verifying,
            Phase::Provisioning,
            Phase::VerifyingProvision,
        ] {
            let mut destination = tempfile::tempfile().unwrap();
            destination.set_len(24 * MIB).unwrap();
            destination.write_all(b"untouched").unwrap();
            let cancel = AtomicBool::new(false);
            let mut seen = Vec::new();
            let result = write_to_mode_with_provision(
                &mut destination,
                24 * MIB,
                &image,
                DataMode::Fresh,
                Some("timezone = \"UTC\"\n"),
                &cancel,
                |p| {
                    seen.push(p.phase);
                    if p.phase == phase {
                        cancel.store(true, Ordering::Relaxed);
                    }
                },
            );
            assert!(seen.contains(&phase), "did not reach {phase:?}: {result:?}");
            assert!(result.is_err(), "cancelled at {phase:?}");
            assert!(!seen.contains(&Phase::Complete));
            if phase == Phase::Preparing {
                destination.seek(SeekFrom::Start(0)).unwrap();
                let mut bytes = [0; 9];
                destination.read_exact(&mut bytes).unwrap();
                assert_eq!(&bytes, b"untouched");
            }
        }
    }

    #[test]
    fn too_small_target_is_unchanged() {
        let (_dir, image) = test_image(&[7; 4096], 8192);
        let mut output = Cursor::new(vec![0x33; 4096]);
        assert!(write_to(&mut output, 4096, &image, &AtomicBool::new(false), |_| {}).is_err());
        assert!(output.get_ref().iter().all(|v| *v == 0x33));
    }

    #[test]
    fn disposable_regular_file_write_and_readback() {
        let (_dir, image) = test_image(&vec![0x7a; 16 * 1024], 32 * 1024);
        let output = tempfile::tempfile().unwrap();
        output.set_len(3 * MIB).unwrap();
        let mut output = output;
        write_to(
            &mut output,
            3 * MIB,
            &image,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        output.seek(SeekFrom::Start(0)).unwrap();
        let mut prefix = vec![0; 16 * 1024];
        output.read_exact(&mut prefix).unwrap();
        assert!(prefix.iter().all(|byte| *byte == 0x7a));
        output.seek(SeekFrom::Start(image.data_start)).unwrap();
        let mut old_data = vec![0xff; MIB as usize];
        output.read_exact(&mut old_data).unwrap();
        assert!(old_data.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn shared_writer_and_provisioning_use_sector_io_without_false_completion() {
        use crate::platform::sector_io::{Geometry, SectorDevice, SectorIo};
        use std::io;
        struct Disk {
            file: File,
            sector: usize,
            fail_sync: bool,
        }
        impl Disk {
            fn check(&self, offset: u64, bytes: &[u8]) {
                assert!(offset.is_multiple_of(self.sector as u64));
                assert!(bytes.len().is_multiple_of(self.sector));
                assert!((bytes.as_ptr() as usize).is_multiple_of(65536));
            }
        }
        impl SectorDevice for Disk {
            fn geometry(&mut self) -> io::Result<Geometry> {
                Ok(Geometry {
                    capacity: self.file.metadata()?.len(),
                    sector: self.sector,
                    alignment: 65536,
                })
            }
            fn read_aligned(&mut self, offset: u64, bytes: &mut [u8]) -> io::Result<()> {
                self.check(offset, bytes);
                self.file.seek(SeekFrom::Start(offset))?;
                self.file.read_exact(bytes)
            }
            fn write_aligned(&mut self, offset: u64, bytes: &[u8]) -> io::Result<()> {
                self.check(offset, bytes);
                self.file.seek(SeekFrom::Start(offset))?;
                self.file.write_all(bytes)
            }
            fn synchronize(&mut self) -> io::Result<()> {
                if self.fail_sync {
                    Err(io::Error::other("injected native synchronization failure"))
                } else {
                    self.file.sync_all()
                }
            }
        }
        let mut raw = vec![0_u8; 18 * MIB as usize];
        raw[..MIB as usize].fill(0x5a);
        fatfs::format_volume(
            Cursor::new(&mut raw[MIB as usize..17 * MIB as usize]),
            fatfs::FormatVolumeOptions::new(),
        )
        .unwrap();
        let (_dir, mut image) = test_image(&raw, 20 * MIB);
        image.system_partitions[1] = PartitionSpan {
            start_lba: MIB / 512,
            end_lba: 17 * MIB / 512 - 1,
        };
        let text = "[wifi]\nssid = \"Sector test\"\npassword = \"disposable-test\"\n";
        for sector in [512, 4096] {
            for failure in ["none", "sync", "cancel"] {
                let mut witness = tempfile::tempfile().unwrap();
                witness.write_all(&vec![0x33; 24 * MIB as usize]).unwrap();
                let mut device = SectorIo::new(Disk {
                    file: witness.try_clone().unwrap(),
                    sector,
                    fail_sync: failure == "sync",
                })
                .unwrap();
                let cancel = AtomicBool::new(false);
                let mut phases = Vec::new();
                let result = write_to_mode_with_provision(
                    &mut device,
                    24 * MIB,
                    &image,
                    DataMode::Fresh,
                    Some(text),
                    &cancel,
                    |p| {
                        phases.push(p.phase);
                        if failure == "cancel" && p.phase == Phase::Writing {
                            cancel.store(true, Ordering::Relaxed);
                        }
                    },
                );
                drop(device);
                assert_eq!(
                    result.is_ok(),
                    failure == "none",
                    "{sector}/{failure}: {result:?}"
                );
                assert_eq!(phases.contains(&Phase::Complete), failure == "none");
                if failure != "none" {
                    continue;
                }
                witness.rewind().unwrap();
                let mut observed = Vec::new();
                witness.read_to_end(&mut observed).unwrap();
                assert_eq!(&observed[..MIB as usize], &raw[..MIB as usize]);
                assert!(
                    observed[20 * MIB as usize..21 * MIB as usize]
                        .iter()
                        .all(|b| *b == 0)
                );
                let boot = Cursor::new(&mut observed[MIB as usize..17 * MIB as usize]);
                let fs = fatfs::FileSystem::new(boot, fatfs::FsOptions::new()).unwrap();
                let mut provision = String::new();
                fs.root_dir()
                    .open_file("provision.toml")
                    .unwrap()
                    .read_to_string(&mut provision)
                    .unwrap();
                assert_eq!(provision, text);
            }
        }
    }

    #[test]
    fn writer_completes_only_after_provision_readback() {
        let mut raw = vec![0_u8; 18 * MIB as usize];
        fatfs::format_volume(
            Cursor::new(&mut raw[MIB as usize..17 * MIB as usize]),
            fatfs::FormatVolumeOptions::new(),
        )
        .unwrap();
        let (_dir, mut image) = test_image(&raw, 20 * MIB);
        image.system_partitions[1] = PartitionSpan {
            start_lba: MIB / 512,
            end_lba: 17 * MIB / 512 - 1,
        };
        let settings = crate::provision::Settings::from_form(
            "TestNet",
            "correct horse",
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIN5ZmKEUPNxLeq8mi7VYyk9F1oj1bV0G9Ae/s+H7Osnx test",
        )
        .unwrap()
        .unwrap();
        let text = settings.render().unwrap();
        let mut destination = Cursor::new(vec![0x33; 24 * MIB as usize]);
        let mut phases = Vec::new();
        write_to_mode_with_provision(
            &mut destination,
            24 * MIB,
            &image,
            DataMode::Fresh,
            Some(&text),
            &AtomicBool::new(false),
            |progress| phases.push(progress.phase),
        )
        .unwrap();
        assert_eq!(phases.last(), Some(&Phase::Complete));
        assert!(phases.contains(&Phase::Provisioning));
        assert!(phases.contains(&Phase::VerifyingProvision));
        assert_eq!(&destination.get_ref()[..MIB as usize], &raw[..MIB as usize]);
    }

    #[test]
    fn readback_mismatch_is_a_failure() {
        let (_dir, image) = test_image(&[0x5a; 4096], 8192);
        let mut output = Cursor::new(vec![0x33; 3 * MIB as usize]);
        let result = write_to_with_flush(
            &mut output,
            3 * MIB,
            &image,
            WriteOptions {
                data_mode: DataMode::Fresh,
                provision_text: None,
            },
            &AtomicBool::new(false),
            |_| {},
            |device| {
                device.get_mut()[0] ^= 0xff;
                Ok(())
            },
        );
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("read-back differs")
        );
    }

    #[test]
    fn cancellation_during_write_never_completes() {
        let (_dir, image) = test_image(&vec![0x5a; CHUNK + 4096], (CHUNK + 8192) as u64);
        let mut output = Cursor::new(vec![0x33; 8 * MIB as usize]);
        let cancel = AtomicBool::new(false);
        let mut complete = false;
        let result = write_to(&mut output, 8 * MIB, &image, &cancel, |progress| {
            if progress.phase == Phase::Writing {
                cancel.store(true, Ordering::Relaxed);
            }
            complete |= progress.phase == Phase::Complete;
        });
        assert!(result.is_err());
        assert!(!complete);
    }

    #[test]
    fn stale_data_header_readback_is_a_failure() {
        let (_dir, image) = test_image(&[0x5a; 4096], 8192);
        let mut output = Cursor::new(vec![0x33; 3 * MIB as usize]);
        let result = write_to_with_flush(
            &mut output,
            3 * MIB,
            &image,
            WriteOptions {
                data_mode: DataMode::Fresh,
                provision_text: None,
            },
            &AtomicBool::new(false),
            |_| {},
            |device| {
                device.get_mut()[8192] = 1;
                Ok(())
            },
        );
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("stale card metadata")
        );
    }
    #[test]
    fn source_failure_before_staging_preserves_all_destination_bytes() {
        #[cfg(unix)]
        let failures = ["missing", "truncated", "replaced", "fifo"].as_slice();
        #[cfg(windows)]
        let failures = ["missing", "truncated", "replaced"].as_slice();
        for &failure in failures {
            let (_dir, image) = test_image(&[0x5a; 4096], 8192);
            match failure {
                "missing" => std::fs::remove_file(&image.path).unwrap(),
                "truncated" => File::options()
                    .write(true)
                    .open(&image.path)
                    .unwrap()
                    .set_len(1)
                    .unwrap(),
                "replaced" => {
                    let replacement = image.path.with_extension("replacement");
                    std::fs::write(&replacement, b"different bytes").unwrap();
                    std::fs::rename(replacement, &image.path).unwrap();
                }
                #[cfg(unix)]
                "fifo" => {
                    std::fs::remove_file(&image.path).unwrap();
                    let path =
                        std::ffi::CString::new(image.path.as_os_str().as_encoded_bytes()).unwrap();
                    // SAFETY: valid NUL-terminated disposable path; no device target.
                    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
                }
                _ => unreachable!(),
            }
            let mut output = Cursor::new(vec![0x33; 3 * MIB as usize]);
            let mut phases = Vec::new();
            assert!(
                write_to(&mut output, 3 * MIB, &image, &AtomicBool::new(false), |p| {
                    phases.push(p.phase)
                })
                .is_err()
            );
            assert!(output.get_ref().iter().all(|v| *v == 0x33), "{failure}");
            assert!(!phases.contains(&Phase::Complete));
        }
    }

    #[test]
    fn private_snapshot_survives_path_replacement_and_in_place_source_changes() {
        for in_place in [false, true] {
            let raw = vec![0x5a; 4096];
            let (_dir, image) = test_image(&raw, 8192);
            let mut output = tempfile::tempfile().unwrap();
            output.set_len(3 * MIB).unwrap();
            let mut changed = false;
            write_to(
                &mut output,
                3 * MIB,
                &image,
                &AtomicBool::new(false),
                |event| {
                    if event.phase == Phase::Preparing {
                        if in_place {
                            std::fs::write(&image.path, b"changed in place").unwrap();
                        } else {
                            std::fs::remove_file(&image.path).unwrap();
                            std::fs::write(&image.path, b"new pathname contents").unwrap();
                        }
                        changed = true;
                    }
                },
            )
            .unwrap();
            assert!(changed);
            output.seek(SeekFrom::Start(0)).unwrap();
            let mut actual = vec![0; raw.len()];
            output.read_exact(&mut actual).unwrap();
            assert_eq!(actual, raw);
        }
    }

    #[test]
    fn failed_cleanup_retains_both_causes_without_fabricating_success() {
        let error = finish_with_cleanup(Err(anyhow::anyhow!("original write cancelled")), || {
            anyhow::bail!("fixture sync I/O failure")
        })
        .unwrap_err();
        let diagnostic = format!("{error:#}");
        assert!(diagnostic.contains("original write cancelled"));
        assert!(diagnostic.contains("fixture sync I/O failure"));
        assert!(diagnostic.contains("card may be incomplete"));
        let error =
            finish_with_cleanup(Err(anyhow::anyhow!("original failure")), || Ok(())).unwrap_err();
        assert_eq!(error.to_string(), "original failure");
        finish_with_cleanup(Ok(()), || panic!("success does not run error cleanup")).unwrap();
    }
    #[test]
    fn image_preflight_and_file_write_work_on_a_small_thread_stack() {
        let (directory, image) = test_image(&[0x5a; 4096], 8192);
        std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(move || {
                let _keep_files_alive = directory;
                // This invalid-layout fixture still exercises hash/decompression working buffers.
                assert!(crate::image::inspect(&image.path, &image.compressed_sha256).is_err());
                let mut output = Cursor::new(vec![0x33; 3 * MIB as usize]);
                let mut phases = Vec::new();
                write_to(&mut output, 3 * MIB, &image, &AtomicBool::new(false), |p| {
                    phases.push(p.phase)
                })
                .unwrap();
                assert_eq!(phases.last(), Some(&Phase::Complete));
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
