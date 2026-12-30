//! Bounded, cancellable native installation stream. Device authority is supplied
//! only by the OS factory after the private source snapshot passes validation.
use crate::{
    cancel, image,
    native_install::PreparedInstall,
    native_transaction::{CardLease, Outcome, Ready, Receipt, Review},
    provision, write,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{self, Read},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub const PROTOCOL: u32 = 2;
pub const SOURCE_CHUNK: usize = 16 * 1024;
/// The implementation or its retained native operation owner authenticates both
/// peers. Transports bound frame sizes/session life and interrupt stopped reads.
/// An anonymous socket alone supplies no identity or device authority.
pub trait Channel: Send + Sized + 'static {
    fn send<T: Serialize>(&mut self, message: &T) -> Result<()>;
    fn receive<T: DeserializeOwned>(&mut self) -> Result<T>;
    fn reader(&self, stop: Arc<AtomicBool>) -> Result<Self>;
    fn await_controller_close(&self) -> Result<()>;
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub name: String,
    pub compressed_sha256: String,
    pub compressed_bytes: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent<C> {
    pub source: Source,
    pub card: C,
    pub large_target_acknowledged: bool,
    pub allow_unmount: bool,
    pub settings: Option<provision::Settings>,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Opening<C> {
    Begin {
        intent: Intent<C>,
    },
    Backup {
        intent: crate::native_backup_stream::Intent<C>,
    },
    Eject {
        intent: crate::native_eject_stream::Intent<C>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command<C> {
    Begin { intent: Intent<C> },
    Chunk { bytes: Vec<u8> },
    End {},
    Confirm { confirmation: String },
    Cancel {},
    Acknowledge {},
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Checking {
        phase: String,
        done: u64,
        total: u64,
    },
    Ready {
        review: Review,
    },
    Progress {
        phase: String,
        done: u64,
        total: u64,
    },
    Result {
        receipt: Receipt,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame<T> {
    pub protocol: u32,
    pub sequence: u64,
    pub body: T,
}
pub struct Wire<T> {
    channel: T,
    sequence: u64,
}
impl<T: Channel> Wire<T> {
    pub(crate) fn await_controller_close(&self) -> Result<()> {
        self.channel.await_controller_close()
    }
    pub(crate) fn split(self, stop: Arc<AtomicBool>) -> Result<(Self, Self)> {
        let reader = self.channel.reader(stop)?;
        Ok((
            Self {
                channel: reader,
                sequence: self.sequence,
            },
            Self::new(self.channel),
        ))
    }
    pub fn new(channel: T) -> Self {
        Self {
            channel,
            sequence: 1,
        }
    }
    pub fn send<V: Serialize>(&mut self, body: V) -> Result<()> {
        self.channel.send(&Frame {
            protocol: PROTOCOL,
            sequence: self.sequence,
            body,
        })?;
        self.sequence = self
            .sequence
            .checked_add(1)
            .context("native sequence exhausted")?;
        Ok(())
    }
    pub fn receive<V: DeserializeOwned>(&mut self) -> Result<V> {
        let frame: Frame<V> = self.channel.receive()?;
        ensure!(
            frame.protocol == PROTOCOL && frame.sequence == self.sequence,
            "unexpected native protocol or sequence"
        );
        self.sequence = self
            .sequence
            .checked_add(1)
            .context("native sequence exhausted")?;
        Ok(frame.body)
    }
}
struct State {
    cancel: AtomicBool,
    protocol_failed: AtomicBool,
    token: cancel::Token,
    stop: Arc<AtomicBool>,
    phase: AtomicU8,
}
impl State {
    fn connection_failed(&self) {
        self.protocol_failed.store(true, Ordering::SeqCst);
        self.cancel();
    }
    fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.token.request();
    }
    fn check(&self) -> Result<()> {
        self.token.check()
    }
}
enum Upload {
    Chunk(Vec<u8>),
}
pub(crate) struct Input {
    receive: mpsc::Receiver<Upload>,
    state: Arc<State>,
    current: io::Cursor<Vec<u8>>,
}
impl Read for Input {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        loop {
            self.state.token.check_io()?;
            let n = self.current.read(buffer)?;
            if n > 0 {
                return Ok(n);
            }
            match self.receive.recv_timeout(Duration::from_millis(50)) {
                Ok(Upload::Chunk(bytes)) => self.current = io::Cursor::new(bytes),
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(error) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, error)),
            }
        }
    }
}
fn enqueue(send: &mpsc::SyncSender<Upload>, mut data: Upload, state: &State) -> Result<()> {
    loop {
        ensure!(!state.stop.load(Ordering::SeqCst), "native session stopped");
        // A rejected/cancelled source may still have bounded upload frames in
        // flight. Drain them without feeding a stopped validator or losing Ack.
        if state.token.is_requested() {
            return Ok(());
        }
        match send.try_send(data) {
            Ok(()) => return Ok(()),
            Err(mpsc::TrySendError::Full(value)) => {
                data = value;
                thread::sleep(Duration::from_millis(5));
            }
            Err(mpsc::TrySendError::Disconnected(_)) => return Ok(()),
        }
    }
}
struct Pump {
    state: Arc<State>,
    worker: Option<thread::JoinHandle<Result<()>>>,
}
impl Drop for Pump {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::SeqCst);
        self.state.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
fn pump<C: DeserializeOwned, T: Channel>(
    mut wire: Wire<T>,
    bytes: u64,
    upload: mpsc::SyncSender<Upload>,
    uploaded: mpsc::SyncSender<()>,
    confirm: mpsc::SyncSender<String>,
    ack: mpsc::SyncSender<()>,
    state: Arc<State>,
) -> Result<()> {
    let mut remaining = bytes;
    let mut upload = Some(upload);
    loop {
        let command: Command<C> = wire.receive()?;
        match command {
            Command::Cancel {} => {
                state.cancel();
            }
            Command::Chunk { bytes } => {
                ensure!(
                    upload.is_some()
                        && !bytes.is_empty()
                        && bytes.len() <= SOURCE_CHUNK
                        && bytes.len() as u64 <= remaining,
                    "unexpected or oversized source chunk"
                );
                remaining -= bytes.len() as u64;
                enqueue(
                    upload.as_ref().context("source already ended")?,
                    Upload::Chunk(bytes),
                    &state,
                )?;
            }
            Command::End {} => {
                ensure!(
                    remaining == 0 && upload.is_some(),
                    "source ended at an unexpected boundary"
                );
                // Upload framing belongs to this pump. A source validation error
                // can publish its terminal receipt before an already-sent End
                // is scheduled; that End must not restart/advance the operation.
                match state
                    .phase
                    .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
                {
                    Ok(_) => {
                        uploaded
                            .try_send(())
                            .context("source completion was not expected")?;
                    }
                    Err(4) => (),
                    Err(_) => bail!("source ended at an unexpected boundary"),
                }
                drop(upload.take());
            }
            Command::Confirm { confirmation } => {
                ensure!(
                    confirmation.len() == 64
                        && state
                            .phase
                            .compare_exchange(2, 3, Ordering::SeqCst, Ordering::SeqCst)
                            .is_ok(),
                    "confirmation arrived outside the ready state"
                );
                confirm
                    .try_send(confirmation)
                    .context("duplicate or abandoned confirmation")?;
            }
            Command::Acknowledge {} => {
                ensure!(
                    state.phase.load(Ordering::SeqCst) == 4,
                    "receipt was not published"
                );
                ack.try_send(())
                    .context("receipt acknowledgement was not expected")?;
                return Ok(());
            }
            Command::Begin { .. } => bail!("one install is permitted per helper session"),
        }
    }
}
fn wait<V>(receive: &mpsc::Receiver<V>, state: &State, until: Instant) -> Result<V> {
    loop {
        state.check()?;
        ensure!(Instant::now() < until, "native operation phase expired");
        match receive.recv_timeout(Duration::from_millis(50)) {
            Ok(value) => return Ok(value),
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            Err(error) => return Err(error).context("native controller disconnected"),
        }
    }
}

/// One authenticated operation. The factory sees an intent, never an alleged
/// client capability; it must resolve the device independently and retain it.
pub fn serve<C: DeserializeOwned + Send + 'static, D: CardLease, T: Channel>(
    channel: T,
    factory: impl FnOnce(&C, u64, bool, bool, &cancel::Token) -> Result<D>,
) -> Result<()> {
    serve_using(channel, factory, |source, input, cancel, progress| {
        PreparedInstall::receive(
            &source.name,
            &source.compressed_sha256,
            source.compressed_bytes,
            input,
            cancel,
            progress,
        )
    })
}
pub(crate) fn serve_using<C: DeserializeOwned + Send + 'static, D: CardLease, T: Channel>(
    channel: T,
    factory: impl FnOnce(&C, u64, bool, bool, &cancel::Token) -> Result<D>,
    prepare: impl FnOnce(
        &Source,
        Input,
        &AtomicBool,
        &mut dyn FnMut(image::InspectionProgress),
    ) -> Result<PreparedInstall>,
) -> Result<()> {
    let mut input = Wire::new(channel);
    let Command::Begin { intent } = input.receive::<Command<C>>()? else {
        bail!("native install must begin with an intent")
    };
    serve_intent_using(input, intent, factory, prepare)
}

/// Shared operation composition for unprivileged/disposable-file tests. Installed
/// helpers use serve_operations_using to provide their protected source snapshot.
pub fn serve_operations<
    C: DeserializeOwned + Send + 'static,
    D: CardLease,
    B: crate::native_backup::ReadLease,
    T: Channel,
>(
    channel: T,
    factory: impl FnOnce(&C, u64, bool, bool, &cancel::Token) -> Result<D>,
    backup_factory: impl FnOnce(&C, bool, bool, &cancel::Token) -> Result<B>,
) -> Result<()> {
    serve_operations_using(
        channel,
        factory,
        backup_factory,
        |source, input, cancel, progress| {
            PreparedInstall::receive(
                &source.name,
                &source.compressed_sha256,
                source.compressed_bytes,
                input,
                cancel,
                progress,
            )
        },
    )
}
/// Installed services select an operation once, before creating any media lease.
/// Legacy install-only fixtures continue through serve_using without a new header.
pub(crate) fn serve_operations_using<
    C: DeserializeOwned + Send + 'static,
    D: CardLease,
    B: crate::native_backup::ReadLease,
    T: Channel,
>(
    channel: T,
    factory: impl FnOnce(&C, u64, bool, bool, &cancel::Token) -> Result<D>,
    backup_factory: impl FnOnce(&C, bool, bool, &cancel::Token) -> Result<B>,
    prepare: impl FnOnce(
        &Source,
        Input,
        &AtomicBool,
        &mut dyn FnMut(image::InspectionProgress),
    ) -> Result<PreparedInstall>,
) -> Result<()> {
    serve_all_operations_using(
        channel,
        factory,
        backup_factory,
        |_, _, _, _| -> Result<std::convert::Infallible> {
            anyhow::bail!("eject is not supported by this operation service")
        },
        prepare,
    )
}

pub(crate) fn serve_all_operations_using<
    C: DeserializeOwned + Send + 'static,
    D: CardLease,
    B: crate::native_backup::ReadLease,
    E: crate::native_eject::EjectLease,
    T: Channel,
>(
    channel: T,
    factory: impl FnOnce(&C, u64, bool, bool, &cancel::Token) -> Result<D>,
    backup_factory: impl FnOnce(&C, bool, bool, &cancel::Token) -> Result<B>,
    eject_factory: impl FnOnce(&C, bool, bool, &cancel::Token) -> Result<E>,
    prepare: impl FnOnce(
        &Source,
        Input,
        &AtomicBool,
        &mut dyn FnMut(image::InspectionProgress),
    ) -> Result<PreparedInstall>,
) -> Result<()> {
    let mut input = Wire::new(channel);
    match input.receive::<Opening<C>>()? {
        Opening::Begin { intent } => serve_intent_using(input, intent, factory, prepare),
        Opening::Backup { intent } => {
            crate::native_backup_stream::serve(input, intent, backup_factory)
        }
        Opening::Eject { intent } => {
            crate::native_eject_stream::serve(input, intent, eject_factory)
        }
    }
}
fn serve_intent_using<C: DeserializeOwned + Send + 'static, D: CardLease, T: Channel>(
    input: Wire<T>,
    intent: Intent<C>,
    factory: impl FnOnce(&C, u64, bool, bool, &cancel::Token) -> Result<D>,
    prepare: impl FnOnce(
        &Source,
        Input,
        &AtomicBool,
        &mut dyn FnMut(image::InspectionProgress),
    ) -> Result<PreparedInstall>,
) -> Result<()> {
    let state = Arc::new(State {
        cancel: AtomicBool::new(false),
        protocol_failed: AtomicBool::new(false),
        token: cancel::Token::default(),
        stop: Arc::new(AtomicBool::new(false)),
        phase: AtomicU8::new(0),
    });
    let (reader, mut output) = input.split(state.stop.clone())?;
    let (upload_send, upload_receive) = mpsc::sync_channel(2);
    let (uploaded_send, uploaded_receive) = mpsc::sync_channel(1);
    let (confirm_send, confirm_receive) = mpsc::sync_channel(1);
    let (ack_send, ack_receive) = mpsc::sync_channel(1);
    let reader_state = state.clone();
    let worker = thread::spawn(move || {
        let result = pump::<C, T>(
            reader,
            intent.source.compressed_bytes,
            upload_send,
            uploaded_send,
            confirm_send,
            ack_send,
            reader_state.clone(),
        );
        if result.is_err() {
            reader_state.connection_failed();
        }
        result
    });
    let _pump = Pump {
        state: state.clone(),
        worker: Some(worker),
    };
    let mut cleanup_known = true;
    let attempt = (|| -> Result<Receipt> {
        if let Some(settings) = &intent.settings {
            settings.render()?;
        }
        let mut last = Instant::now() - Duration::from_secs(1);
        let source = prepare(
            &intent.source,
            Input {
                receive: upload_receive,
                state: state.clone(),
                current: io::Cursor::new(Vec::new()),
            },
            &state.cancel,
            &mut |p: image::InspectionProgress| {
                // Receiving the source intentionally produces no outbound frames:
                // the controller is uploading and cannot drain a full response pipe.
                if state.phase.load(Ordering::SeqCst) > 0
                    && last.elapsed() >= Duration::from_millis(250)
                {
                    let (phase, done, total) = match p {
                        image::InspectionProgress::Compressed { checked, total } => {
                            ("checking download", checked, total)
                        }
                        image::InspectionProgress::Expanded { checked } => {
                            ("checking expanded image", checked, 0)
                        }
                        image::InspectionProgress::Layout => ("checking image layout", 0, 0),
                    };
                    if output
                        .send(Event::Checking {
                            phase: phase.into(),
                            done,
                            total,
                        })
                        .is_err()
                    {
                        state.connection_failed();
                    }
                    last = Instant::now();
                }
            },
        )?;
        wait(
            &uploaded_receive,
            &state,
            Instant::now() + Duration::from_secs(30),
        )?;
        state.check()?;
        cleanup_known = false;
        let lease = factory(
            &intent.card,
            source.review().minimum_capacity,
            intent.large_target_acknowledged,
            intent.allow_unmount,
            &state.token,
        )?;
        let ready = Ready::prepare(source, lease, intent.settings)?;
        cleanup_known = true;
        let review = ready.review();
        state.phase.store(2, Ordering::SeqCst);
        if output.send(Event::Ready { review }).is_err() {
            state.connection_failed();
            return Ok(ready.cancel());
        }
        let confirmation = wait(
            &confirm_receive,
            &state,
            Instant::now() + Duration::from_secs(120),
        );
        match confirmation {
            Ok(confirmation) => {
                Ok(
                    ready.execute(&confirmation, &state.cancel, |p: write::Progress| {
                        if last.elapsed() >= Duration::from_millis(250) {
                            if output
                                .send(Event::Progress {
                                    phase: p.phase.as_str().into(),
                                    done: p.done,
                                    total: p.total,
                                })
                                .is_err()
                            {
                                state.connection_failed();
                            }
                            last = Instant::now();
                        }
                    }),
                )
            }
            Err(_) if state.token.is_requested() => Ok(ready.cancel()),
            Err(error) => {
                let mut receipt = ready.cancel();
                receipt.outcome = Outcome::Failed;
                receipt.error = Some(format!("{error:#}"));
                Ok(receipt)
            }
        }
    })();
    let mut receipt = attempt.unwrap_or_else(|error| Receipt {
        outcome: if state.token.is_requested() {
            Outcome::Cancelled
        } else {
            Outcome::Failed
        },
        card_may_be_incomplete: false,
        cleanup_completed: cleanup_known,
        error: Some(format!("{error:#}")),
    });
    if state.protocol_failed.load(Ordering::SeqCst) {
        receipt.outcome = Outcome::Failed;
        let detail = "native controller protocol or connection failed";
        receipt.error = Some(match receipt.error {
            Some(error) => format!("{detail}; {error}"),
            None => detail.into(),
        });
    }
    state.phase.store(4, Ordering::SeqCst);
    output.send(Event::Result { receipt })?;
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        ensure!(
            Instant::now() < until,
            "native receipt acknowledgement expired"
        );
        match ack_receive.recv_timeout(Duration::from_millis(50)) {
            Ok(()) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            Err(error) => return Err(error).context("native receipt was not acknowledged"),
        }
    }
    output.await_controller_close()
}

#[cfg(all(unix, any(target_os = "macos", test)))]
impl Channel for crate::native_unix::AnonymousStream {
    fn send<T: Serialize>(&mut self, message: &T) -> Result<()> {
        Self::send(self, message)
    }
    fn receive<T: DeserializeOwned>(&mut self) -> Result<T> {
        Self::receive(self)
    }
    fn reader(&self, stop: Arc<AtomicBool>) -> Result<Self> {
        Self::reader(self, stop)
    }
    fn await_controller_close(&self) -> Result<()> {
        Self::await_controller_close(self)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;
    #[test]
    fn io_boundary_upload_cancellation_preserves_typed_cause_and_pending_bytes() {
        let (_send, receive) = mpsc::channel();
        let state = Arc::new(State {
            cancel: AtomicBool::new(false),
            protocol_failed: AtomicBool::new(false),
            token: cancel::Token::default(),
            stop: Arc::new(AtomicBool::new(false)),
            phase: AtomicU8::new(0),
        });
        state.cancel();
        let mut input = Input {
            receive,
            state,
            current: io::Cursor::new(vec![17; 512]),
        };
        let mut bytes = [99; 512];
        let error = input.read(&mut bytes).unwrap_err();
        assert!(cancel::is_cancelled(&anyhow::Error::new(error)));
        assert_eq!(bytes, [99; 512]);
        assert_eq!(input.current.position(), 0);
    }
    pub(crate) struct Memory {
        send: mpsc::SyncSender<Vec<u8>>,
        receive: Arc<Mutex<mpsc::Receiver<Vec<u8>>>>,
        stop: Option<Arc<AtomicBool>>,
        until: Instant,
    }
    impl Memory {
        pub(crate) fn pair() -> (Self, Self) {
            let (a, b) = mpsc::sync_channel(2);
            let (c, d) = mpsc::sync_channel(2);
            let until = Instant::now() + Duration::from_secs(5);
            (
                Self {
                    send: a,
                    receive: Arc::new(Mutex::new(d)),
                    stop: None,
                    until,
                },
                Self {
                    send: c,
                    receive: Arc::new(Mutex::new(b)),
                    stop: None,
                    until,
                },
            )
        }
        fn check(&self) -> Result<()> {
            ensure!(
                Instant::now() < self.until
                    && !self.stop.as_ref().is_some_and(|s| s.load(Ordering::SeqCst)),
                "test channel stopped"
            );
            Ok(())
        }
    }
    impl Channel for Memory {
        fn send<T: Serialize>(&mut self, message: &T) -> Result<()> {
            let mut bytes = serde_json::to_vec(message)?;
            ensure!(bytes.len() <= 128 * 1024, "oversized frame");
            loop {
                self.check()?;
                match self.send.try_send(bytes) {
                    Ok(()) => return Ok(()),
                    Err(mpsc::TrySendError::Full(b)) => {
                        bytes = b;
                        thread::sleep(Duration::from_millis(1));
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }
        fn receive<T: DeserializeOwned>(&mut self) -> Result<T> {
            loop {
                self.check()?;
                match self
                    .receive
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_millis(5))
                {
                    Ok(bytes) => return Ok(serde_json::from_slice(&bytes)?),
                    Err(mpsc::RecvTimeoutError::Timeout) => (),
                    Err(e) => return Err(e.into()),
                }
            }
        }
        fn reader(&self, stop: Arc<AtomicBool>) -> Result<Self> {
            Ok(Self {
                send: self.send.clone(),
                receive: self.receive.clone(),
                stop: Some(stop),
                until: self.until,
            })
        }
        fn await_controller_close(&self) -> Result<()> {
            loop {
                self.check()?;
                match self
                    .receive
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_millis(5))
                {
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                    Err(mpsc::RecvTimeoutError::Timeout) => (),
                    Ok(_) => bail!("trailing control bytes"),
                }
            }
        }
    }
    struct Device {
        bytes: io::Cursor<Vec<u8>>,
        writes: Arc<AtomicBool>,
    }
    impl Read for Device {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.bytes.read(b)
        }
    }
    impl std::io::Seek for Device {
        fn seek(&mut self, p: std::io::SeekFrom) -> io::Result<u64> {
            self.bytes.seek(p)
        }
    }
    impl std::io::Write for Device {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.writes.store(true, Ordering::SeqCst);
            self.bytes.write(b)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl CardLease for Device {
        fn capacity(&self) -> u64 {
            self.bytes.get_ref().len() as u64
        }
        fn revalidate(&mut self) -> Result<()> {
            Ok(())
        }
        fn synchronize(&mut self) -> Result<()> {
            Ok(())
        }
        fn release(self) -> Result<()> {
            Ok(())
        }
    }
    fn begin() -> Command<u32> {
        Command::Begin {
            intent: Intent {
                source: Source {
                    name: "dslot-test-rg-ds-plus.img.xz".into(),
                    compressed_sha256: "a".repeat(64),
                    compressed_bytes: 4,
                },
                card: 1,
                large_target_acknowledged: false,
                allow_unmount: true,
                settings: None,
            },
        }
    }
    fn fixture(
        _: &Source,
        mut input: Input,
        cancel: &AtomicBool,
        _: &mut dyn FnMut(image::InspectionProgress),
    ) -> Result<PreparedInstall> {
        // Private composition fixture only. Production serve always uses the full
        // RG DS+ archive/GPT validator; no test flag or miniature image is admitted.
        let mut bytes = [0; 4];
        input.read_exact(&mut bytes)?;
        ensure!(&bytes == b"test", "fixture stream changed");
        crate::cancel::Check::check(cancel)?;
        Ok(crate::native_install::tests::source().1)
    }
    fn receive_result(reader: &mut Wire<Memory>) -> Receipt {
        loop {
            match reader.receive::<Event>().unwrap() {
                Event::Result { receipt } => return receipt,
                Event::Progress { .. } | Event::Checking { .. } => (),
                Event::Ready { .. } => panic!("unexpected second review"),
            }
        }
    }
    #[test]
    fn rejected_source_accepts_its_in_flight_end_before_receipt_ack() {
        for early_rejection in [false, true] {
            let (client, server) = Memory::pair();
            let worker = thread::spawn(move || {
                serve::<u32, Device, _>(server, |_, _, _, _, _| -> Result<Device> {
                    panic!("invalid source reached media admission")
                })
            });
            let (mut response, mut command) = Wire::new(client)
                .split(Arc::new(AtomicBool::new(false)))
                .unwrap();
            command
                .send(Command::Begin {
                    intent: Intent {
                        source: Source {
                            name: if early_rejection {
                                "invalid.img.xz"
                            } else {
                                "dslot-test-rg-ds-plus.img.xz"
                            }
                            .into(),
                            compressed_sha256: "00".repeat(32),
                            compressed_bytes: 1,
                        },
                        card: 1_u32,
                        large_target_acknowledged: false,
                        allow_unmount: true,
                        settings: None,
                    },
                })
                .unwrap();
            if !early_rejection {
                command
                    .send(Command::<u32>::Chunk { bytes: vec![0] })
                    .unwrap();
            }
            // Force rejection BEFORE the remaining valid upload tail arrives;
            // do not depend on the scheduler to reproduce the Windows ordering.
            let receipt = receive_result(&mut response);
            assert_eq!(receipt.outcome, Outcome::Failed);
            assert!(receipt.cleanup_completed && !receipt.card_may_be_incomplete);
            if early_rejection {
                command
                    .send(Command::<u32>::Chunk { bytes: vec![0] })
                    .unwrap();
            }
            command.send(Command::<u32>::End {}).unwrap();
            command.send(Command::<u32>::Acknowledge {}).unwrap();
            drop(command);
            drop(response);
            worker.join().unwrap().unwrap();
        }
    }
    #[test]
    fn terminal_upload_drain_still_rejects_overrun_early_end_and_duplicate_end() {
        for fault in ["overrun", "early_end", "duplicate_end"] {
            let (client, server) = Memory::pair();
            let worker = thread::spawn(move || {
                serve::<u32, Device, _>(server, |_, _, _, _, _| -> Result<Device> {
                    panic!("rejected source reached media admission")
                })
            });
            let (mut response, mut command) = Wire::new(client)
                .split(Arc::new(AtomicBool::new(false)))
                .unwrap();
            command
                .send(Command::Begin {
                    intent: Intent {
                        source: Source {
                            name: "invalid.img.xz".into(),
                            compressed_sha256: "00".repeat(32),
                            compressed_bytes: 1,
                        },
                        card: 1_u32,
                        large_target_acknowledged: false,
                        allow_unmount: true,
                        settings: None,
                    },
                })
                .unwrap();
            assert_eq!(receive_result(&mut response).outcome, Outcome::Failed);
            match fault {
                "overrun" => command
                    .send(Command::<u32>::Chunk { bytes: vec![0; 2] })
                    .unwrap(),
                "early_end" => command.send(Command::<u32>::End {}).unwrap(),
                _ => {
                    command
                        .send(Command::<u32>::Chunk { bytes: vec![0] })
                        .unwrap();
                    command.send(Command::<u32>::End {}).unwrap();
                    command.send(Command::<u32>::End {}).unwrap();
                }
            }
            drop(command);
            drop(response);
            assert!(worker.join().unwrap().is_err(), "{fault}");
        }
    }
    #[test]
    fn complete_stream_requires_upload_end_fresh_review_confirmation_and_receipt_ack() {
        let (client, server) = Memory::pair();
        let writes = Arc::new(AtomicBool::new(false));
        let observed = writes.clone();
        let worker = thread::spawn(move || {
            serve_using(
                server,
                move |card: &u32, minimum, _, _, _| {
                    ensure!(*card == 1 && minimum < 3 * 1024 * 1024, "bad selection");
                    Ok(Device {
                        bytes: io::Cursor::new(vec![0; 3 * 1024 * 1024]),
                        writes,
                    })
                },
                fixture,
            )
        });
        let mut reader = Wire::new(client.reader(Arc::new(AtomicBool::new(false))).unwrap());
        let mut writer = Wire::new(client);
        writer.send(begin()).unwrap();
        writer
            .send(Command::<u32>::Chunk {
                bytes: b"test".to_vec(),
            })
            .unwrap();
        writer.send(Command::<u32>::End {}).unwrap();
        let review = match reader.receive().unwrap() {
            Event::Ready { review } => review,
            Event::Result { receipt } => panic!("missing review: {receipt:?}"),
            _ => panic!("unexpected event before review"),
        };
        assert!(!observed.load(Ordering::SeqCst));
        writer
            .send(Command::<u32>::Confirm {
                confirmation: review.confirmation,
            })
            .unwrap();
        let result = receive_result(&mut reader);
        assert_eq!(result.outcome, Outcome::Complete);
        assert!(result.cleanup_completed);
        assert!(observed.load(Ordering::SeqCst));
        writer.send(Command::<u32>::Acknowledge {}).unwrap();
        drop(reader);
        drop(writer);
        worker.join().unwrap().unwrap();
    }
    #[test]
    fn cancellation_during_upload_and_at_review_releases_and_delivers_a_receipt() {
        for at_review in [false, true] {
            let (client, server) = Memory::pair();
            let writes = Arc::new(AtomicBool::new(false));
            let observed = writes.clone();
            let worker = thread::spawn(move || {
                serve_using(
                    server,
                    move |_: &u32, _, _, _, _| {
                        Ok(Device {
                            bytes: io::Cursor::new(vec![0; 3 * 1024 * 1024]),
                            writes,
                        })
                    },
                    fixture,
                )
            });
            let mut reader = Wire::new(client.reader(Arc::new(AtomicBool::new(false))).unwrap());
            let mut writer = Wire::new(client);
            writer.send(begin()).unwrap();
            if at_review {
                writer
                    .send(Command::<u32>::Chunk {
                        bytes: b"test".to_vec(),
                    })
                    .unwrap();
                writer.send(Command::<u32>::End {}).unwrap();
                match reader.receive::<Event>().unwrap() {
                    Event::Ready { .. } => (),
                    Event::Result { receipt } => panic!("missing cancellable review: {receipt:?}"),
                    _ => panic!("unexpected event before cancellable review"),
                }
            }
            writer.send(Command::<u32>::Cancel {}).unwrap();
            let receipt = receive_result(&mut reader);
            assert_eq!(receipt.outcome, Outcome::Cancelled);
            assert!(!receipt.card_may_be_incomplete);
            assert!(receipt.cleanup_completed);
            assert!(!observed.load(Ordering::SeqCst));
            writer.send(Command::<u32>::Acknowledge {}).unwrap();
            drop(reader);
            drop(writer);
            worker.join().unwrap().unwrap();
        }
    }
    struct BrokenOutput {
        inner: Memory,
        kind: &'static str,
        failed: Arc<AtomicBool>,
        lose_receipt: bool,
    }
    impl Channel for BrokenOutput {
        fn send<T: Serialize>(&mut self, message: &T) -> Result<()> {
            let value = serde_json::to_value(message)?;
            let body = &value["body"];
            let selected = body["kind"] == self.kind
                && (self.kind != "progress" || body["phase"] == "writing");
            if selected || (self.lose_receipt && self.failed.load(Ordering::SeqCst)) {
                self.failed.store(true, Ordering::SeqCst);
                bail!("injected outbound connection failure");
            }
            self.inner.send(message)
        }
        fn receive<T: DeserializeOwned>(&mut self) -> Result<T> {
            self.inner.receive()
        }
        fn reader(&self, stop: Arc<AtomicBool>) -> Result<Self> {
            Ok(Self {
                inner: self.inner.reader(stop)?,
                kind: self.kind,
                failed: self.failed.clone(),
                lose_receipt: self.lose_receipt,
            })
        }
        fn await_controller_close(&self) -> Result<()> {
            self.inner.await_controller_close()
        }
    }
    struct CleanupDevice {
        inner: Device,
        events: Arc<Mutex<Vec<&'static str>>>,
        slow_first_write: bool,
    }
    impl Read for CleanupDevice {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            self.inner.read(bytes)
        }
    }
    impl std::io::Seek for CleanupDevice {
        fn seek(&mut self, position: std::io::SeekFrom) -> io::Result<u64> {
            self.inner.seek(position)
        }
    }
    impl std::io::Write for CleanupDevice {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.slow_first_write {
                // Let a real writing progress event pass the production throttle.
                self.slow_first_write = false;
                thread::sleep(Duration::from_millis(300));
            }
            self.events.lock().unwrap().push("write");
            self.inner.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.inner.flush()
        }
    }
    impl CardLease for CleanupDevice {
        fn capacity(&self) -> u64 {
            self.inner.capacity()
        }
        fn revalidate(&mut self) -> Result<()> {
            self.inner.revalidate()
        }
        fn synchronize(&mut self) -> Result<()> {
            self.events.lock().unwrap().push("sync");
            Ok(())
        }
        fn release(self) -> Result<()> {
            self.events.lock().unwrap().push("release");
            Ok(())
        }
    }
    #[test]
    fn outbound_failure_is_failed_and_releases_even_when_the_receipt_is_lost() {
        for (kind, lose_receipt) in [
            ("checking", false),
            ("ready", false),
            ("progress", false),
            ("progress", true),
        ] {
            let (client, server) = Memory::pair();
            let failed = Arc::new(AtomicBool::new(false));
            let injected = failed.clone();
            let events = Arc::new(Mutex::new(Vec::new()));
            let observed = events.clone();
            let worker = thread::spawn(move || {
                serve_using(
                    BrokenOutput {
                        inner: server,
                        kind,
                        failed: injected,
                        lose_receipt,
                    },
                    move |_: &u32, _, _, _, _| {
                        ensure!(kind != "checking", "failed source reached device admission");
                        Ok(CleanupDevice {
                            inner: Device {
                                bytes: io::Cursor::new(vec![0; 3 * 1024 * 1024]),
                                writes: Arc::new(AtomicBool::new(false)),
                            },
                            events,
                            slow_first_write: true,
                        })
                    },
                    move |source, input, cancel, progress| {
                        let state = input.state.clone();
                        let prepared = fixture(source, input, cancel, progress)?;
                        if kind == "checking" {
                            let until = Instant::now() + Duration::from_secs(2);
                            while state.phase.load(Ordering::SeqCst) == 0 {
                                state.check()?;
                                ensure!(Instant::now() < until, "test upload end not received");
                                thread::sleep(Duration::from_millis(1));
                            }
                            progress(image::InspectionProgress::Layout);
                            crate::cancel::Check::check(cancel)?;
                        }
                        Ok(prepared)
                    },
                )
            });
            let mut reader = Wire::new(client.reader(Arc::new(AtomicBool::new(false))).unwrap());
            let mut writer = Wire::new(client);
            writer.send(begin()).unwrap();
            writer
                .send(Command::<u32>::Chunk {
                    bytes: b"test".to_vec(),
                })
                .unwrap();
            writer.send(Command::<u32>::End {}).unwrap();
            if kind == "progress" {
                let Event::Ready { review } = reader.receive().unwrap() else {
                    panic!("missing review before outbound write failure");
                };
                writer
                    .send(Command::<u32>::Confirm {
                        confirmation: review.confirmation,
                    })
                    .unwrap();
            }
            if lose_receipt {
                while let Ok(event) = reader.receive::<Event>() {
                    assert!(
                        matches!(event, Event::Progress { .. }),
                        "lost receipt was published"
                    );
                }
            } else {
                let receipt = receive_result(&mut reader);
                assert_eq!(receipt.outcome, Outcome::Failed, "{kind}");
                assert!(receipt.cleanup_completed);
                assert_eq!(receipt.card_may_be_incomplete, kind == "progress");
                assert!(
                    receipt
                        .error
                        .unwrap()
                        .contains("protocol or connection failed")
                );
                writer.send(Command::<u32>::Acknowledge {}).unwrap();
            }
            drop(reader);
            drop(writer);
            assert_eq!(worker.join().unwrap().is_err(), lose_receipt);
            assert!(
                failed.load(Ordering::SeqCst),
                "{kind} fault was not reached"
            );
            let events = observed.lock().unwrap();
            match kind {
                "checking" => assert!(events.is_empty(), "source failure admitted a card"),
                "ready" => assert_eq!(*events, ["release"]),
                _ => {
                    assert!(events.contains(&"write"));
                    assert!(events.ends_with(&["sync", "release"]), "{events:?}");
                }
            }
        }
    }
    #[test]
    fn malformed_protocol_replay_unknown_fields_and_source_overrun_are_rejected() {
        for data in [r#"{"kind":"end","extra":true}"#, r#"{"kind":"flash"}"#] {
            assert!(serde_json::from_str::<Command<u32>>(data).is_err());
        }
        let (client, mut server) = Memory::pair();
        let mut wire = Wire::new(client);
        server
            .send(&Frame {
                protocol: PROTOCOL,
                sequence: 2,
                body: true,
            })
            .unwrap();
        assert!(wire.receive::<bool>().is_err());
        let (client, server) = Memory::pair();
        let worker = thread::spawn(move || {
            serve_using(
                server,
                |_: &u32, _, _, _, _| -> Result<Device> {
                    panic!("bad source reached a device factory")
                },
                fixture,
            )
        });
        let mut writer = Wire::new(client);
        writer.send(begin()).unwrap();
        writer
            .send(Command::<u32>::Chunk { bytes: vec![1; 5] })
            .unwrap();
        drop(writer);
        assert!(worker.join().unwrap().is_err());
    }
}
