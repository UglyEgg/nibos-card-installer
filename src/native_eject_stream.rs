//! Terminal eject over an already authenticated native operation channel.
//! No image upload, archive path, writable factory, or erase command is accepted.
use crate::{
    cancel,
    native_eject::{self, EjectLease},
    native_stream::{Channel, Wire},
    native_transaction::{Outcome, Receipt},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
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
    pub large_target_acknowledged: bool,
    pub allow_unmount: bool,
}
pub fn begin<C: Serialize, T: Channel>(wire: &mut Wire<T>, intent: Intent<C>) -> Result<()> {
    wire.send(crate::native_stream::Opening::Eject { intent })
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Cancel {},
    Acknowledge {},
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Result { receipt: Receipt },
}

struct State {
    cancel: cancel::Token,
    terminal: AtomicBool,
    failed: AtomicBool,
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
pub(crate) fn serve<C: DeserializeOwned, L: EjectLease, T: Channel>(
    input: Wire<T>,
    intent: Intent<C>,
    factory: impl FnOnce(&C, bool, bool, &cancel::Token) -> Result<L>,
) -> Result<()> {
    let state = Arc::new(State {
        cancel: cancel::Token::default(),
        terminal: AtomicBool::new(false),
        failed: AtomicBool::new(false),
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
                            "early eject acknowledgement"
                        );
                        ack_send
                            .try_send(())
                            .context("eject already acknowledged")?;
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
    let preparation = (|| {
        state.cancel.check()?;
        ensure!(
            intent.allow_unmount,
            "explicit non-forced unmount consent is required"
        );
        factory(
            &intent.card,
            intent.large_target_acknowledged,
            intent.allow_unmount,
            &state.cancel,
        )
    })();
    let mut receipt = match preparation {
        Ok(lease) => native_eject::execute(lease, &state.cancel),
        Err(error) => Receipt {
            outcome: Outcome::Failed,
            card_may_be_incomplete: false,
            cleanup_completed: false,
            error: Some(format!("{error:#}")),
        },
    };
    if state.failed.load(Ordering::SeqCst) {
        receipt.outcome = Outcome::Failed;
        receipt.error = Some(format!(
            "eject controller protocol or connection failed; {}",
            receipt
                .error
                .as_deref()
                .unwrap_or("terminal operation completed")
        ));
    }
    state.terminal.store(true, Ordering::SeqCst);
    output.send(Event::Result { receipt })?;
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        ensure!(
            Instant::now() < until,
            "eject receipt acknowledgement expired"
        );
        ensure!(
            !state.failed.load(Ordering::SeqCst),
            "eject acknowledgement failed"
        );
        match ack_receive.recv_timeout(Duration::from_millis(50)) {
            Ok(()) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            Err(error) => return Err(error).context("eject receipt was not acknowledged"),
        }
    }
    output.await_controller_close()
}
