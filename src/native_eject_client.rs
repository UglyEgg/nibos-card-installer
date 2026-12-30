//! Unprivileged terminal eject controller. A receipt alone cannot complete it:
//! close every channel alias and finish the same authenticated operation owner.
use crate::{
    cancel,
    native_client::{OperationOwner, SelectionIntent},
    native_eject_stream::{Command, Event, Intent},
    native_stream::Wire,
    native_transaction::{Outcome, Receipt},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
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
fn validate(receipt: Receipt) -> Result<()> {
    ensure!(
        !receipt.card_may_be_incomplete,
        "eject returned a write-operation receipt"
    );
    ensure!(
        receipt.cleanup_completed,
        "eject cleanup is unconfirmed: {}",
        receipt.error.as_deref().unwrap_or("no detail")
    );
    match receipt.outcome {
        Outcome::Complete => {
            ensure!(receipt.error.is_none(), "contradictory eject completion");
            Ok(())
        }
        Outcome::Cancelled => {
            ensure!(
                receipt.error.is_some(),
                "cancelled eject lacks an error detail"
            );
            Err(cancel::Cancelled.into())
        }
        Outcome::Failed => bail!(
            "native eject failed: {}",
            receipt.error.as_deref().unwrap_or("no detail")
        ),
    }
}
pub(crate) fn eject<C: SelectionIntent, O: OperationOwner>(
    intent: Intent<C>,
    cancel: &cancel::Token,
    mut owner: O,
) -> Result<()> {
    cancel.check()?;
    crate::media_policy::validate_card_capacity(intent.card.capacity())?;
    ensure!(
        intent.allow_unmount,
        "explicit non-forced unmount consent is required"
    );
    ensure!(
        intent.card.capacity() <= crate::media_policy::LARGE_TARGET_BYTES
            || intent.large_target_acknowledged,
        "large target confirmation is required"
    );
    let channel = owner.channel()?;
    let stop = Arc::new(AtomicBool::new(false));
    let (mut reader, mut writer) = Wire::new(channel).split(stop.clone())?;
    let (send, receive) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        let event: Event = reader.receive()?;
        send.try_send(event)
            .context("eject response consumer stopped")?;
        Ok(())
    });
    let responses = Responses {
        stop,
        worker: Some(worker),
    };
    let result = (|| {
        crate::native_eject_stream::begin(&mut writer, intent)?;
        let until = Instant::now() + Duration::from_secs(7200);
        let mut cancelled = false;
        loop {
            if cancel.is_requested() && !cancelled {
                writer.send(Command::Cancel {})?;
                cancelled = true;
            }
            ensure!(
                Instant::now() < until,
                "native eject completion deadline exceeded"
            );
            match receive.recv_timeout(Duration::from_millis(50)) {
                Ok(Event::Result { receipt }) => {
                    writer.send(Command::Acknowledge {})?;
                    return validate(receipt);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(error) => {
                    return Err(error).context("native eject terminal receipt unavailable");
                }
            }
        }
    })();
    drop(writer);
    drop(responses);
    let finished = owner
        .finish()
        .context("finish the owned native eject helper");
    match (result, finished) {
        (Ok(()), result) => result,
        (Err(primary), Ok(())) => Err(primary),
        (Err(primary), Err(cleanup)) => Err(cleanup.context(format!(
            "native eject failed: {primary:#}; owned helper finish also failed"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        native_eject::EjectLease,
        native_stream::{self, Channel, Opening, tests::Memory},
    };
    use serde::{Deserialize, Serialize};
    use std::{
        io::{self, Read, Seek, SeekFrom, Write},
        sync::Mutex,
    };
    #[derive(Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Card {
        capacity: u64,
        insertion: u64,
    }
    impl SelectionIntent for Card {
        fn capacity(&self) -> u64 {
            self.capacity
        }
    }
    fn intent() -> Intent<Card> {
        Intent {
            card: Card {
                capacity: 32_000_000_000,
                insertion: 42,
            },
            large_target_acknowledged: false,
            allow_unmount: true,
        }
    }

    // An uninhabited type makes an unintended data operation impossible.
    enum Never {}
    impl Read for Never {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            match *self {}
        }
    }
    impl Write for Never {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            match *self {}
        }
        fn flush(&mut self) -> io::Result<()> {
            match *self {}
        }
    }
    impl Seek for Never {
        fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
            match *self {}
        }
    }
    impl crate::native_transaction::CardLease for Never {
        fn capacity(&self) -> u64 {
            match *self {}
        }
        fn revalidate(&mut self) -> Result<()> {
            match *self {}
        }
        fn synchronize(&mut self) -> Result<()> {
            match *self {}
        }
        fn release(self) -> Result<()> {
            match self {}
        }
    }
    impl crate::native_backup::ReadLease for Never {
        fn capacity(&self) -> u64 {
            match *self {}
        }
        fn revalidate(&mut self) -> Result<()> {
            match *self {}
        }
        fn release(self) -> Result<()> {
            match self {}
        }
    }
    struct Lease {
        events: Arc<Mutex<Vec<&'static str>>>,
        fail: bool,
    }
    impl EjectLease for Lease {
        fn revalidate(&mut self) -> Result<()> {
            self.events.lock().unwrap().push("check");
            Ok(())
        }
        fn eject(self) -> Result<()> {
            self.events.lock().unwrap().push("eject-and-release");
            ensure!(!self.fail, "driver refused eject");
            Ok(())
        }
        fn release(self) -> Result<()> {
            self.events.lock().unwrap().push("release");
            Ok(())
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
            self.channel.take().context("channel already transferred")
        }
        fn finish(mut self) -> Result<()> {
            drop(self.channel.take());
            self.worker.take().unwrap().join().unwrap()?;
            self.finished.store(true, Ordering::SeqCst);
            ensure!(!self.fail_finish, "owned helper finish failed");
            Ok(())
        }
    }
    fn composition<T: Channel>(client: T, helper: T, scenario: &'static str) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let server_events = events.clone();
        let cancel = cancel::Token::default();
        let controller_cancel = cancel.clone();
        let worker = thread::spawn(move || {
            native_stream::serve_all_operations_using(
                helper,
                |_: &Card, _, _, _, _| -> Result<Never> { panic!("eject invoked write admission") },
                |_, _, _, _| -> Result<Never> { panic!("eject invoked backup admission") },
                move |card, large, unmount, token| {
                    assert_eq!(
                        (card.capacity, card.insertion, large, unmount),
                        (32_000_000_000, 42, false, true)
                    );
                    ensure!(scenario != "factory", "target unexpectedly busy");
                    if scenario == "cancel" {
                        controller_cancel.request();
                        let until = Instant::now() + Duration::from_secs(2);
                        while !token.is_requested() {
                            ensure!(
                                Instant::now() < until,
                                "controller failed to propagate cancellation"
                            );
                            thread::sleep(Duration::from_millis(1));
                        }
                    }
                    Ok(Lease {
                        events: server_events,
                        fail: scenario == "driver",
                    })
                },
                |_, _, _, _| panic!("eject invoked image preparation"),
            )
        });
        let finished = Arc::new(AtomicBool::new(false));
        let owner = Owner {
            channel: Some(client),
            worker: Some(worker),
            finished: finished.clone(),
            fail_finish: scenario == "finish",
        };
        let result = eject(intent(), &cancel, owner);
        assert_eq!(result.is_ok(), scenario == "success");
        assert!(
            finished.load(Ordering::SeqCst),
            "did not close aliases/ACK/finish the same owner"
        );
        let expected = match scenario {
            "factory" => vec![],
            "cancel" => vec!["release"],
            _ => vec!["check", "eject-and-release"],
        };
        assert_eq!(*events.lock().unwrap(), expected);
        if scenario == "cancel" {
            assert!(cancel::is_cancelled(&result.unwrap_err()));
        }
    }
    #[test]
    fn actual_dispatcher_controller_and_owner_cover_success_cancel_busy_driver_and_finish() {
        for scenario in ["success", "cancel", "factory", "driver", "finish"] {
            let (client, helper) = Memory::pair();
            composition(client, helper, scenario);
        }
    }
    #[cfg(unix)]
    #[test]
    fn real_anonymous_stream_requires_ack_eof_and_the_same_owner_completion() {
        use crate::native_unix::AnonymousStream;
        use std::os::unix::net::UnixStream;
        for scenario in ["success", "cancel", "driver"] {
            let (a, b) = UnixStream::pair().unwrap();
            let client =
                AnonymousStream::from_operation_stream(a, Arc::new(AtomicBool::new(false)))
                    .unwrap();
            let helper =
                AnonymousStream::from_operation_stream(b, Arc::new(AtomicBool::new(false)))
                    .unwrap();
            composition(client, helper, scenario);
        }
    }
    #[test]
    fn contradictory_receipts_cannot_authorize_removal() {
        for (outcome, incomplete, cleanup, error) in [
            (Outcome::Complete, true, true, None),
            (Outcome::Complete, false, false, None),
            (Outcome::Complete, false, true, Some("failure")),
            (Outcome::Cancelled, false, true, None),
            (Outcome::Failed, false, true, None),
        ] {
            assert!(
                validate(Receipt {
                    outcome,
                    card_may_be_incomplete: incomplete,
                    cleanup_completed: cleanup,
                    error: error.map(str::to_owned)
                })
                .is_err()
            );
        }
    }
    #[test]
    fn destructive_commands_and_unknown_fields_are_not_eject_controls() {
        for raw in [
            r#"{"kind":"chunk","bytes":[1]}"#,
            r#"{"kind":"confirm","confirmation":"ERASE"}"#,
            r#"{"kind":"cancel","extra":true}"#,
        ] {
            assert!(serde_json::from_str::<Command>(raw).is_err());
        }
        assert!(serde_json::from_str::<Opening<Card>>(r#"{"kind":"eject","intent":{"card":{"capacity":32000000000,"insertion":42},"allow_unmount":true,"large_target_acknowledged":false,"image":"anything"}}"#).is_err());
    }
    #[test]
    fn helper_rejects_missing_consent_without_invoking_any_media_factory() {
        let (client, helper) = Memory::pair();
        let worker = thread::spawn(move || {
            native_stream::serve_all_operations_using(
                helper,
                |_: &Card, _, _, _, _| -> Result<Never> { panic!("write factory reached") },
                |_, _, _, _| -> Result<Never> { panic!("backup factory reached") },
                |_, _, _, _| -> Result<std::convert::Infallible> {
                    panic!("eject factory reached without consent")
                },
                |_, _, _, _| panic!("image parser reached"),
            )
        });
        let stop = Arc::new(AtomicBool::new(false));
        let (mut reader, mut writer) = Wire::new(client).split(stop).unwrap();
        let mut request = intent();
        request.allow_unmount = false;
        crate::native_eject_stream::begin(&mut writer, request).unwrap();
        let Event::Result { receipt } = reader.receive().unwrap();
        assert_eq!(receipt.outcome, Outcome::Failed);
        assert!(receipt.error.unwrap().contains("unmount consent"));
        writer.send(Command::Acknowledge {}).unwrap();
        drop(writer);
        drop(reader);
        worker.join().unwrap().unwrap();
    }
    #[test]
    fn compatibility_dispatcher_rejects_eject_without_falling_through_to_write_or_backup() {
        let (client, helper) = Memory::pair();
        let worker = thread::spawn(move || {
            native_stream::serve_operations(
                helper,
                |_: &Card, _, _, _, _| -> Result<Never> { panic!("write factory reached") },
                |_, _, _, _| -> Result<Never> { panic!("backup factory reached") },
            )
        });
        let (mut reader, mut writer) = Wire::new(client)
            .split(Arc::new(AtomicBool::new(false)))
            .unwrap();
        crate::native_eject_stream::begin(&mut writer, intent()).unwrap();
        let Event::Result { receipt } = reader.receive().unwrap();
        assert_eq!(receipt.outcome, Outcome::Failed);
        assert!(!receipt.cleanup_completed);
        assert!(receipt.error.unwrap().contains("not supported"));
        writer.send(Command::Acknowledge {}).unwrap();
        drop(writer);
        drop(reader);
        worker.join().unwrap().unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn terminal_receipt_requires_ack_and_rejects_trailing_control_bytes() {
        use crate::native_unix::AnonymousStream;
        use std::os::unix::net::UnixStream;
        for trailing in [false, true] {
            let (a, b) = UnixStream::pair().unwrap();
            let client =
                AnonymousStream::from_operation_stream(a, Arc::new(AtomicBool::new(false)))
                    .unwrap();
            let helper =
                AnonymousStream::from_operation_stream(b, Arc::new(AtomicBool::new(false)))
                    .unwrap();
            let worker = thread::spawn(move || {
                native_stream::serve_operations(
                    helper,
                    |_: &Card, _, _, _, _| -> Result<Never> { panic!("write factory reached") },
                    |_, _, _, _| -> Result<Never> { panic!("backup factory reached") },
                )
            });
            let (mut reader, mut writer) = Wire::new(client)
                .split(Arc::new(AtomicBool::new(false)))
                .unwrap();
            crate::native_eject_stream::begin(&mut writer, intent()).unwrap();
            let Event::Result { .. } = reader.receive().unwrap();
            if trailing {
                writer.send(Command::Acknowledge {}).unwrap();
                writer.send(Command::Cancel {}).unwrap();
            }
            drop(writer);
            drop(reader);
            assert!(
                worker.join().unwrap().is_err(),
                "missing ACK/trailing bytes accepted"
            );
        }
    }
}
