//! Native backup composition. Admission and authenticated transport are separate:
//! the helper owns only a read lease, the desktop owns archive paths/publication.
use crate::{backup, cancel};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom, Write};

/// A capability produced by native admission, never by a caller-supplied path.
/// Implementations must retain insertion identity and exclusive media ownership.
/// Each Read/Seek must verify the opened capability's binding (as SectorIo does);
/// revalidate additionally checks admission/topology before and after capture.
/// No writable capability is required to capture a backup.
pub trait ReadLease: Read + Seek {
    fn capacity(&self) -> u64;
    fn revalidate(&mut self) -> Result<()>;
    fn release(self) -> Result<()>;
}

/// A summary is sent only after successful release. Receiving it is insufficient:
/// the controller must also close the stream and finish its owned helper session.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capture {
    pub bytes: u64,
    pub raw_sha256: String,
}
#[derive(Debug)]
struct CleanupUnconfirmed;
impl std::fmt::Display for CleanupUnconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("backup source cleanup was not confirmed")
    }
}
impl std::error::Error for CleanupUnconfirmed {}
pub(crate) fn cleanup_confirmed(error: &anyhow::Error) -> bool {
    !error.chain().any(|cause| cause.is::<CleanupUnconfirmed>())
}
struct Held<L: ReadLease>(Option<L>);
impl<L: ReadLease> Drop for Held<L> {
    fn drop(&mut self) {
        if let Some(lease) = self.0.take() {
            let _ = lease.release();
        }
    }
}

/// Helper-side bounded raw capture. The authenticated transport must provide
/// cancellable, deadline-bounded writes; this function never opens a destination.
/// Capacity policy and system protection are admission's responsibility. Allowing
/// a small regular-file composition test here does not admit a small native disk.
pub fn capture<L: ReadLease>(
    lease: L,
    expected_bytes: u64,
    mut destination: impl Write,
    cancel: &cancel::Token,
    mut progress: impl FnMut(u64, u64),
) -> Result<Capture> {
    let mut held = Held(Some(lease));
    let result = (|| {
        cancel.check()?;
        let lease = held.0.as_mut().unwrap();
        ensure!(
            expected_bytes > 0
                && expected_bytes <= 2_000_000_000_000
                && expected_bytes.is_multiple_of(512),
            "invalid reviewed backup capacity"
        );
        ensure!(
            lease.capacity() == expected_bytes,
            "backup capacity changed"
        );
        lease.revalidate()?;
        ensure!(
            lease.seek(SeekFrom::Start(0))? == 0,
            "backup did not start at sector zero"
        );
        let mut hash = Sha256::new();
        // Storage I/O is independent of the transport's frame size. Native
        // adapters revalidate the retained device on each actual I/O; reading a
        // whole bounded block avoids repeating that work once per small frame.
        // Keep this off the Windows thread stack. Output adapters split writes
        // into their own cancellable, bounded transport frames.
        let mut buffer = vec![0_u8; 1024 * 1024];
        let mut done = 0_u64;
        progress(done, expected_bytes);
        while done < expected_bytes {
            cancel.check()?;
            let limit = (expected_bytes - done).min(buffer.len() as u64) as usize;
            let count = match lease.read(&mut buffer[..limit]) {
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                value => value.context("read retained backup source")?,
            };
            ensure!(count > 0, "card ended before its reviewed capacity");
            destination
                .write_all(&buffer[..count])
                .context("stream card backup")?;
            hash.update(&buffer[..count]);
            done += count as u64;
            progress(done, expected_bytes);
        }
        cancel.check()?;
        lease.revalidate()?;
        ensure!(
            lease.capacity() == expected_bytes,
            "backup capacity changed"
        );
        destination.flush().context("flush backup transport")?;
        cancel.check()?;
        Ok(Capture {
            bytes: done,
            raw_sha256: format!("{:x}", hash.finalize()),
        })
    })();
    // Every ordinary failure explicitly awaits release. Drop is a panic fallback,
    // never the evidence used to authorize successful archive publication.
    let cleanup = held.0.take().unwrap().release();
    match (result, cleanup) {
        (Ok(capture), Ok(())) => Ok(capture),
        (Err(primary), Ok(())) => Err(primary),
        (Ok(_), Err(cleanup)) => Err(cleanup).context(CleanupUnconfirmed),
        (Err(primary), Err(cleanup)) => {
            // Cleanup failure takes precedence over a clean-cancellation label.
            Err(cleanup
                .context(format!(
                    "backup capture failed: {primary:#}; source release also failed"
                ))
                .context(CleanupUnconfirmed))
        }
    }
}

/// Desktop-side staging. `finish` must consume the authenticated terminal
/// summary, close the channel and verify completion of the same owned helper.
/// This happens before offline archive finalization and verification, so the
/// privileged session is not retained during potentially lengthy decompression.
/// It is called on both success and failure: false means cancel the capture and
/// await cleanup; an aborted capture may return None. True requires a summary.
/// No completed archive is published on a missing receipt, digest disagreement,
/// cancellation or cleanup error. The existing XZ/manifest format is unchanged.
pub fn stage(
    source: impl Read,
    expected_bytes: u64,
    output: &std::path::Path,
    cancel: &cancel::Token,
    progress: impl FnMut(backup::Progress),
    finish: impl FnOnce(bool) -> Result<Option<Capture>>,
) -> Result<backup::StagedBackup> {
    let mut finish = Some(finish);
    let staged = backup::stage_after_capture(
        source,
        expected_bytes,
        output,
        cancel,
        progress,
        |bytes, digest| {
            let capture = finish.take().unwrap()(true)
                .context("confirm native backup helper completion")?
                .context("native backup completion summary is missing")?;
            ensure!(
                capture.bytes == bytes && capture.raw_sha256 == digest,
                "native capture disagrees with the independently captured backup"
            );
            Ok(())
        },
    );
    // If capture failed, the helper must still be cancelled/drained/finished.
    // After successful capture it is already finished: offline errors need no
    // further privileged operation or second completion callback.
    if let Some(finish) = finish.take() {
        let completion = finish(false).context("confirm native backup helper completion");
        return match (staged, completion) {
            (Err(primary), Ok(_)) => Err(primary),
            (Err(primary), Err(completion)) => Err(completion.context(format!(
                "backup staging failed: {primary:#}; helper completion also failed"
            ))),
            (Ok(_), _) => unreachable!("successful staging did not finish capture"),
        };
    }
    staged
}

#[cfg(target_os = "macos")]
type NativeLease = crate::platform::macos_lease::Lease;
#[cfg(windows)]
type NativeLease = crate::platform::windows_media::Lease;

/// Native read-only backup capability. Construction applies the existing card
/// admission policy; neither the raw handle nor a writable API is exposed.
#[cfg(any(target_os = "macos", windows))]
pub struct NativeSource(NativeLease);
#[cfg(target_os = "macos")]
impl NativeSource {
    pub fn prepare(
        choice: &crate::platform::macos_media::Choice,
        large_ack: bool,
        allow_unmount: bool,
        cancel: &cancel::Token,
    ) -> Result<Self> {
        cancel.check()?;
        Ok(Self(NativeLease::prepare(
            choice,
            choice.capacity,
            large_ack,
            allow_unmount,
            crate::platform::macos_claimed_io::DataAccess::ReadOnly,
            cancel,
        )?))
    }
}
#[cfg(windows)]
impl NativeSource {
    pub fn prepare(
        choice: &crate::platform::windows_media::Choice,
        large_ack: bool,
        allow_dismount: bool,
        cancel: &cancel::Token,
    ) -> Result<Self> {
        cancel.check()?;
        crate::media_policy::validate_card_capacity(choice.capacity)?;
        Ok(Self(NativeLease::prepare_read_only(
            choice,
            choice.capacity,
            large_ack,
            allow_dismount,
            cancel,
        )?))
    }
}
#[cfg(any(target_os = "macos", windows))]
impl Read for NativeSource {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(bytes)
    }
}
#[cfg(any(target_os = "macos", windows))]
impl Seek for NativeSource {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        self.0.seek(position)
    }
}
#[cfg(any(target_os = "macos", windows))]
impl ReadLease for NativeSource {
    fn capacity(&self) -> u64 {
        self.0.capacity()
    }
    fn revalidate(&mut self) -> Result<()> {
        self.0.revalidate()
    }
    fn release(self) -> Result<()> {
        self.0.release()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::File,
        io::{self, Cursor},
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn cancelled_native_backup_never_starts_admission() {
        let cancel = cancel::Token::default();
        cancel.request();
        #[cfg(target_os = "macos")]
        let choice = crate::platform::macos_media::Choice {
            bsd_name: "disk4294967295".into(),
            registry_id: 1,
            capacity: 32_000_000_000,
        };
        #[cfg(windows)]
        let choice = crate::platform::windows_media::Choice {
            number: u32::MAX,
            interface_path: "not an interface".into(),
            unique_id: None,
            serial: None,
            capacity: 32_000_000_000,
            media_counter: 0,
        };
        let error = match NativeSource::prepare(&choice, false, false, &cancel) {
            Err(error) => error,
            Ok(_) => panic!("cancelled admission returned a source"),
        };
        assert!(cancel::is_cancelled(&error));
    }

    struct Source {
        file: File,
        capacity: u64,
        visits: usize,
        fail_at: usize,
        cleanup_fails: bool,
        releases: Arc<AtomicUsize>,
    }
    impl Read for Source {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            self.file.read(bytes)
        }
    }
    impl Seek for Source {
        fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
            self.file.seek(position)
        }
    }
    impl ReadLease for Source {
        fn capacity(&self) -> u64 {
            self.capacity
        }
        fn revalidate(&mut self) -> Result<()> {
            self.visits += 1;
            ensure!(self.visits != self.fail_at, "fixture insertion changed");
            Ok(())
        }
        fn release(self) -> Result<()> {
            self.releases.fetch_add(1, Ordering::SeqCst);
            drop(self.file);
            ensure!(!self.cleanup_fails, "fixture release refused");
            Ok(())
        }
    }
    fn source(bytes: usize, reported: u64) -> (tempfile::TempDir, Source, Arc<AtomicUsize>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("owned-regular-source");
        // Owned regular files only. No device path or native admission involved.
        let mut output = File::create(&path).unwrap();
        let block: Vec<_> = (0..16384).map(|n| (n * 17 % 251) as u8).collect();
        let mut remaining = bytes;
        while remaining > 0 {
            let count = remaining.min(block.len());
            output.write_all(&block[..count]).unwrap();
            remaining -= count;
        }
        output.sync_all().unwrap();
        drop(output);
        let releases = Arc::new(AtomicUsize::new(0));
        (
            dir,
            Source {
                file: File::open(path).unwrap(),
                capacity: reported,
                visits: 0,
                fail_at: usize::MAX,
                cleanup_fails: false,
                releases: releases.clone(),
            },
            releases,
        )
    }

    #[test]
    fn read_only_regular_capture_release_and_independent_archive_roundtrip() {
        const SIZE: u64 = 64 * 1024 * 1024;
        let (dir, lease, releases) = source(SIZE as usize, SIZE);
        let output = dir.path().join("backup.img.xz");
        // Real bounded pipe composition, not a retained full-card Vec. A tiny
        // queue prevents the producer from outrunning compression indefinitely.
        let (send, receive) = std::sync::mpsc::sync_channel::<Vec<u8>>(2);
        struct Sink(std::sync::mpsc::SyncSender<Vec<u8>>);
        impl Write for Sink {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0
                    .send(bytes.to_vec())
                    .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        struct Input {
            receive: std::sync::mpsc::Receiver<Vec<u8>>,
            pending: Cursor<Vec<u8>>,
        }
        impl Read for Input {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                if bytes.is_empty() {
                    return Ok(0);
                }
                if self.pending.position() == self.pending.get_ref().len() as u64 {
                    match self.receive.recv() {
                        Ok(chunk) => self.pending = Cursor::new(chunk),
                        Err(_) => return Ok(0),
                    }
                }
                self.pending.read(bytes)
            }
        }
        let token = cancel::Token::default();
        let worker_cancel = token.clone();
        let worker =
            std::thread::spawn(move || capture(lease, SIZE, Sink(send), &worker_cancel, |_, _| {}));
        let staged = stage(
            Input {
                receive,
                pending: Cursor::new(Vec::new()),
            },
            SIZE,
            &output,
            &token,
            |_| {},
            |received| {
                assert!(received);
                let capture = worker.join().unwrap()?;
                assert_eq!(releases.load(Ordering::SeqCst), 1);
                Ok(Some(capture))
            },
        )
        .unwrap();
        assert!(!output.exists());
        let digest = staged.publish().unwrap();
        let mut raw = xz2::read::XzDecoder::new(File::open(&output).unwrap());
        let mut hash = Sha256::new();
        let mut count = 0_u64;
        let mut buffer = [0; 32768];
        loop {
            let n = raw.read(&mut buffer).unwrap();
            if n == 0 {
                break;
            }
            count += n as u64;
            hash.update(&buffer[..n]);
        }
        assert_eq!(count, SIZE);
        assert_eq!(format!("{:x}", hash.finalize()), digest);
        let metadata: serde_json::Value = serde_json::from_slice(
            &std::fs::read(output.with_extension("xz.manifest.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(metadata["format"], "nibos-card-backup-v1");
        assert_eq!(metadata["raw_bytes"], SIZE);
        assert_eq!(metadata["raw_sha256"], digest);
    }

    #[test]
    fn read_failures_changed_identity_cancellation_and_cleanup_never_return_success() {
        for scenario in [
            "capacity",
            "short",
            "identity",
            "late_identity",
            "cancel",
            "release",
            "output",
            "flush",
            "cancel_release",
        ] {
            let (dir, mut lease, releases) = source(32768, 32768);
            let token = cancel::Token::default();
            match scenario {
                "capacity" => lease.capacity += 512,
                "short" => lease.capacity += 512,
                "identity" => lease.fail_at = 1,
                "late_identity" => lease.fail_at = 2,
                "release" | "cancel_release" => lease.cleanup_fails = true,
                _ => {}
            }
            let expected = if scenario == "short" {
                32768 + 512
            } else {
                32768
            };
            struct Sink(bool, bool);
            impl Write for Sink {
                fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                    if self.0 {
                        Err(io::Error::from(io::ErrorKind::BrokenPipe))
                    } else {
                        Ok(bytes.len())
                    }
                }
                fn flush(&mut self) -> io::Result<()> {
                    if self.1 {
                        Err(io::Error::from(io::ErrorKind::BrokenPipe))
                    } else {
                        Ok(())
                    }
                }
            }
            let result = capture(
                lease,
                expected,
                Sink(scenario == "output", scenario == "flush"),
                &token,
                |done, _| {
                    if matches!(scenario, "cancel" | "cancel_release") && done > 0 {
                        token.request();
                    }
                },
            );
            let error = result.unwrap_err();
            assert_eq!(
                cancel::is_cancelled(&error),
                scenario == "cancel",
                "{scenario}: {error:#}"
            );
            if scenario == "cancel_release" {
                assert!(format!("{error:#}").contains("operation cancelled"));
                assert!(format!("{error:#}").contains("fixture release refused"));
            }
            assert_eq!(releases.load(Ordering::SeqCst), 1, "{scenario}");
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn bad_or_missing_completion_and_local_failures_leave_no_published_backup() {
        for scenario in [
            "digest",
            "length",
            "missing",
            "cleanup",
            "short",
            "destination",
            "cancel",
            "cancel_cleanup",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let output = dir.path().join("backup.img.xz");
            let token = cancel::Token::default();
            let raw = vec![0x5a_u8; 32768];
            let digest = format!("{:x}", Sha256::digest(&raw));
            if scenario == "destination" {
                std::fs::write(&output, b"existing").unwrap();
            }
            let length = if scenario == "short" {
                65536
            } else {
                raw.len() as u64
            };
            let called = std::cell::Cell::new(false);
            let result = stage(
                Cursor::new(raw),
                length,
                &output,
                &token,
                |event| {
                    if scenario == "cancel_cleanup"
                        && matches!(event, backup::Progress::Capturing { done: 1.., .. })
                    {
                        token.request();
                    }
                },
                |received| {
                    called.set(true);
                    assert_eq!(
                        received,
                        !matches!(scenario, "short" | "destination" | "cancel_cleanup")
                    );
                    if matches!(scenario, "cleanup" | "cancel_cleanup") {
                        anyhow::bail!("fixture helper cleanup failure");
                    }
                    if scenario == "cancel" {
                        token.request();
                    }
                    Ok(if scenario == "missing" {
                        None
                    } else {
                        Some(Capture {
                            bytes: if scenario == "length" {
                                length + 512
                            } else {
                                length
                            },
                            raw_sha256: if scenario == "digest" {
                                "00".repeat(32)
                            } else {
                                digest
                            },
                        })
                    })
                },
            );
            assert!(
                called.get(),
                "cleanup must run even when local staging fails"
            );
            let error = match result {
                Err(error) => error,
                Ok(_) => panic!("bad completion returned a backup: {scenario}"),
            };
            assert_eq!(
                cancel::is_cancelled(&error),
                scenario == "cancel",
                "{scenario}: {error:#}"
            );
            if scenario == "cancel_cleanup" {
                assert!(format!("{error:#}").contains("operation cancelled"));
                assert!(format!("{error:#}").contains("fixture helper cleanup failure"));
            }
            assert!(!output.with_extension("xz.manifest.json").exists());
            if scenario == "destination" {
                assert_eq!(std::fs::read(&output).unwrap(), b"existing");
            } else {
                assert!(!output.exists());
            }
            assert_eq!(
                std::fs::read_dir(dir.path()).unwrap().count(),
                usize::from(scenario == "destination")
            );
        }
    }
}
