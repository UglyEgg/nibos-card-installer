//! One read-only backup over an already authenticated native operation channel.
//! No caller paths, source upload, erase confirmation or writable media factory.
use crate::{
    cancel,
    native_backup::{self, Capture, ReadLease},
    native_stream::{Channel, Wire},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{self, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent<C> {
    pub card: C,
    pub expected_bytes: u64,
    pub large_target_acknowledged: bool,
    pub allow_unmount: bool,
}
/// Send only the distinct backup opening on an already authenticated channel.
/// This creates no media authority; the helper independently admits the intent.
pub fn begin<C: Serialize, T: Channel>(wire: &mut Wire<T>, intent: Intent<C>) -> Result<()> {
    wire.send(crate::native_stream::Opening::Backup { intent })
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Cancel {},
    Acknowledge {},
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Chunk {
        bytes: Vec<u8>,
    },
    Result {
        outcome: crate::native_transaction::Outcome,
        capture: Option<Capture>,
        cleanup_completed: bool,
        error: Option<String>,
    },
}
struct State {
    cancel: cancel::Token,
    failed: AtomicBool,
    terminal: AtomicBool,
    stop: Arc<AtomicBool>,
}
struct Pump {
    state: Arc<State>,
    worker: Option<thread::JoinHandle<Result<()>>>,
}
impl Drop for Pump {
    fn drop(&mut self) {
        self.state.cancel.request();
        self.state.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
struct Output<'a, T: Channel> {
    wire: &'a mut Wire<T>,
    state: &'a State,
}
impl<T: Channel> Write for Output<'_, T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        self.state.cancel.check().map_err(io::Error::other)?;
        let count = bytes.len().min(crate::native_stream::SOURCE_CHUNK);
        let bytes = &bytes[..count];
        ensure_chunk(bytes).map_err(io::Error::other)?;
        self.wire
            .send(Event::Chunk {
                bytes: bytes.to_vec(),
            })
            .map_err(io::Error::other)?;
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn ensure_chunk(bytes: &[u8]) -> Result<()> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= crate::native_stream::SOURCE_CHUNK,
        "invalid native backup chunk size"
    );
    Ok(())
}
pub(crate) fn serve<C: DeserializeOwned + Send + 'static, L: ReadLease, T: Channel>(
    input: Wire<T>,
    intent: Intent<C>,
    factory: impl FnOnce(&C, bool, bool, &cancel::Token) -> Result<L>,
) -> Result<()> {
    ensure!(
        intent.expected_bytes > 0
            && intent.expected_bytes <= 2_000_000_000_000
            && intent.expected_bytes.is_multiple_of(512),
        "invalid reviewed backup capacity"
    );
    let state = Arc::new(State {
        cancel: cancel::Token::default(),
        failed: AtomicBool::new(false),
        terminal: AtomicBool::new(false),
        stop: Arc::new(AtomicBool::new(false)),
    });
    let (mut reader, mut output) = input.split(state.stop.clone())?;
    let (ack_send, ack_receive) = mpsc::sync_channel(1);
    let reader_state = state.clone();
    let worker = thread::spawn(move || {
        let result = (|| {
            loop {
                match reader.receive::<Command>()? {
                    Command::Cancel {} => {
                        reader_state.cancel.request();
                    }
                    Command::Acknowledge {} => {
                        ensure!(
                            reader_state.terminal.load(Ordering::SeqCst),
                            "early backup acknowledgement"
                        );
                        ack_send
                            .try_send(())
                            .context("backup already acknowledged")?;
                        return Ok(());
                    }
                }
            }
        })();
        if result.is_err() {
            reader_state.failed.store(true, Ordering::SeqCst);
            reader_state.cancel.request();
        }
        result
    });
    let _pump = Pump {
        state: state.clone(),
        worker: Some(worker),
    };
    let mut cleanup_completed = false;
    let result = (|| {
        state.cancel.check()?;
        let lease = factory(
            &intent.card,
            intent.large_target_acknowledged,
            intent.allow_unmount,
            &state.cancel,
        )?;
        let result = native_backup::capture(
            lease,
            intent.expected_bytes,
            Output {
                wire: &mut output,
                state: &state,
            },
            &state.cancel,
            |_, _| {},
        );
        cleanup_completed = match &result {
            Ok(_) => true,
            Err(error) => native_backup::cleanup_confirmed(error),
        };
        result
    })();
    let result = if state.failed.load(Ordering::SeqCst) {
        Err(anyhow::anyhow!(
            "native backup controller protocol or connection failed"
        ))
    } else {
        result
    };
    let result = result.and_then(|capture| {
        state.cancel.check()?;
        Ok(capture)
    });
    let outcome = match &result {
        Ok(_) => crate::native_transaction::Outcome::Complete,
        Err(error) if cleanup_completed && cancel::is_cancelled(error) => {
            crate::native_transaction::Outcome::Cancelled
        }
        Err(_) => crate::native_transaction::Outcome::Failed,
    };
    let (capture, error) = match result {
        Ok(capture) => (Some(capture), None),
        Err(error) => (None, Some(format!("{error:#}"))),
    };
    state.terminal.store(true, Ordering::SeqCst);
    output.send(Event::Result {
        outcome,
        capture,
        cleanup_completed,
        error,
    })?;
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        ensure!(
            Instant::now() < until,
            "backup receipt acknowledgement expired"
        );
        if state.failed.load(Ordering::SeqCst) {
            bail!("backup acknowledgement failed");
        }
        match ack_receive.recv_timeout(Duration::from_millis(50)) {
            Ok(()) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            Err(error) => return Err(error).context("backup receipt was not acknowledged"),
        }
    }
    output.await_controller_close()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_stream::{Frame, SOURCE_CHUNK};
    use sha2::{Digest, Sha256};
    use std::{
        io::{Cursor, Read, Seek, SeekFrom},
        sync::{Mutex, atomic::AtomicUsize},
    };

    struct Records {
        frames: Arc<Mutex<Vec<Frame<Event>>>>,
        cancel: cancel::Token,
        cancel_after: Option<usize>,
    }
    impl Channel for Records {
        fn send<T: Serialize>(&mut self, message: &T) -> Result<()> {
            let frame = serde_json::from_value(serde_json::to_value(message)?)?;
            let mut frames = self.frames.lock().unwrap();
            frames.push(frame);
            if self.cancel_after == Some(frames.len()) {
                self.cancel.request();
            }
            Ok(())
        }
        fn receive<T: DeserializeOwned>(&mut self) -> Result<T> {
            bail!("no input in recording channel")
        }
        fn reader(&self, _: Arc<AtomicBool>) -> Result<Self> {
            bail!("no input in recording channel")
        }
        fn await_controller_close(&self) -> Result<()> {
            Ok(())
        }
    }
    struct Source {
        data: Cursor<Vec<u8>>,
        short: Option<usize>,
        reads: Arc<AtomicUsize>,
        released: Arc<AtomicUsize>,
    }
    impl Read for Source {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let n = bytes.len().min(self.short.unwrap_or(bytes.len()));
            self.data.read(&mut bytes[..n])
        }
    }
    impl Seek for Source {
        fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
            self.data.seek(position)
        }
    }
    impl ReadLease for Source {
        fn capacity(&self) -> u64 {
            self.data.get_ref().len() as u64
        }
        fn revalidate(&mut self) -> Result<()> {
            Ok(())
        }
        fn release(self) -> Result<()> {
            self.released.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }
    fn state() -> State {
        State {
            cancel: cancel::Token::default(),
            failed: AtomicBool::new(false),
            terminal: AtomicBool::new(false),
            stop: Arc::new(AtomicBool::new(false)),
        }
    }
    fn data() -> Vec<u8> {
        (0..2 * 1024 * 1024 + 512)
            .map(|n| (n * 17 % 251) as u8)
            .collect()
    }
    fn verify(frames: &[Frame<Event>], expected: &[u8]) {
        let mut actual = Vec::new();
        for (index, frame) in frames.iter().enumerate() {
            assert_eq!(frame.protocol, crate::native_stream::PROTOCOL);
            assert_eq!(frame.sequence, index as u64 + 1);
            match &frame.body {
                Event::Chunk { bytes } => {
                    assert!(!bytes.is_empty() && bytes.len() <= SOURCE_CHUNK);
                    actual.extend_from_slice(bytes);
                }
                _ => panic!("unexpected non-data event"),
            }
        }
        assert_eq!(actual, expected);
    }
    #[test]
    fn large_writes_are_split_without_oversized_or_empty_frames() {
        let state = state();
        let frames = Arc::new(Mutex::new(Vec::new()));
        let mut wire = Wire::new(Records {
            frames: frames.clone(),
            cancel: state.cancel.clone(),
            cancel_after: None,
        });
        let mut output = Output {
            wire: &mut wire,
            state: &state,
        };
        let data = data();
        // The wire-frame validator still rejects an oversized packet. A Write
        // caller's buffer is not itself a packet and must be split instead.
        assert!(ensure_chunk(&data).is_err());
        assert_eq!(output.write(&[]).unwrap(), 0);
        assert!(frames.lock().unwrap().is_empty());
        output.write_all(&data).unwrap();
        verify(&frames.lock().unwrap(), &data);
    }
    #[test]
    fn storage_reads_are_independent_of_frames_and_short_reads_remain_valid() {
        for short in [None, Some(SOURCE_CHUNK)] {
            let data = data();
            let state = state();
            let frames = Arc::new(Mutex::new(Vec::new()));
            let reads = Arc::new(AtomicUsize::new(0));
            let released = Arc::new(AtomicUsize::new(0));
            let source = Source {
                data: Cursor::new(data.clone()),
                short,
                reads: reads.clone(),
                released: released.clone(),
            };
            let mut wire = Wire::new(Records {
                frames: frames.clone(),
                cancel: state.cancel.clone(),
                cancel_after: None,
            });
            let summary = native_backup::capture(
                source,
                data.len() as u64,
                Output {
                    wire: &mut wire,
                    state: &state,
                },
                &state.cancel,
                |_, _| {},
            )
            .unwrap();
            assert_eq!(summary.bytes, data.len() as u64);
            assert_eq!(summary.raw_sha256, format!("{:x}", Sha256::digest(&data)));
            assert_eq!(released.load(Ordering::SeqCst), 1);
            let frames = frames.lock().unwrap();
            verify(&frames, &data);
            let reads = reads.load(Ordering::SeqCst);
            if short.is_none() {
                assert!(
                    reads * 8 < frames.len(),
                    "storage reads recoupled to small transport frames"
                );
            } else {
                // Deliberate small-read control: byte/framing correctness still
                // holds while the observation detects the larger I/O count.
                assert!(reads >= frames.len());
            }
        }
    }
    #[test]
    fn cancellation_between_frames_releases_even_inside_a_large_storage_block() {
        let data = data();
        let state = state();
        let frames = Arc::new(Mutex::new(Vec::new()));
        let released = Arc::new(AtomicUsize::new(0));
        let source = Source {
            data: Cursor::new(data.clone()),
            short: None,
            reads: Arc::new(AtomicUsize::new(0)),
            released: released.clone(),
        };
        let mut wire = Wire::new(Records {
            frames: frames.clone(),
            cancel: state.cancel.clone(),
            cancel_after: Some(2),
        });
        let error = native_backup::capture(
            source,
            data.len() as u64,
            Output {
                wire: &mut wire,
                state: &state,
            },
            &state.cancel,
            |_, _| {},
        )
        .unwrap_err();
        assert!(cancel::is_cancelled(&error), "{error:#}");
        assert_eq!(released.load(Ordering::SeqCst), 1);
        let frames = frames.lock().unwrap();
        assert_eq!(frames.len(), 2);
        verify(&frames, &data[..SOURCE_CHUNK * 2]);
    }
}
