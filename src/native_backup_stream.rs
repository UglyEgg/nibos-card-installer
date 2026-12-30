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
        self.state.cancel.check().map_err(io::Error::other)?;
        ensure_chunk(bytes).map_err(io::Error::other)?;
        self.wire
            .send(Event::Chunk {
                bytes: bytes.to_vec(),
            })
            .map_err(io::Error::other)?;
        Ok(bytes.len())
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
