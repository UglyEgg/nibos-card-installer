//! One terminal eject on an independently admitted, unmounted native lease.
//! No discovery, path opener, writable I/O, authorization or transport lives here.
use crate::{
    cancel,
    native_transaction::{Outcome, Receipt},
};
use anyhow::Result;

/// The producer owns stable insertion identity and native volume claims. A fresh
/// read-only lease suffices: writing and its synchronization completed in the
/// earlier operation. Eject consumes the capability even when the driver fails.
pub trait EjectLease {
    fn revalidate(&mut self) -> Result<()>;
    fn eject(self) -> Result<()>;
    fn release(self) -> Result<()>;
}
// The compatibility dispatcher cannot manufacture an eject capability.
impl EjectLease for std::convert::Infallible {
    fn revalidate(&mut self) -> Result<()> {
        match *self {}
    }
    fn eject(self) -> Result<()> {
        match self {}
    }
    fn release(self) -> Result<()> {
        match self {}
    }
}

/// Cancellation wins until the terminal control is committed. Once committed,
/// wait for the driver and cleanup; a late cancellation cannot fabricate either
/// success or cancellation. This never writes card contents.
pub fn execute<L: EjectLease>(mut lease: L, cancel: &cancel::Token) -> Receipt {
    let preparation = (|| {
        cancel.check()?;
        lease.revalidate()?;
        cancel.commit()
    })();
    if let Err(primary) = preparation {
        let cleanup = lease.release();
        let cleanup_completed = cleanup.is_ok();
        let outcome = if cleanup_completed && cancel::is_cancelled(&primary) {
            Outcome::Cancelled
        } else {
            Outcome::Failed
        };
        let error = match cleanup {
            Ok(()) => format!("{primary:#}"),
            Err(cleanup) => {
                format!("{primary:#}; eject preparation cleanup also failed: {cleanup:#}")
            }
        };
        return Receipt {
            outcome,
            card_may_be_incomplete: false,
            cleanup_completed,
            error: Some(error),
        };
    }
    let result = lease.eject();
    Receipt {
        outcome: if result.is_ok() {
            Outcome::Complete
        } else {
            Outcome::Failed
        },
        card_may_be_incomplete: false,
        // The native API combines driver and cleanup errors. An error cannot
        // prove all teardown succeeded, so report uncertainty conservatively.
        cleanup_completed: result.is_ok(),
        error: result.err().map(|error| format!("{error:#}")),
    }
}

#[cfg(target_os = "macos")]
impl EjectLease for crate::platform::macos_lease::Lease {
    fn revalidate(&mut self) -> Result<()> {
        self.revalidate()
    }
    fn eject(self) -> Result<()> {
        self.eject()
    }
    fn release(self) -> Result<()> {
        self.release()
    }
}
#[cfg(windows)]
impl EjectLease for crate::platform::windows_media::Lease {
    fn revalidate(&mut self) -> Result<()> {
        self.revalidate()
    }
    fn eject(self) -> Result<()> {
        self.eject()
    }
    fn release(self) -> Result<()> {
        self.release()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    struct Lease {
        events: Rc<RefCell<Vec<&'static str>>>,
        cancel: cancel::Token,
        cancel_on_check: bool,
        fail_check: bool,
        fail_eject: bool,
        fail_release: bool,
    }
    impl EjectLease for Lease {
        fn revalidate(&mut self) -> Result<()> {
            self.events.borrow_mut().push("check");
            if self.cancel_on_check {
                self.cancel.request();
            }
            anyhow::ensure!(!self.fail_check, "insertion identity changed");
            Ok(())
        }
        fn eject(self) -> Result<()> {
            self.events.borrow_mut().push("eject");
            assert!(!self.cancel.request(), "late cancellation won after commit");
            anyhow::ensure!(!self.fail_eject, "driver refused eject");
            Ok(())
        }
        fn release(self) -> Result<()> {
            self.events.borrow_mut().push("release");
            anyhow::ensure!(!self.fail_release, "release failed");
            Ok(())
        }
    }
    fn fixture() -> (Lease, Rc<RefCell<Vec<&'static str>>>) {
        let events = Rc::new(RefCell::new(Vec::new()));
        (
            Lease {
                events: events.clone(),
                cancel: cancel::Token::default(),
                cancel_on_check: false,
                fail_check: false,
                fail_eject: false,
                fail_release: false,
            },
            events,
        )
    }
    #[test]
    fn cancellation_before_and_during_validation_releases_without_ejecting() {
        for during in [false, true] {
            let (mut lease, events) = fixture();
            lease.cancel_on_check = during;
            if !during {
                lease.cancel.request();
            }
            let cancel = lease.cancel.clone();
            let receipt = execute(lease, &cancel);
            assert_eq!(receipt.outcome, Outcome::Cancelled);
            assert!(receipt.cleanup_completed);
            assert!(!receipt.card_may_be_incomplete);
            assert_eq!(
                *events.borrow(),
                if during {
                    vec!["check", "release"]
                } else {
                    vec!["release"]
                }
            );
        }
    }
    #[test]
    fn changed_identity_and_cleanup_failures_never_reach_terminal_control() {
        for release_failure in [false, true] {
            let (mut lease, events) = fixture();
            lease.fail_check = true;
            lease.fail_release = release_failure;
            let cancel = lease.cancel.clone();
            let receipt = execute(lease, &cancel);
            assert_eq!(receipt.outcome, Outcome::Failed);
            assert_eq!(receipt.cleanup_completed, !release_failure);
            assert_eq!(*events.borrow(), vec!["check", "release"]);
            let error = receipt.error.unwrap();
            assert!(error.contains("insertion identity changed"));
            assert_eq!(error.contains("release failed"), release_failure);
        }
    }
    #[test]
    fn terminal_driver_result_wins_over_late_cancel_and_is_not_retried() {
        for fail in [false, true] {
            let (mut lease, events) = fixture();
            lease.fail_eject = fail;
            let cancel = lease.cancel.clone();
            let receipt = execute(lease, &cancel);
            assert_eq!(
                receipt.outcome,
                if fail {
                    Outcome::Failed
                } else {
                    Outcome::Complete
                }
            );
            assert_eq!(receipt.cleanup_completed, !fail);
            assert_eq!(receipt.error.is_some(), fail);
            assert!(!receipt.card_may_be_incomplete);
            assert_eq!(*events.borrow(), vec!["check", "eject"]);
        }
    }
    #[test]
    fn cleanup_failure_cannot_be_labelled_clean_cancellation() {
        let (mut lease, events) = fixture();
        lease.cancel.request();
        lease.fail_release = true;
        let cancel = lease.cancel.clone();
        let receipt = execute(lease, &cancel);
        assert_eq!(receipt.outcome, Outcome::Failed);
        assert!(!receipt.cleanup_completed);
        let error = receipt.error.unwrap();
        assert!(error.contains("operation cancelled") && error.contains("release failed"));
        assert_eq!(*events.borrow(), vec!["release"]);
    }
}
