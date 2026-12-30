//! Shared unprivileged native install controller. The OS owner authenticates the
//! helper and retains its lifetime; this module only moves bytes and reviewed intent.
use crate::native_stream::{self, Channel};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::sync::{Arc, atomic::AtomicBool};

/// A reviewable intent, never an opened target or device capability.
pub(crate) trait SelectionIntent: Serialize {
    fn capacity(&self) -> u64;
}
/// The platform must authenticate before exporting a channel, keep the owned
/// helper alive through cleanup, and verify its completion after all pipe aliases
/// close. Drop must also retain that ownership on every early error; it must not
/// kill a writer or admit a replacement while cleanup is still running.
pub(crate) trait OperationOwner {
    type Connection: Channel;
    fn channel(&mut self) -> Result<Self::Connection>;
    fn finish(self) -> Result<()>;
}

struct Responses {
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<Result<()>>>,
}
impl Drop for Responses {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
pub(crate) struct Upload {
    file: std::fs::File,
    length: u64,
    name: String,
}
impl Upload {
    pub(crate) fn open(image: &crate::image::CheckedImage) -> Result<Self> {
        let file = crate::platform::open_regular(&image.path)?;
        let length = file.metadata()?.len();
        ensure!(
            length > 0 && length <= 32 * 1024 * 1024 * 1024,
            "invalid source length"
        );
        let name = image
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .context("source filename is invalid")?
            .to_owned();
        Ok(Self { file, length, name })
    }
    pub(crate) fn intent<C>(
        &self,
        image: &crate::image::CheckedImage,
        card: C,
        settings: Option<crate::provision::Settings>,
        large_target_acknowledged: bool,
        allow_unmount: bool,
    ) -> crate::native_stream::Intent<C> {
        crate::native_stream::Intent {
            source: crate::native_stream::Source {
                name: self.name.clone(),
                compressed_sha256: image.compressed_sha256.clone(),
                compressed_bytes: self.length,
            },
            card,
            settings,
            large_target_acknowledged,
            allow_unmount,
        }
    }
}

pub(crate) fn transfer<C: SelectionIntent, O: OperationOwner>(
    image: &crate::image::CheckedImage,
    intent: crate::native_stream::Intent<C>,
    cancel: Arc<AtomicBool>,
    mut progress: impl FnMut(&str, u64, u64),
    upload: Upload,
    mut owner: O,
) -> Result<crate::native_transaction::Receipt> {
    use crate::{
        native_stream::{Command, Event, Wire},
        native_transaction::Outcome,
    };
    use std::{
        io::Read,
        sync::{atomic::Ordering, mpsc},
        time::{Duration, Instant},
    };
    let Upload {
        file: mut source,
        length,
        ..
    } = upload;
    let channel = owner.channel()?;
    let stop = Arc::new(AtomicBool::new(false));
    let mut reader = Wire::new(channel.reader(stop.clone())?);
    let terminal = Arc::new(AtomicBool::new(false));
    let reader_terminal = terminal.clone();
    let (send, receive) = mpsc::sync_channel(2);
    let reader_stop = stop.clone();
    let worker = std::thread::spawn(move || -> Result<()> {
        loop {
            let event: Event = reader.receive()?;
            let done = matches!(event, Event::Result { .. });
            if done {
                reader_terminal.store(true, Ordering::SeqCst);
            }
            let mut pending = event;
            loop {
                ensure!(
                    !reader_stop.load(Ordering::SeqCst),
                    "controller stopped reading responses"
                );
                match send.try_send(pending) {
                    Ok(()) => break,
                    Err(mpsc::TrySendError::Full(event)) => {
                        pending = event;
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => return Err(error).context("controller response receiver closed"),
                }
            }
            if done {
                return Ok(());
            }
        }
    });
    let mut writer = Wire::new(channel);
    let responses = Responses {
        stop,
        worker: Some(worker),
    };
    let result = (|| -> Result<crate::native_transaction::Receipt> {
        let capacity = intent.card.capacity();
        writer.send(Command::Begin { intent })?;
        let mut left = length;
        let mut buffer = vec![0; native_stream::SOURCE_CHUNK];
        let mut primary = None;
        let mut last = Instant::now() - Duration::from_secs(1);
        while left > 0 && !cancel.load(Ordering::SeqCst) && !terminal.load(Ordering::SeqCst) {
            let n = left.min(buffer.len() as u64) as usize;
            if let Err(error) = source.read_exact(&mut buffer[..n]) {
                primary = Some(anyhow::Error::new(error).context("read approved source"));
                break;
            }
            writer.send(Command::<C>::Chunk {
                bytes: buffer[..n].to_vec(),
            })?;
            left -= n as u64;
            if last.elapsed() >= Duration::from_millis(250) {
                progress("Sending verified image", length - left, length);
                last = Instant::now();
            }
        }
        let mut cancel_sent = false;
        if !terminal.load(Ordering::SeqCst) {
            if left == 0 && !cancel.load(Ordering::SeqCst) {
                writer.send(Command::<C>::End {})?;
            } else {
                writer.send(Command::<C>::Cancel {})?;
                cancel_sent = true;
            }
        }
        let mut reviewed = false;
        loop {
            if cancel.load(Ordering::SeqCst) && !cancel_sent && !terminal.load(Ordering::SeqCst) {
                writer.send(Command::<C>::Cancel {})?;
                cancel_sent = true;
            }
            let event = match receive.recv_timeout(Duration::from_millis(50)) {
                Ok(event) => event,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(error) => {
                    return Err(error).context(
                        "helper terminal receipt is unavailable; card outcome is unknown",
                    );
                }
            };
            match event {
                Event::Checking { phase, done, total } | Event::Progress { phase, done, total } => {
                    progress(&phase, done, total)
                }
                Event::Ready { review } => {
                    ensure!(
                        !reviewed && left == 0 && primary.is_none(),
                        "helper review arrived outside the expected state"
                    );
                    reviewed = true;
                    let same = review.protocol == native_stream::PROTOCOL
                        && review.capacity == capacity
                        && review.image.edition == image.edition.label()
                        && review.image.version == image.version
                        && review.image.compressed_sha256 == image.compressed_sha256
                        && review.image.raw_sha256 == image.raw_sha256
                        && review.image.raw_bytes == image.raw_bytes
                        && review.image.minimum_capacity == image.data_start + 1024 * 1024
                        && review.confirmation.len() == 64;
                    if !same {
                        primary = Some(anyhow::anyhow!(
                            "helper review differs from the approved image/card; no confirmation sent"
                        ));
                    }
                    if cancel_sent {
                        continue;
                    }
                    if primary.is_some() || cancel.load(Ordering::SeqCst) {
                        writer.send(Command::<C>::Cancel {})?;
                        cancel_sent = true;
                    } else {
                        writer.send(Command::<C>::Confirm {
                            confirmation: review.confirmation,
                        })?;
                    }
                }
                Event::Result { receipt } => {
                    ensure!(
                        receipt.outcome != Outcome::Complete || reviewed,
                        "helper claimed completion without an approved review"
                    );
                    ensure!(
                        receipt.outcome != Outcome::Complete
                            || (receipt.cleanup_completed
                                && !receipt.card_may_be_incomplete
                                && receipt.error.is_none()),
                        "helper reported contradictory completion; card outcome is unknown"
                    );
                    writer.send(Command::<C>::Acknowledge {})?;
                    if let Some(primary) = primary {
                        return Err(primary.context(format!(
                            "helper cleanup completed: {}; card may be incomplete: {}",
                            receipt.cleanup_completed, receipt.card_may_be_incomplete
                        )));
                    }
                    return Ok(receipt);
                }
            }
        }
    })();
    drop(responses); // Stop and close the response duplicate before closing the controller.
    drop(writer);
    let completion = owner.finish();
    match (result, completion) {
        (Ok(receipt), Ok(())) => Ok(receipt),
        (Err(primary), Err(cleanup)) => {
            Err(primary.context(format!("helper completion also failed: {cleanup:#}")))
        }
        (Err(error), _) | (_, Err(error)) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        image::{CheckedImage, Edition, PartitionSpan},
        native_stream::{Command, Event, Wire, tests::Memory},
        native_transaction::{Outcome, Receipt, Review},
    };
    use std::{sync::atomic::Ordering, thread};

    #[derive(Serialize)]
    struct Card(u64);
    impl SelectionIntent for Card {
        fn capacity(&self) -> u64 {
            self.0
        }
    }
    struct Owner {
        channel: Option<Memory>,
        worker: Option<thread::JoinHandle<Result<()>>>,
        finished: Arc<AtomicBool>,
        fail_exit: bool,
    }
    impl OperationOwner for Owner {
        type Connection = Memory;
        fn channel(&mut self) -> Result<Memory> {
            self.channel.take().context("channel already taken")
        }
        fn finish(mut self) -> Result<()> {
            let result = self.worker.take().unwrap().join().unwrap();
            self.finished.store(true, Ordering::SeqCst);
            if let Err(error) = &result {
                eprintln!("test helper failed: {error:#}");
            }
            result?;
            ensure!(!self.fail_exit, "owned helper exit failed");
            Ok(())
        }
    }
    impl Drop for Owner {
        fn drop(&mut self) {
            drop(self.channel.take());
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }
    fn fixture() -> (tempfile::TempDir, CheckedImage, Vec<u8>, Review) {
        let (dir, prepared, _) = crate::native_install::tests::source();
        let review = prepared.review();
        let image = CheckedImage {
            path: dir.path().join("dslot-test-rg-ds-plus.img.xz"),
            compressed_sha256: review.compressed_sha256.clone(),
            raw_sha256: review.raw_sha256.clone(),
            raw_bytes: review.raw_bytes,
            data_start: review.minimum_capacity - 1024 * 1024,
            system_partitions: [PartitionSpan {
                start_lba: 1,
                end_lba: 2,
            }; 5],
            edition: Edition::DSlot,
            version: review.version.clone(),
        };
        let bytes = std::fs::read(&image.path).unwrap();
        let review = Review {
            protocol: native_stream::PROTOCOL,
            confirmation: "a".repeat(64),
            image: review,
            capacity: 32 * 1024 * 1024 * 1024,
            expires_after_seconds: 120,
        };
        (dir, image, bytes, review)
    }
    fn owner(
        peer: impl FnOnce(Memory) -> Result<()> + Send + 'static,
        fail_exit: bool,
    ) -> (Owner, Arc<AtomicBool>) {
        let (client, server) = Memory::pair();
        let finished = Arc::new(AtomicBool::new(false));
        (
            Owner {
                channel: Some(client),
                worker: Some(thread::spawn(move || peer(server))),
                finished: finished.clone(),
                fail_exit,
            },
            finished,
        )
    }
    struct Peer {
        incoming: Wire<Memory>,
        outgoing: Wire<Memory>,
    }
    impl Peer {
        fn new(channel: Memory) -> Result<Self> {
            Ok(Self {
                incoming: Wire::new(channel.reader(Arc::new(AtomicBool::new(false)))?),
                outgoing: Wire::new(channel),
            })
        }
        fn receive(&mut self) -> Result<Command<u64>> {
            self.incoming.receive()
        }
        fn send(&mut self, event: Event) -> Result<()> {
            self.outgoing.send(event)
        }
        fn await_controller_close(&self) -> Result<()> {
            self.outgoing.await_controller_close()
        }
    }
    fn upload(peer: &mut Peer, expected: &[u8]) -> Result<()> {
        let Command::Begin { intent }: Command<u64> = peer.receive()? else {
            anyhow::bail!("missing intent");
        };
        ensure!(
            intent.source.compressed_bytes == expected.len() as u64,
            "wrong length"
        );
        let mut bytes = Vec::new();
        loop {
            match peer.receive()? {
                Command::Chunk { bytes: chunk } => {
                    ensure!(
                        !chunk.is_empty() && chunk.len() <= native_stream::SOURCE_CHUNK,
                        "bad chunk"
                    );
                    bytes.extend(chunk);
                    ensure!(bytes.len() <= expected.len(), "source overrun");
                }
                Command::End {} => break,
                _ => anyhow::bail!("unexpected upload command"),
            }
        }
        ensure!(bytes == expected, "source bytes changed");
        Ok(())
    }
    fn terminal(peer: &mut Peer, outcome: Outcome) -> Result<()> {
        peer.send(Event::Result {
            receipt: Receipt {
                outcome,
                cleanup_completed: true,
                card_may_be_incomplete: false,
                error: None,
            },
        })?;
        ensure!(
            matches!(peer.receive()?, Command::Acknowledge {}),
            "no receipt acknowledgement"
        );
        peer.await_controller_close()
    }
    #[test]
    fn source_upload_review_and_receipt_require_owned_helper_completion() {
        for fail_exit in [false, true] {
            let (_dir, image, bytes, review) = fixture();
            let capacity = review.capacity;
            let (owner, finished) = owner(
                move |channel| {
                    let mut peer = Peer::new(channel)?;
                    upload(&mut peer, &bytes)?;
                    let confirmation = review.confirmation.clone();
                    peer.send(Event::Ready { review })?;
                    ensure!(
                        matches!(peer.receive()?, Command::Confirm { confirmation: c } if c == confirmation),
                        "wrong confirmation"
                    );
                    terminal(&mut peer, Outcome::Complete)
                },
                fail_exit,
            );
            let source = Upload::open(&image).unwrap();
            let intent = source.intent(&image, Card(capacity), None, false, true);
            let result = transfer(
                &image,
                intent,
                Arc::new(AtomicBool::new(false)),
                |_, _, _| {},
                source,
                owner,
            );
            assert!(
                finished.load(Ordering::SeqCst),
                "receipt bypassed retained-helper completion"
            );
            if fail_exit {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("owned helper exit failed")
                );
            } else {
                assert_eq!(result.unwrap().outcome, Outcome::Complete);
            }
        }
    }
    #[test]
    fn changed_helper_review_is_cancelled_without_confirmation() {
        for field in [
            "protocol",
            "capacity",
            "edition",
            "version",
            "compressed",
            "raw",
            "bytes",
            "minimum",
            "confirmation",
        ] {
            let (_dir, image, bytes, mut review) = fixture();
            let capacity = review.capacity;
            match field {
                "protocol" => review.protocol += 1,
                "capacity" => review.capacity += 512,
                "edition" => review.image.edition = "foreign edition".into(),
                "version" => review.image.version = "other".into(),
                "compressed" => review.image.compressed_sha256 = "b".repeat(64),
                "raw" => review.image.raw_sha256 = "b".repeat(64),
                "bytes" => review.image.raw_bytes += 1,
                "minimum" => review.image.minimum_capacity += 512,
                _ => review.confirmation.clear(),
            }
            let (owner, finished) = owner(
                move |channel| {
                    let mut peer = Peer::new(channel)?;
                    upload(&mut peer, &bytes)?;
                    peer.send(Event::Ready { review })?;
                    ensure!(
                        matches!(peer.receive()?, Command::Cancel {}),
                        "changed review was confirmed"
                    );
                    terminal(&mut peer, Outcome::Cancelled)
                },
                false,
            );
            let source = Upload::open(&image).unwrap();
            let intent = source.intent(&image, Card(capacity), None, false, true);
            let error = transfer(
                &image,
                intent,
                Arc::new(AtomicBool::new(false)),
                |_, _, _| {},
                source,
                owner,
            )
            .unwrap_err();
            assert!(
                format!("{error:#}").contains("helper review differs"),
                "{field}: {error:#}"
            );
            assert!(finished.load(Ordering::SeqCst), "{field}");
        }
    }
    #[test]
    fn completion_without_review_is_rejected_and_closes_before_joining_helper() {
        let (_dir, image, bytes, review) = fixture();
        let (owner, finished) = owner(
            move |channel| {
                let mut peer = Peer::new(channel)?;
                upload(&mut peer, &bytes)?;
                peer.send(Event::Result {
                    receipt: Receipt {
                        outcome: Outcome::Complete,
                        cleanup_completed: true,
                        card_may_be_incomplete: false,
                        error: None,
                    },
                })?;
                peer.await_controller_close()
            },
            false,
        );
        let source = Upload::open(&image).unwrap();
        let intent = source.intent(&image, Card(review.capacity), None, false, true);
        let error = transfer(
            &image,
            intent,
            Arc::new(AtomicBool::new(false)),
            |_, _, _| {},
            source,
            owner,
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("without an approved review"),
            "{error:#}"
        );
        assert!(finished.load(Ordering::SeqCst));
    }
    #[test]
    fn upload_cancellation_stops_bytes_and_waits_for_cleanup_and_exit() {
        let (_dir, image, _, review) = fixture();
        // Protocol-only bytes: this fixture never reaches production admission.
        std::fs::write(&image.path, vec![0x5a; 3 * native_stream::SOURCE_CHUNK]).unwrap();
        let (owner, finished) = owner(
            move |channel| {
                let mut peer = Peer::new(channel)?;
                ensure!(
                    matches!(peer.receive()?, Command::Begin { .. }),
                    "missing intent"
                );
                let Command::Chunk { bytes } = peer.receive()? else {
                    anyhow::bail!("no upload chunk");
                };
                ensure!(
                    bytes == vec![0x5a; native_stream::SOURCE_CHUNK],
                    "partial upload changed"
                );
                ensure!(
                    matches!(peer.receive()?, Command::Cancel {}),
                    "upload continued after cancellation"
                );
                terminal(&mut peer, Outcome::Cancelled)
            },
            false,
        );
        let source = Upload::open(&image).unwrap();
        let intent = source.intent(&image, Card(review.capacity), None, false, true);
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = cancel.clone();
        let receipt = transfer(
            &image,
            intent,
            cancel,
            move |phase, _, _| {
                if phase == "Sending verified image" {
                    signal.store(true, Ordering::SeqCst);
                }
            },
            source,
            owner,
        )
        .unwrap();
        assert_eq!(receipt.outcome, Outcome::Cancelled);
        assert!(receipt.cleanup_completed);
        assert!(!receipt.card_may_be_incomplete);
        assert!(finished.load(Ordering::SeqCst));
    }
    #[test]
    fn contradictory_complete_receipt_cannot_be_reported_as_success() {
        for cause in ["cleanup", "incomplete", "error"] {
            let (_dir, image, bytes, review) = fixture();
            let capacity = review.capacity;
            let acknowledged = Arc::new(AtomicBool::new(false));
            let observed_ack = acknowledged.clone();
            let (owner, finished) = owner(
                move |channel| {
                    let mut peer = Peer::new(channel)?;
                    upload(&mut peer, &bytes)?;
                    peer.send(Event::Ready { review })?;
                    ensure!(
                        matches!(peer.receive()?, Command::Confirm { .. }),
                        "missing confirmation"
                    );
                    peer.send(Event::Result {
                        receipt: Receipt {
                            outcome: Outcome::Complete,
                            cleanup_completed: cause != "cleanup",
                            card_may_be_incomplete: cause == "incomplete",
                            error: (cause == "error").then(|| "injected failure".into()),
                        },
                    })?;
                    match peer.receive() {
                        Ok(Command::Acknowledge {}) => {
                            observed_ack.store(true, Ordering::SeqCst);
                            peer.await_controller_close()
                        }
                        Err(error)
                            if error
                                .downcast_ref::<std::sync::mpsc::RecvTimeoutError>()
                                .is_some_and(|error| {
                                    matches!(error, std::sync::mpsc::RecvTimeoutError::Disconnected)
                                }) =>
                        {
                            Ok(())
                        }
                        other => anyhow::bail!(
                            "unexpected response to contradictory receipt: {}",
                            other
                                .err()
                                .map_or_else(|| "command".into(), |e| format!("{e:#}"))
                        ),
                    }
                },
                false,
            );
            let source = Upload::open(&image).unwrap();
            let intent = source.intent(&image, Card(capacity), None, false, true);
            let result = transfer(
                &image,
                intent,
                Arc::new(AtomicBool::new(false)),
                |_, _, _| {},
                source,
                owner,
            );
            assert!(
                result.is_err(),
                "{cause}: contradictory receipt accepted: {result:?}"
            );
            assert!(
                !acknowledged.load(Ordering::SeqCst),
                "invalid completion was acknowledged"
            );
            assert!(format!("{:#}", result.unwrap_err()).contains("contradictory completion"));
            assert!(finished.load(Ordering::SeqCst));
        }
    }
    #[cfg(unix)]
    #[test]
    fn anonymous_stream_composes_actual_controller_dispatcher_and_regular_file_cleanup() {
        use crate::{native_stream, native_transaction::CardLease, native_unix::AnonymousStream};
        use std::{
            fs::File,
            io::{self, Read, Seek, SeekFrom, Write},
            os::unix::net::UnixStream,
        };
        struct FileLease {
            file: File,
            capacity: u64,
            released: Arc<AtomicBool>,
        }
        impl Read for FileLease {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                self.file.read(bytes)
            }
        }
        impl Write for FileLease {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.file.write(bytes)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.file.flush()
            }
        }
        impl Seek for FileLease {
            fn seek(&mut self, offset: SeekFrom) -> io::Result<u64> {
                self.file.seek(offset)
            }
        }
        impl CardLease for FileLease {
            fn capacity(&self) -> u64 {
                self.capacity
            }
            fn revalidate(&mut self) -> Result<()> {
                ensure!(
                    self.file.metadata()?.is_file() && self.file.metadata()?.len() == self.capacity,
                    "regular fixture changed"
                );
                Ok(())
            }
            fn synchronize(&mut self) -> Result<()> {
                Ok(self.file.sync_all()?)
            }
            fn release(self) -> Result<()> {
                self.file.sync_all()?;
                drop(self.file);
                self.released.store(true, Ordering::SeqCst);
                Ok(())
            }
        }
        struct SocketOwner {
            channel: Option<AnonymousStream>,
            worker: Option<thread::JoinHandle<Result<()>>>,
        }
        impl OperationOwner for SocketOwner {
            type Connection = AnonymousStream;
            fn channel(&mut self) -> Result<AnonymousStream> {
                self.channel.take().context("already transferred")
            }
            fn finish(mut self) -> Result<()> {
                self.worker.take().unwrap().join().unwrap()
            }
        }
        impl Drop for SocketOwner {
            fn drop(&mut self) {
                drop(self.channel.take());
                if let Some(worker) = self.worker.take() {
                    let _ = worker.join();
                }
            }
        }
        for cancel_upload in [false, true] {
            let (directory, image, source_bytes, _) = fixture();
            let capacity = 3 * 1024 * 1024;
            let target = directory.path().join("regular-target");
            let mut file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&target)
                .unwrap();
            file.write_all(&vec![0x33; capacity as usize]).unwrap();
            assert!(file.metadata().unwrap().is_file());
            let released = Arc::new(AtomicBool::new(false));
            let observed = released.clone();
            let admitted = Arc::new(AtomicBool::new(false));
            let admitted_observation = admitted.clone();
            let (client, server) = UnixStream::pair().unwrap();
            let worker = thread::spawn(move || {
                native_stream::serve_using(
                    AnonymousStream::from_anonymous_stream(server)?,
                    move |selection: &u64, minimum, _, _, _| {
                        ensure!(
                            *selection == capacity && minimum <= capacity,
                            "unexpected regular-file selection"
                        );
                        admitted.store(true, Ordering::SeqCst);
                        Ok(FileLease {
                            file,
                            capacity,
                            released,
                        })
                    },
                    move |source, mut input, cancel, _| {
                        // Private composition fixture, never a native/board admission bypass.
                        ensure!(
                            source.compressed_bytes == source_bytes.len() as u64,
                            "unexpected fixture length"
                        );
                        let mut bytes = vec![0; source_bytes.len()];
                        input.read_exact(&mut bytes)?;
                        crate::cancel::Check::check(cancel)?;
                        ensure!(
                            bytes == source_bytes && bytes.len() as u64 == source.compressed_bytes,
                            "upload changed"
                        );
                        Ok(crate::native_install::tests::source().1)
                    },
                )
            });
            let owner = SocketOwner {
                channel: Some(AnonymousStream::from_anonymous_stream(client).unwrap()),
                worker: Some(worker),
            };
            let upload = Upload::open(&image).unwrap();
            let intent = upload.intent(&image, Card(capacity), None, false, true);
            let cancel = Arc::new(AtomicBool::new(false));
            let requested = cancel.clone();
            let receipt = transfer(
                &image,
                intent,
                cancel,
                move |phase, _, _| {
                    if cancel_upload && phase == "Sending verified image" {
                        requested.store(true, Ordering::SeqCst);
                    }
                },
                upload,
                owner,
            )
            .unwrap();
            assert!(receipt.cleanup_completed);
            let bytes = std::fs::read(&target).unwrap();
            if cancel_upload {
                assert_eq!(receipt.outcome, Outcome::Cancelled);
                assert!(!receipt.card_may_be_incomplete);
                assert!(bytes.iter().all(|byte| *byte == 0x33));
                assert!(!admitted_observation.load(Ordering::SeqCst));
                assert!(!observed.load(Ordering::SeqCst));
            } else {
                assert_eq!(receipt.outcome, Outcome::Complete, "{receipt:?}");
                assert!(admitted_observation.load(Ordering::SeqCst));
                assert!(observed.load(Ordering::SeqCst));
                assert_eq!(&bytes[..4096], &[0x5a; 4096]);
                assert!(bytes[4096..8192].iter().all(|byte| *byte == 0x33));
                assert!(bytes[8192..].iter().any(|byte| *byte != 0x33));
            }
        }
    }
}
