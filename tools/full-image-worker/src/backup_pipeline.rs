//! CI composition of real native capture and desktop archive publication.
//! No raw-image scratch copy, target opener, custom archive format or transport
//! qualification: the two real components communicate through one bounded pipe.
use anyhow::{Context, Result};
use nibos_card_installer::{cancel::Token, native_backup};
use std::{
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

struct Released<L>(L, Arc<AtomicBool>);
impl<L: Read> Read for Released<L> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.0.read(bytes)
    }
}
impl<L: Seek> Seek for Released<L> {
    fn seek(&mut self, offset: SeekFrom) -> io::Result<u64> {
        self.0.seek(offset)
    }
}
impl<L: native_backup::ReadLease> native_backup::ReadLease for Released<L> {
    fn capacity(&self) -> u64 {
        self.0.capacity()
    }
    fn revalidate(&mut self) -> Result<()> {
        self.0.revalidate()
    }
    fn release(self) -> Result<()> {
        self.0.release()?;
        self.1.store(true, Ordering::SeqCst);
        Ok(())
    }
}
struct Input {
    reader: io::PipeReader,
    remaining: u64,
}
impl Read for Input {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() || self.remaining == 0 {
            return Ok(0);
        }
        let count = bytes.len().min(self.remaining as usize);
        let n = self.reader.read(&mut bytes[..count])?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "owned capture stream ended early",
            ));
        }
        self.remaining -= n as u64;
        Ok(n)
    }
}

pub fn run<L: native_backup::ReadLease>(
    lease: L,
    capacity: u64,
    output: &Path,
    cancel: &Token,
) -> Result<String> {
    let (reader, writer) = std::io::pipe()?;
    let (send, receive) = mpsc::sync_channel(1);
    let destination = output.to_owned();
    let stage_cancel = Token::default();
    let capture_cancel = cancel.clone();
    let released = Arc::new(AtomicBool::new(false));
    let finish_released = released.clone();
    let staged = thread::spawn(move || {
        native_backup::stage(
            Input {
                reader,
                remaining: capacity,
            },
            capacity,
            &destination,
            &stage_cancel,
            |_| {},
            |complete| {
                if !complete {
                    capture_cancel.request();
                }
                // A staging failure drops its pipe reader before asking capture to
                // finish. A blocked writer then fails, releases and sends its result.
                let capture: Result<native_backup::Capture> = receive
                    .recv_timeout(Duration::from_secs(60))
                    .context("owned backup capture completion not received")?;
                match capture {
                    Ok(summary) => Ok(complete.then_some(summary)),
                    Err(error)
                        if !complete
                            && finish_released.load(Ordering::SeqCst)
                            && nibos_card_installer::cancel::is_cancelled(&error) =>
                    {
                        Ok(None)
                    }
                    Err(error) => Err(error),
                }
            },
        )
    });
    let captured = native_backup::capture(
        Released(lease, released.clone()),
        capacity,
        writer,
        cancel,
        |_, _| {},
    );
    let capture_cancelled = captured
        .as_ref()
        .err()
        .is_some_and(nibos_card_installer::cancel::is_cancelled);
    // The producer returns only after source release. Closing its last writer
    // signals EOF, and publication still requires this consistent terminal result.
    let delivered = send.send(captured).is_ok();
    let result = staged
        .join()
        .map_err(|_| anyhow::anyhow!("owned archive thread panicked"))?;
    let archive = match result {
        Err(error)
            if capture_cancelled
                && released.load(Ordering::SeqCst)
                && error.chain().any(|cause| {
                    cause
                        .downcast_ref::<io::Error>()
                        .is_some_and(|e| e.kind() == io::ErrorKind::UnexpectedEof)
                }) =>
        {
            // is_cancelled inspects the standard error source chain. An anyhow
            // context tag is downcastable metadata, but is NOT a source in that
            // chain. Produce the actual terminal Cancelled cause only after the
            // producer's cancellation, explicit release and consumer EOF agree.
            return Err(
                anyhow::Error::new(nibos_card_installer::cancel::Cancelled).context(format!(
                    "owned cancelled capture released its source; incomplete archive: {error:#}"
                )),
            );
        }
        other => other?,
    };
    anyhow::ensure!(delivered, "archive did not consume the capture result");
    cancel.commit()?;
    archive.publish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::{self, Cursor, Read, Seek, SeekFrom},
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    struct Source {
        bytes: Cursor<Vec<u8>>,
        released: Arc<AtomicBool>,
        cancel: Option<Token>,
        fail_release: bool,
    }
    impl Read for Source {
        fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
            let size = self.bytes.read(data)?;
            if let Some(cancel) = &self.cancel {
                cancel.request();
            }
            Ok(size)
        }
    }
    impl Seek for Source {
        fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
            self.bytes.seek(position)
        }
    }
    impl native_backup::ReadLease for Source {
        fn capacity(&self) -> u64 {
            32768
        }
        fn revalidate(&mut self) -> Result<()> {
            Ok(())
        }
        fn release(self) -> Result<()> {
            if self.fail_release {
                anyhow::bail!("controlled release failure");
            }
            self.released.store(true, Ordering::SeqCst);
            Ok(())
        }
    }
    fn source(token: Option<Token>, fail_release: bool) -> (Source, Arc<AtomicBool>) {
        let released = Arc::new(AtomicBool::new(false));
        (
            Source {
                bytes: Cursor::new(vec![0x5a; 32768]),
                released: released.clone(),
                cancel: token,
                fail_release,
            },
            released,
        )
    }
    #[test]
    fn real_capture_and_archive_publish_only_after_source_release() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("card.img.xz");
        let (lease, released) = source(None, false);
        let digest = run(lease, 32768, &output, &Token::default()).unwrap();
        assert!(released.load(Ordering::SeqCst));
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(output.with_extension("xz.manifest.json")).unwrap())
                .unwrap();
        assert_eq!(manifest["format"], "nibos-card-backup-v1");
        assert_eq!(manifest["raw_sha256"], digest);
        assert_eq!(manifest["raw_bytes"], 32768);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
    }
    #[test]
    fn interrupted_capture_and_failed_release_never_publish() {
        for fail_release in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let output = directory.path().join("card.img.xz");
            let token = Token::default();
            let (lease, released) = source((!fail_release).then(|| token.clone()), fail_release);
            let error = run(lease, 32768, &output, &token).unwrap_err();
            if !fail_release {
                assert!(
                    nibos_card_installer::cancel::is_cancelled(&error),
                    "{error:#}"
                );
            } else {
                assert!(
                    !nibos_card_installer::cancel::is_cancelled(&error),
                    "{error:#}"
                );
            }
            assert_eq!(released.load(Ordering::SeqCst), !fail_release);
            assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
        }
    }
    #[test]
    fn early_destination_failure_still_settles_and_releases_capture() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("already.img.xz");
        fs::write(&output, b"FOREIGN").unwrap();
        let (lease, released) = source(None, false);
        let error = run(lease, 32768, &output, &Token::default()).unwrap_err();
        assert!(
            !nibos_card_installer::cancel::is_cancelled(&error),
            "{error:#}"
        );
        assert!(released.load(Ordering::SeqCst));
        assert_eq!(fs::read(output).unwrap(), b"FOREIGN");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
