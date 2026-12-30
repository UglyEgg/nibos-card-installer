//! One retained source and OS card lease, from review through verified cleanup.
//! This is not an authorization boundary: the transport must authenticate its
//! caller, and the OS adapter must establish exclusive ownership before `prepare`.
use crate::{
    native_install::{ImageReview, PreparedInstall},
    provision, write,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read, Seek, SeekFrom, Write},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub trait CardLease: Read + Write + Seek {
    fn capacity(&self) -> u64;
    fn revalidate(&mut self) -> Result<()>;
    fn synchronize(&mut self) -> Result<()>;
    /// Must close the raw handle and release every volume claim, even on error.
    fn release(self) -> Result<()>;
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub protocol: u32,
    pub confirmation: String,
    pub image: ImageReview,
    pub capacity: u64,
    pub expires_after_seconds: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Complete,
    Cancelled,
    Failed,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub outcome: Outcome,
    pub card_may_be_incomplete: bool,
    pub cleanup_completed: bool,
    pub error: Option<String>,
}

/// Neither the lease nor the source can be substituted through a returned review.
/// Dropping an unconfirmed review closes the lease without writing anything.
pub struct Ready<D: CardLease> {
    source: Option<PreparedInstall>,
    lease: Option<D>,
    settings: Option<provision::Settings>,
    review: Review,
    expires: Instant,
}
impl<D: CardLease> Drop for Ready<D> {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() {
            let _ = lease.release();
        }
    }
}
impl<D: CardLease> Ready<D> {
    pub fn prepare(
        source: PreparedInstall,
        mut lease: D,
        settings: Option<provision::Settings>,
    ) -> Result<Self> {
        // Construct the guard first so every preparation failure explicitly releases.
        let mut result = Self {
            review: Review {
                protocol: 2,
                confirmation: String::new(),
                image: source.review(),
                capacity: lease.capacity(),
                expires_after_seconds: 120,
            },
            expires: Instant::now() + Duration::from_secs(120),
            source: Some(source),
            lease: None,
            settings,
        };
        let valid = lease.revalidate();
        result.lease = Some(lease);
        valid?;
        ensure!(
            result.review.capacity >= result.review.image.minimum_capacity,
            "card is too small"
        );
        if let Some(settings) = &result.settings {
            settings.render()?;
        }
        result.review.confirmation = crate::platform::native_session::fresh_nonce()?;
        Ok(result)
    }
    pub fn review(&self) -> Review {
        self.review.clone()
    }
    pub fn cancel(mut self) -> Receipt {
        self.finish(Err(crate::cancel::Cancelled.into()), false, true)
    }

    /// Single-use confirmation, bound to this held claim and independently checked
    /// source. Complete progress is suppressed until release succeeds.
    pub fn execute(
        mut self,
        confirmation: &str,
        cancel: &AtomicBool,
        mut progress: impl FnMut(write::Progress),
    ) -> Receipt {
        let mut touched = false;
        let result = (|| -> Result<()> {
            ensure!(
                confirmation == self.review.confirmation,
                "review confirmation does not match this transaction"
            );
            ensure!(
                Instant::now() < self.expires,
                "review expired; prepare and review the card again"
            );
            crate::cancel::Check::check(cancel)?;
            let lease = self.lease.as_mut().context("card lease released")?;
            lease.revalidate()?;
            ensure!(
                lease.capacity() == self.review.capacity,
                "held card capacity changed"
            );
            let mut device = Tracked {
                inner: lease,
                touched: &mut touched,
            };
            self.source
                .take()
                .context("source already consumed")?
                .write_to(
                    &mut device,
                    self.review.capacity,
                    self.settings.as_ref(),
                    cancel,
                    |p| {
                        if p.phase != write::Phase::Complete {
                            progress(p);
                        }
                    },
                    |d| d.inner.synchronize(),
                )?;
            device.inner.revalidate()?;
            crate::cancel::Check::check(cancel)?;
            Ok(())
        })();
        let cancelled = cancel.load(Ordering::SeqCst)
            || result
                .as_ref()
                .err()
                .is_some_and(crate::cancel::is_cancelled);
        self.finish(result, touched, cancelled)
    }
    fn finish(&mut self, result: Result<()>, touched: bool, cancelled: bool) -> Receipt {
        let mut errors = Vec::new();
        let written = result.is_ok();
        if let Err(error) = result {
            errors.push(format!("{error:#}"));
        }
        let mut cleanup_completed = true;
        if let Some(mut lease) = self.lease.take() {
            if !written
                && touched
                && let Err(error) = lease.synchronize()
            {
                cleanup_completed = false;
                errors.push(format!("incomplete-card flush failed: {error:#}"));
            }
            if let Err(error) = lease.release() {
                cleanup_completed = false;
                errors.push(format!("card release failed: {error:#}"));
            }
        } else {
            cleanup_completed = false;
            errors.push("card lease was already released".into());
        }
        let outcome = if written && cleanup_completed {
            Outcome::Complete
        } else if cancelled && cleanup_completed {
            Outcome::Cancelled
        } else {
            Outcome::Failed
        };
        Receipt {
            outcome,
            card_may_be_incomplete: touched && outcome != Outcome::Complete,
            cleanup_completed,
            error: (!errors.is_empty()).then(|| errors.join("; ")),
        }
    }
}
struct Tracked<'a, D> {
    inner: &'a mut D,
    touched: &'a mut bool,
}
impl<D: Read> Read for Tracked<'_, D> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.inner.read(b)
    }
}
impl<D: Seek> Seek for Tracked<'_, D> {
    fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
        self.inner.seek(p)
    }
}
impl<D: Write> Write for Tracked<'_, D> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if !b.is_empty() {
            *self.touched = true;
        }
        self.inner.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(windows)]
impl CardLease for crate::platform::windows_media::Lease {
    fn capacity(&self) -> u64 {
        self.capacity()
    }
    fn revalidate(&mut self) -> Result<()> {
        self.revalidate()
    }
    fn synchronize(&mut self) -> Result<()> {
        self.synchronize_incomplete()
    }
    fn release(self) -> Result<()> {
        self.release()
    }
}

#[cfg(target_os = "macos")]
impl CardLease for crate::platform::macos_lease::Lease {
    fn capacity(&self) -> u64 {
        self.capacity()
    }
    fn revalidate(&mut self) -> Result<()> {
        self.revalidate()
    }
    fn synchronize(&mut self) -> Result<()> {
        self.synchronize_incomplete()
    }
    fn release(self) -> Result<()> {
        self.release()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Cursor,
        sync::{Arc, Mutex},
    };
    #[derive(Default)]
    struct State {
        writes: usize,
        released: bool,
        syncs: usize,
        fail_release: bool,
        fail_sync: bool,
        changed: bool,
        fail_write: bool,
        corrupt: bool,
    }
    struct Device {
        bytes: Cursor<Vec<u8>>,
        state: Arc<Mutex<State>>,
    }
    impl Read for Device {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            let n = self.bytes.read(b)?;
            if n > 0 && self.state.lock().unwrap().corrupt {
                b[0] ^= 1;
            }
            Ok(n)
        }
    }
    impl Seek for Device {
        fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
            self.bytes.seek(p)
        }
    }
    impl Write for Device {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            let mut s = self.state.lock().unwrap();
            s.writes += 1;
            if s.fail_write {
                return Err(io::Error::other("injected write failure"));
            }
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
            ensure!(!self.state.lock().unwrap().changed, "identity changed");
            Ok(())
        }
        fn synchronize(&mut self) -> Result<()> {
            let mut s = self.state.lock().unwrap();
            s.syncs += 1;
            ensure!(!s.fail_sync, "injected flush failure");
            Ok(())
        }
        fn release(self) -> Result<()> {
            let mut s = self.state.lock().unwrap();
            s.released = true;
            ensure!(!s.fail_release, "injected release failure");
            Ok(())
        }
    }
    fn ready() -> (Ready<Device>, Arc<Mutex<State>>) {
        let (_dir, source, _) = crate::native_install::tests::source();
        let state = Arc::new(Mutex::new(State::default()));
        let device = Device {
            bytes: Cursor::new(vec![0; 3 * 1024 * 1024]),
            state: state.clone(),
        };
        (Ready::prepare(source, device, None).unwrap(), state)
    }
    #[test]
    fn completion_requires_readback_and_release_and_is_not_a_progress_event() {
        let (ready, state) = ready();
        let nonce = ready.review().confirmation;
        let receipt = ready.execute(&nonce, &AtomicBool::new(false), |p| {
            assert_ne!(p.phase, write::Phase::Complete)
        });
        assert_eq!(receipt.outcome, Outcome::Complete);
        assert!(receipt.cleanup_completed);
        assert!(!receipt.card_may_be_incomplete);
        let s = state.lock().unwrap();
        assert!(s.released);
        assert!(s.writes > 0);
        assert!(s.syncs > 0);
    }
    #[test]
    fn stale_foreign_cancelled_and_changed_claims_never_write() {
        for case in 0..4 {
            let (mut ready, state) = ready();
            let nonce = ready.review().confirmation;
            let cancel = AtomicBool::new(case == 2);
            if case == 1 {
                ready.expires = Instant::now() - Duration::from_secs(1);
            }
            if case == 3 {
                state.lock().unwrap().changed = true;
            }
            let receipt =
                ready.execute(if case == 0 { "foreign" } else { &nonce }, &cancel, |_| {});
            assert_ne!(receipt.outcome, Outcome::Complete);
            assert!(!receipt.card_may_be_incomplete);
            assert!(receipt.cleanup_completed);
            let s = state.lock().unwrap();
            assert_eq!(s.writes, 0);
            assert!(s.released);
        }
    }
    #[test]
    fn flush_corruption_write_and_release_failures_cannot_look_complete() {
        for case in 0..4 {
            let (ready, state) = ready();
            let nonce = ready.review().confirmation;
            {
                let mut s = state.lock().unwrap();
                match case {
                    0 => s.fail_sync = true,
                    1 => s.corrupt = true,
                    2 => s.fail_write = true,
                    _ => s.fail_release = true,
                }
            }
            let receipt = ready.execute(&nonce, &AtomicBool::new(false), |_| {});
            assert_eq!(receipt.outcome, Outcome::Failed);
            assert!(receipt.card_may_be_incomplete);
            assert!(receipt.error.is_some());
            assert!(state.lock().unwrap().released);
            assert_eq!(receipt.cleanup_completed, matches!(case, 1 | 2));
        }
    }
    #[test]
    fn cancel_after_first_write_flushes_and_releases_before_receipt() {
        let (ready, state) = ready();
        let nonce = ready.review().confirmation;
        let cancel = AtomicBool::new(false);
        let receipt = ready.execute(&nonce, &cancel, |_| {
            if state.lock().unwrap().writes > 0 {
                cancel.store(true, Ordering::SeqCst);
            }
        });
        assert_eq!(receipt.outcome, Outcome::Cancelled);
        assert!(receipt.card_may_be_incomplete);
        assert!(receipt.cleanup_completed);
        let s = state.lock().unwrap();
        assert!(s.released);
        assert!(s.syncs > 0);
    }
    #[test]
    fn abandoning_or_cancelling_review_releases_without_writing() {
        let (ready, state) = ready();
        drop(ready);
        assert!(state.lock().unwrap().released);
        assert_eq!(state.lock().unwrap().writes, 0);
        let (ready, state) = self::ready();
        let receipt = ready.cancel();
        assert_eq!(receipt.outcome, Outcome::Cancelled);
        assert!(!receipt.card_may_be_incomplete);
        assert!(state.lock().unwrap().released);
    }
}
