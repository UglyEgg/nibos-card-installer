//! The operation transport and native card factory. The caller supplies only an
//! intent; the retained device is established by fresh OS checks in the helper.
use super::{
    windows_control::Endpoint,
    windows_media::{Choice, Lease},
};
use crate::{
    native_install::PreparedInstall,
    native_stream::{self, Channel},
};
use anyhow::{Context, Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::sync::{Arc, atomic::AtomicBool};

impl Channel for Endpoint {
    fn send<T: Serialize>(&mut self, message: &T) -> Result<()> {
        Endpoint::send(self, message)
    }
    fn receive<T: DeserializeOwned>(&mut self) -> Result<T> {
        Endpoint::receive(self)
    }
    fn reader(&self, stop: Arc<AtomicBool>) -> Result<Self> {
        self.operation_reader(stop)
    }
    fn await_controller_close(&self) -> Result<()> {
        self.await_controller_close()
    }
}

pub fn serve(nonce: &str, controller_pid: u32, controller_created: u64) -> Result<()> {
    ensure!(
        super::windows_helper_entry::is_elevated()?,
        "native installation requires the elevated helper"
    );
    let channel = Endpoint::connect_operation(nonce, controller_pid, controller_created)?;
    native_stream::serve_using(
        channel,
        |choice: &Choice, minimum, large_ack, unmount, cancel| {
            Lease::prepare(choice, minimum, large_ack, unmount, cancel)
        },
        |source, input, cancel, progress| {
            PreparedInstall::receive_using(source, input, cancel, progress, || {
                private_snapshot(source.compressed_bytes)
            })
        },
    )
}

fn private_snapshot(bytes: u64) -> Result<std::fs::File> {
    use std::os::windows::io::BorrowedHandle;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // Do not inherit TEMP/TMP into elevated staging. The same protected helper
    // directory validated by the launcher supplies this anonymous source file.
    let mut installed = super::windows_helper_trust::InstalledHelper::open()?;
    installed.verify_process_image(unsafe { BorrowedHandle::borrow_raw(GetCurrentProcess()) })?;
    let parent = installed
        .checked_path()?
        .parent()
        .context("helper directory is missing")?
        .to_owned();
    ensure!(
        crate::platform::available_space(&parent)?
            >= bytes
                .checked_add(1024 * 1024 * 1024)
                .context("source space overflow")?,
        "insufficient free space for the private source snapshot"
    );
    let file =
        tempfile::tempfile_in(&parent).context("create protected private source snapshot")?;
    installed.revalidate()?;
    Ok(file)
}

/// The isolated helper owns operation dispatch; desktop/bootstrap entry points
/// do not accept a source or target on their command line.
pub fn run() -> std::io::Result<()> {
    use super::windows_helper_entry::{self, Mode};
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match windows_helper_entry::mode(&args)? {
        Mode::Version => {
            windows_helper_entry::version(cfg!(target_feature = "crt-static"));
            Ok(())
        }
        Mode::Install(nonce, pid, created) => {
            windows_helper_entry::require_elevated_build()?;
            serve(&nonce, pid, created).map_err(|e| std::io::Error::other(format!("{e:#}")))
        }
        _ => windows_helper_entry::run(),
    }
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
/// Runs on an operation worker after the UI's explicit erase confirmation.
/// A helper review is confirmed only when every source field and the held
/// capacity still match that approved intent. No changed review is auto-accepted.
pub fn install(
    image: &crate::image::CheckedImage,
    card: Choice,
    settings: Option<crate::provision::Settings>,
    large_target_acknowledged: bool,
    allow_unmount: bool,
    cancel: Arc<AtomicBool>,
    mut progress: impl FnMut(&str, u64, u64),
) -> Result<crate::native_transaction::Receipt> {
    use crate::{
        native_stream::{Command, Event, Intent, Source, Wire},
        native_transaction::Outcome,
    };
    use std::{
        io::Read,
        sync::{atomic::Ordering, mpsc},
        time::{Duration, Instant},
    };
    super::ensure_unprivileged_gui()?;
    crate::cancel::Check::check(cancel.as_ref())?;
    if let Some(settings) = &settings {
        settings.render()?;
    }
    ensure!(
        card.capacity >= image.data_start + 1024 * 1024,
        "card is too small"
    );
    ensure!(
        card.capacity <= crate::media_policy::LARGE_TARGET_BYTES || large_target_acknowledged,
        "large card confirmation is required"
    );
    let mut source = crate::platform::open_regular(&image.path)?;
    let length = source.metadata()?.len();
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
    let mut owner = super::windows_launcher::installation(&crate::cancel::Token::default())?;
    let channel = owner.channel()?;
    let stop = Arc::new(AtomicBool::new(false));
    let mut reader = Wire::new(channel.operation_reader(stop.clone())?);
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
        let capacity = card.capacity;
        writer.send(Command::Begin {
            intent: Intent {
                source: Source {
                    name,
                    compressed_sha256: image.compressed_sha256.clone(),
                    compressed_bytes: length,
                },
                card,
                large_target_acknowledged,
                allow_unmount,
                settings,
            },
        })?;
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
            writer.send(Command::<Choice>::Chunk {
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
                writer.send(Command::<Choice>::End {})?;
            } else {
                writer.send(Command::<Choice>::Cancel {})?;
                cancel_sent = true;
            }
        }
        let mut reviewed = false;
        loop {
            if cancel.load(Ordering::SeqCst) && !cancel_sent && !terminal.load(Ordering::SeqCst) {
                writer.send(Command::<Choice>::Cancel {})?;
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
                        writer.send(Command::<Choice>::Cancel {})?;
                        cancel_sent = true;
                    } else {
                        writer.send(Command::<Choice>::Confirm {
                            confirmation: review.confirmation,
                        })?;
                    }
                }
                Event::Result { receipt } => {
                    ensure!(
                        receipt.outcome != Outcome::Complete || reviewed,
                        "helper claimed completion without an approved review"
                    );
                    writer.send(Command::<Choice>::Acknowledge {})?;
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
