//! Unprivileged native backup controller. Publication follows archive verification,
//! a consistent terminal receipt and completion of the same owned helper.
use crate::{
    backup, cancel, native_backup,
    native_backup_stream::{Command, Event, Intent},
    native_client::{OperationOwner, SelectionIntent},
    native_stream::Wire,
    native_transaction::Outcome,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    cell::RefCell,
    io::{self, Read},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
struct Responses {
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<Result<()>>>,
}
impl Drop for Responses {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
struct Input<'a> {
    receive: &'a mpsc::Receiver<Event>,
    terminal: &'a RefCell<Option<Event>>,
    pending: io::Cursor<Vec<u8>>,
    remaining: u64,
    cancel: &'a cancel::Token,
}
impl Read for Input<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() || self.remaining == 0 {
            return Ok(0);
        }
        loop {
            self.cancel.check_io()?;
            let n = self.pending.read(bytes)?;
            if n > 0 {
                self.remaining -= n as u64;
                return Ok(n);
            }
            match self.receive.recv_timeout(Duration::from_millis(50)) {
                Ok(Event::Chunk { bytes }) => {
                    if bytes.is_empty()
                        || bytes.len() > crate::native_stream::SOURCE_CHUNK
                        || bytes.len() as u64 > self.remaining
                    {
                        return Err(io::Error::other(
                            "native backup exceeded its reviewed byte boundary",
                        ));
                    }
                    self.pending = io::Cursor::new(bytes);
                }
                Ok(terminal @ Event::Result { .. }) => {
                    *self.terminal.borrow_mut() = Some(terminal);
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "native backup ended before its reviewed capacity",
                    ));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(error) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, error)),
            }
        }
    }
}
pub(crate) fn stage<C: SelectionIntent, O: OperationOwner>(
    intent: Intent<C>,
    output: &std::path::Path,
    cancel: &cancel::Token,
    progress: impl FnMut(backup::Progress),
    owner: O,
) -> Result<backup::StagedBackup> {
    ensure!(
        intent.expected_bytes == intent.card.capacity(),
        "backup selection capacity differs"
    );
    cancel.check()?;
    backup::check_destination(output, intent.expected_bytes)?;
    // Declare the owner before transport guards so unwinding closes channels first.
    let mut owner = Some(owner);
    let channel = owner.as_mut().unwrap().channel()?;
    let stop = Arc::new(AtomicBool::new(false));
    let (mut reader, writer) = Wire::new(channel).split(stop.clone())?;
    let mut writer = Some(writer);
    let (send, receive) = mpsc::sync_channel(2);
    let reader_stop = stop.clone();
    let worker = thread::spawn(move || {
        loop {
            let event: Event = reader.receive()?;
            let done = matches!(event, Event::Result { .. });
            let mut pending = event;
            loop {
                ensure!(
                    !reader_stop.load(Ordering::SeqCst),
                    "backup response reader stopped"
                );
                match send.try_send(pending) {
                    Ok(()) => break,
                    Err(mpsc::TrySendError::Full(event)) => {
                        pending = event;
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => return Err(error).context("backup response consumer stopped"),
                }
            }
            if done {
                return Ok(());
            }
        }
    });
    let mut responses = Some(Responses {
        stop,
        worker: Some(worker),
    });
    let expected_bytes = intent.expected_bytes;
    crate::native_backup_stream::begin(writer.as_mut().unwrap(), intent)?;
    let terminal = RefCell::new(None);
    let input = Input {
        receive: &receive,
        terminal: &terminal,
        pending: io::Cursor::new(Vec::new()),
        remaining: expected_bytes,
        cancel,
    };
    native_backup::stage(
        input,
        expected_bytes,
        output,
        cancel,
        progress,
        |received| {
            let receipt = (|| {
                let writer = writer
                    .as_mut()
                    .context("backup command channel already closed")?;

                if !received {
                    writer.send(Command::Cancel {})?;
                }
                let until = Instant::now() + Duration::from_secs(7200);
                let mut extra_bytes = false;
                let event = loop {
                    if let Some(terminal) = terminal.borrow_mut().take() {
                        break terminal;
                    }
                    ensure!(
                        Instant::now() < until,
                        "native backup completion deadline exceeded"
                    );
                    match receive.recv_timeout(Duration::from_millis(50)) {
                        Ok(Event::Chunk { .. }) => {
                            if received && !extra_bytes {
                                extra_bytes = true;
                                writer.send(Command::Cancel {})?;
                            }
                        }
                        Ok(terminal @ Event::Result { .. }) => break terminal,
                        Err(mpsc::RecvTimeoutError::Timeout) => (),
                        Err(error) => {
                            return Err(error)
                                .context("native backup terminal receipt unavailable");
                        }
                    }
                };
                let Event::Result {
                    outcome,
                    capture,
                    cleanup_completed,
                    error,
                } = event
                else {
                    unreachable!()
                };
                writer.send(Command::Acknowledge {})?;
                ensure!(
                    !extra_bytes,
                    "native backup sent bytes beyond its reviewed capacity"
                );
                ensure!(
                    cleanup_completed,
                    "native backup cleanup is unconfirmed: {}",
                    error.as_deref().unwrap_or("no detail")
                );
                match outcome {
                    Outcome::Complete => {
                        ensure!(
                            capture.is_some() && error.is_none(),
                            "contradictory native backup completion"
                        );
                        Ok(if received { capture } else { None })
                    }
                    Outcome::Cancelled => {
                        ensure!(
                            capture.is_none(),
                            "cancelled backup returned a success summary"
                        );
                        ensure!(!received, "native helper cancelled a fully received backup");
                        Ok(None)
                    }
                    Outcome::Failed => bail!(
                        "native backup failed: {}",
                        error.as_deref().unwrap_or("no detail")
                    ),
                }
            })();
            // Every error closes data aliases before waiting for the owner. The
            // helper is finished BEFORE offline compression/archive verification.
            drop(writer.take());
            drop(responses.take());
            let finished = owner
                .take()
                .unwrap()
                .finish()
                .context("finish the owned native backup helper");
            match (receipt, finished) {
                (Ok(capture), Ok(())) => Ok(capture),
                (Err(primary), Ok(())) => Err(primary),
                (Ok(_), Err(cleanup)) => Err(cleanup),
                (Err(primary), Err(cleanup)) => Err(cleanup.context(format!(
                    "native backup failed: {primary:#}; owned helper finish also failed"
                ))),
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelled_reader_preserves_typed_cause_and_pending_bytes() {
        let token = cancel::Token::default();
        let (_send, receive) = mpsc::channel();
        let terminal = RefCell::new(None);
        let mut input = Input {
            receive: &receive,
            terminal: &terminal,
            pending: io::Cursor::new(vec![17; 512]),
            remaining: 512,
            cancel: &token,
        };
        token.request();
        let mut bytes = [99; 512];
        let error = input.read(&mut bytes).unwrap_err();
        assert!(cancel::is_cancelled(&anyhow::Error::new(error)));
        assert_eq!(bytes, [99; 512]);
        assert_eq!(input.remaining, 512);
        assert_eq!(input.pending.position(), 0);
        assert!(terminal.borrow().is_none());
    }
    use crate::{
        native_backup::ReadLease,
        native_stream::{self, Channel, Opening, tests::Memory},
        native_transaction::CardLease,
    };
    use serde::{Deserialize, Serialize};
    use sha2::{Digest, Sha256};
    use std::{
        fs::File,
        io::{Seek, SeekFrom, Write},
        sync::atomic::AtomicUsize,
    };
    #[derive(Serialize, Deserialize)]
    struct Card(u64);
    impl SelectionIntent for Card {
        fn capacity(&self) -> u64 {
            self.0
        }
    }
    struct Owner<T: Channel> {
        channel: Option<T>,
        worker: Option<thread::JoinHandle<Result<()>>>,
        finished: Arc<AtomicBool>,
        fail_finish: bool,
    }
    impl<T: Channel> Drop for Owner<T> {
        fn drop(&mut self) {
            drop(self.channel.take());
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }
    impl<T: Channel> OperationOwner for Owner<T> {
        type Connection = T;
        fn channel(&mut self) -> Result<T> {
            self.channel
                .take()
                .context("fixture operation channel already transferred")
        }
        fn finish(mut self) -> Result<()> {
            drop(self.channel.take());
            self.worker.take().unwrap().join().unwrap()?;
            self.finished.store(true, Ordering::SeqCst);
            ensure!(
                !self.fail_finish,
                "fixture owned helper failed after receipt"
            );
            Ok(())
        }
    }
    struct Source {
        file: File,
        capacity: u64,
        released: Arc<AtomicUsize>,
        fail_release: bool,
    }
    impl Read for Source {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.file.read(b)
        }
    }
    impl Seek for Source {
        fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
            self.file.seek(p)
        }
    }
    impl ReadLease for Source {
        fn capacity(&self) -> u64 {
            self.capacity
        }
        fn revalidate(&mut self) -> Result<()> {
            Ok(())
        }
        fn release(self) -> Result<()> {
            drop(self.file);
            self.released.fetch_add(1, Ordering::SeqCst);
            ensure!(!self.fail_release, "fixture source release failed");
            Ok(())
        }
    }
    struct NeverWrite;
    impl Read for NeverWrite {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("write lease used")
        }
    }
    impl Seek for NeverWrite {
        fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
            panic!("write lease used")
        }
    }
    impl Write for NeverWrite {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            panic!("write lease used")
        }
        fn flush(&mut self) -> io::Result<()> {
            panic!("write lease used")
        }
    }
    impl CardLease for NeverWrite {
        fn capacity(&self) -> u64 {
            panic!("write lease used")
        }
        fn revalidate(&mut self) -> Result<()> {
            panic!("write lease used")
        }
        fn synchronize(&mut self) -> Result<()> {
            panic!("write lease used")
        }
        fn release(self) -> Result<()> {
            panic!("write lease used")
        }
    }
    fn intent(bytes: u64) -> Intent<Card> {
        Intent {
            card: Card(bytes),
            expected_bytes: bytes,
            large_target_acknowledged: false,
            allow_unmount: true,
        }
    }
    fn owned(
        worker: impl FnOnce(Memory) -> Result<()> + Send + 'static,
        fail_finish: bool,
    ) -> (Owner<Memory>, Arc<AtomicBool>) {
        let (client, helper) = Memory::pair();
        let finished = Arc::new(AtomicBool::new(false));
        (
            Owner {
                channel: Some(client),
                worker: Some(thread::spawn(move || worker(helper))),
                finished: finished.clone(),
                fail_finish,
            },
            finished,
        )
    }
    #[test]
    fn actual_dispatcher_read_only_capture_and_controller_finish_before_publication() {
        let dir = tempfile::tempdir().unwrap();
        let raw: Vec<u8> = (0..256 * 1024).map(|n| (n * 17 % 251) as u8).collect();
        let source = dir.path().join("source");
        std::fs::write(&source, &raw).unwrap();
        let released = Arc::new(AtomicUsize::new(0));
        let observed = released.clone();
        let bytes = raw.len() as u64;
        let (owner, finished) = owned(
            move |channel| {
                native_stream::serve_operations(
                    channel,
                    |_: &Card, _, _, _, _| -> Result<NeverWrite> {
                        panic!("backup invoked writable factory")
                    },
                    move |card, _, _, _| {
                        assert_eq!(card.0, bytes);
                        Ok(Source {
                            file: File::open(source)?,
                            capacity: bytes,
                            released,
                            fail_release: false,
                        })
                    },
                )
            },
            false,
        );
        let output = dir.path().join("backup.img.xz");
        let token = cancel::Token::default();
        let staged = stage(
            intent(bytes),
            &output,
            &token,
            |event| {
                if !matches!(event, backup::Progress::Capturing { .. }) {
                    assert!(
                        finished.load(Ordering::SeqCst),
                        "privileged helper retained during offline verification"
                    );
                    assert_eq!(observed.load(Ordering::SeqCst), 1);
                }
            },
            owner,
        )
        .unwrap();
        assert!(finished.load(Ordering::SeqCst));
        assert_eq!(observed.load(Ordering::SeqCst), 1);
        assert!(!output.exists());
        token.commit().unwrap();
        let digest = staged.publish().unwrap();
        let mut restored = Vec::new();
        xz2::read::XzDecoder::new(File::open(&output).unwrap())
            .read_to_end(&mut restored)
            .unwrap();
        assert_eq!(restored, raw);
        assert_eq!(digest, format!("{:x}", Sha256::digest(&raw)));
    }
    #[test]
    fn operation_dispatch_preserves_install_source_rejection_before_either_media_factory() {
        let (client, helper) = Memory::pair();
        let worker = thread::spawn(move || {
            native_stream::serve_operations(
                helper,
                |_: &Card, _, _, _, _| -> Result<NeverWrite> {
                    panic!("invalid source reached writable factory")
                },
                |_, _, _, _| -> Result<Source> { panic!("install entered backup factory") },
            )
        });
        let (mut response, mut command) = Wire::new(client)
            .split(Arc::new(AtomicBool::new(false)))
            .unwrap();
        command
            .send(native_stream::Command::Begin {
                intent: native_stream::Intent {
                    card: Card(32_000_000_000),
                    large_target_acknowledged: false,
                    allow_unmount: true,
                    settings: None,
                    source: native_stream::Source {
                        name: "dslot-v1.0.0-beta3-rg-ds-plus.img.xz".into(),
                        compressed_sha256: "00".repeat(32),
                        compressed_bytes: 1,
                    },
                },
            })
            .unwrap();
        command
            .send(native_stream::Command::<Card>::Chunk { bytes: vec![0] })
            .unwrap();
        command
            .send(native_stream::Command::<Card>::End {})
            .unwrap();
        loop {
            match response.receive::<native_stream::Event>().unwrap() {
                native_stream::Event::Checking { .. } => (),
                native_stream::Event::Result { receipt } => {
                    assert_eq!(receipt.outcome, Outcome::Failed);
                    assert!(receipt.cleanup_completed);
                    assert!(!receipt.card_may_be_incomplete);
                    break;
                }
                _ => panic!("invalid source progressed to media admission"),
            }
        }
        command
            .send(native_stream::Command::<Card>::Acknowledge {})
            .unwrap();
        drop(command);
        drop(response);
        worker.join().unwrap().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn real_anonymous_transport_captures_owned_64_mib_file_and_finishes_before_offline_work() {
        use crate::native_unix::AnonymousStream;
        use std::os::unix::net::UnixStream;
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("owned-source");
        let block: Vec<u8> = (0..16384).map(|n| (n * 17 % 251) as u8).collect();
        let mut expected = Sha256::new();
        let mut file = File::create(&source).unwrap();
        for _ in 0..4096 {
            file.write_all(&block).unwrap();
            expected.update(&block);
        }
        file.sync_all().unwrap();
        drop(file);
        let expected = format!("{:x}", expected.finalize());
        let released = Arc::new(AtomicUsize::new(0));
        let observed = released.clone();
        let (a, b) = UnixStream::pair().unwrap();
        let channel =
            AnonymousStream::from_operation_stream(a, Arc::new(AtomicBool::new(false))).unwrap();
        let helper =
            AnonymousStream::from_operation_stream(b, Arc::new(AtomicBool::new(false))).unwrap();
        let worker = thread::spawn(move || {
            native_stream::serve_operations(
                helper,
                |_: &Card, _, _, _, _| -> Result<NeverWrite> {
                    panic!("backup invoked writable factory")
                },
                move |_, _, _, _| {
                    Ok(Source {
                        file: File::open(source)?,
                        capacity: 64 * 1024 * 1024,
                        released,
                        fail_release: false,
                    })
                },
            )
        });
        let finished = Arc::new(AtomicBool::new(false));
        let owner = Owner {
            channel: Some(channel),
            worker: Some(worker),
            finished: finished.clone(),
            fail_finish: false,
        };
        let output = dir.path().join("backup.img.xz");
        let token = cancel::Token::default();
        let staged = stage(
            intent(64 * 1024 * 1024),
            &output,
            &token,
            |event| {
                if !matches!(event, backup::Progress::Capturing { .. }) {
                    assert!(finished.load(Ordering::SeqCst));
                    assert_eq!(observed.load(Ordering::SeqCst), 1);
                }
            },
            owner,
        )
        .unwrap();
        assert!(!output.exists());
        token.commit().unwrap();
        assert_eq!(staged.publish().unwrap(), expected);
    }

    #[test]
    fn source_failure_cancel_release_and_owned_finish_failure_never_publish() {
        for scenario in ["short", "release", "cancel", "offline_cancel", "finish"] {
            let dir = tempfile::tempdir().unwrap();
            let source = dir.path().join("source");
            std::fs::write(
                &source,
                vec![0x5a; if scenario == "short" { 16384 } else { 32768 }],
            )
            .unwrap();
            let released = Arc::new(AtomicUsize::new(0));
            let observed = released.clone();
            let (owner, finished) = owned(
                move |channel| {
                    native_stream::serve_operations(
                        channel,
                        |_: &Card, _, _, _, _| -> Result<NeverWrite> {
                            panic!("backup invoked writable factory")
                        },
                        move |_, _, _, _| {
                            Ok(Source {
                                file: File::open(source)?,
                                capacity: 32768,
                                released,
                                fail_release: scenario == "release",
                            })
                        },
                    )
                },
                scenario == "finish",
            );
            let output = dir.path().join("backup.img.xz");
            let token = cancel::Token::default();
            let result = stage(
                intent(32768),
                &output,
                &token,
                |event| {
                    if scenario == "cancel"
                        && matches!(event, backup::Progress::Capturing { done: 1.., .. })
                    {
                        token.request();
                    }
                    if scenario == "offline_cancel" && matches!(event, backup::Progress::Flushing) {
                        assert!(finished.load(Ordering::SeqCst));
                        token.request();
                    }
                },
                owner,
            );
            let error = match result {
                Err(error) => error,
                Ok(_) => panic!("{scenario} returned staged backup"),
            };
            assert!(finished.load(Ordering::SeqCst), "{scenario}: {error:#}");
            assert_eq!(observed.load(Ordering::SeqCst), 1, "{scenario}");
            assert_eq!(
                cancel::is_cancelled(&error),
                matches!(scenario, "cancel" | "offline_cancel"),
                "{scenario}: {error:#}"
            );
            assert_eq!(
                std::fs::read_dir(dir.path()).unwrap().count(),
                1,
                "{scenario}"
            );
            assert!(!output.exists());
        }
    }
    #[test]
    fn corrupted_or_contradictory_receipts_and_trailing_bytes_cannot_publish() {
        for scenario in [
            "digest",
            "missing",
            "cleanup",
            "error",
            "cancelled",
            "extra",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let output = dir.path().join("backup.img.xz");
            let raw = vec![0x5a; 16384];
            let (owner, finished) = owned(
                move |channel| {
                    let mut input = Wire::new(channel);
                    assert!(matches!(
                        input.receive::<Opening<Card>>()?,
                        Opening::Backup { .. }
                    ));
                    let (mut input, mut output) = input.split(Arc::new(AtomicBool::new(false)))?;
                    output.send(Event::Chunk { bytes: raw.clone() })?;
                    if scenario == "extra" {
                        output.send(Event::Chunk {
                            bytes: vec![0; 512],
                        })?;
                    }
                    output.send(Event::Result {
                        outcome: if scenario == "cancelled" {
                            Outcome::Cancelled
                        } else {
                            Outcome::Complete
                        },
                        capture: if matches!(scenario, "missing" | "cancelled") {
                            None
                        } else {
                            Some(native_backup::Capture {
                                bytes: raw.len() as u64,
                                raw_sha256: if scenario == "digest" {
                                    "00".repeat(32)
                                } else {
                                    format!("{:x}", Sha256::digest(&raw))
                                },
                            })
                        },
                        cleanup_completed: scenario != "cleanup",
                        error: if scenario == "error" {
                            Some("contradictory error".into())
                        } else {
                            None
                        },
                    })?;
                    while let Command::Cancel {} = input.receive::<Command>()? {}
                    output.await_controller_close()
                },
                false,
            );
            let result = stage(
                intent(16384),
                &output,
                &cancel::Token::default(),
                |_| {},
                owner,
            );
            assert!(result.is_err(), "{scenario}");
            assert!(finished.load(Ordering::SeqCst), "{scenario}");
            assert_eq!(
                std::fs::read_dir(dir.path()).unwrap().count(),
                0,
                "{scenario}"
            );
        }
    }
}
