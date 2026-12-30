//! Native target admission and retained ownership. No elevation or IPC dispatch.
//! Only an authenticated, authorized helper operation may call preparation.
use crate::cancel::Token;
use crate::platform::{
    macos_claim::Claim,
    macos_claimed_io::{ClaimedIo, DataAccess},
    macos_media::{self, Choice},
    native_io::macos_binding,
    topology_source,
};
use anyhow::{Context, Result, ensure};
use std::{
    fs::OpenOptions,
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::OpenOptionsExt,
};

/// Not cloneable or deserializable. Data closes before arbitration teardown.
/// The selection remains an intent; this object owns the independently opened
/// capability. A failed preparation cannot return a writable review object.
pub struct Lease {
    data: ClaimedIo,
    choice: Choice,
    minimum: u64,
    large_ack: bool,
    cancel: Token,
}
impl Lease {
    pub fn prepare(
        choice: &Choice,
        minimum: u64,
        large_ack: bool,
        allow_unmount: bool,
        access: DataAccess,
        cancel: &Token,
    ) -> Result<Self> {
        cancel.check()?;
        choice.validate()?;
        ensure!(choice.capacity >= minimum, "selected card is too small");
        ensure!(
            choice.capacity <= crate::media_policy::LARGE_TARGET_BYTES || large_ack,
            "large-drive acknowledgement is required"
        );
        ensure!(
            allow_unmount,
            "explicit non-forced unmount consent is required"
        );
        // Privilege is necessary, never proof of caller identity or consent.
        ensure!(
            unsafe { libc::geteuid() } == 0,
            "native card preparation requires the helper"
        );
        Self::metadata(choice, minimum, large_ack, cancel, true)?;
        cancel.check()?;

        // Read-only preparation only. The name has been canonicalized and the
        // opened kernel object must match the fresh selected registry identity.
        let preparation = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(format!("/dev/r{}", choice.bsd_name))
            .context("open selected read-only preparation capability")?;
        let (_, identity) =
            macos_binding::identity(&preparation, choice.capacity, Some(&choice.bsd_name))?;
        ensure!(
            identity == choice.registry_id,
            "selected media changed before claim"
        );
        let claim = Claim::acquire(
            &preparation,
            choice.capacity,
            choice.registry_id,
            true,
            cancel.clone(),
        )?;
        drop(preparation); // Actor also closes its clone before claim readiness.

        // Refresh before the only data open. No stale admission boolean from
        // the desktop can replace these independently collected observations.
        if let Err(primary) = Self::metadata(choice, minimum, large_ack, cancel, true) {
            return match claim.release() {
                Ok(()) => Err(primary),
                Err(cleanup) => {
                    Err(primary
                        .context(format!("preparation claim release also failed: {cleanup}")))
                }
            };
        }
        let data = ClaimedIo::open_prepared(
            &choice.bsd_name,
            choice.capacity,
            choice.registry_id,
            access,
            claim,
        )?;
        let mut lease = Self {
            data,
            choice: choice.clone(),
            minimum,
            large_ack,
            cancel: cancel.clone(),
        };
        if let Err(primary) = lease.revalidate() {
            return match lease.release() {
                Ok(()) => Err(primary),
                Err(cleanup) => {
                    Err(primary.context(format!("prepared media release also failed: {cleanup}")))
                }
            };
        }
        Ok(lease)
    }
    fn metadata(
        choice: &Choice,
        minimum: u64,
        large_ack: bool,
        cancel: &Token,
        layout: bool,
    ) -> Result<()> {
        cancel.check()?;
        macos_media::describe(&choice.bsd_name)?.verify_facts(choice, minimum, large_ack)?;
        let protection = topology_source::macos_system_protection(cancel)?;
        if layout {
            protection.check_target_layout(&choice.bsd_name)?;
        } else {
            protection.check_target_backing(&choice.bsd_name)?;
        }
        cancel.check()
    }
    pub fn capacity(&self) -> u64 {
        self.choice.capacity
    }
    pub fn revalidate(&mut self) -> Result<()> {
        self.data.revalidate()?;
        // The held exclusive descriptor prevents new users of this target. Its
        // partition contents may intentionally change during installation, so
        // repeat identity/system checks without reclassifying new written data.
        Self::metadata(
            &self.choice,
            self.minimum,
            self.large_ack,
            &self.cancel,
            false,
        )?;
        self.data.revalidate()?;
        Ok(())
    }
    pub fn synchronize_incomplete(&mut self) -> Result<()> {
        // Cancellation stops data work but must not prevent cleanup flushing.
        self.data.synchronize_incomplete().map_err(Into::into)
    }
    pub fn release(self) -> Result<()> {
        self.data.release().map_err(Into::into)
    }
    /// Terminal operation on an admitted, non-forcibly unmounted target. A new
    /// helper request must prepare this lease independently of earlier writes.
    pub fn eject(mut self) -> Result<()> {
        if let Err(primary) = self.revalidate() {
            return match self.release() {
                Ok(()) => Err(primary),
                Err(cleanup) => {
                    Err(primary.context(format!("eject cleanup also failed: {cleanup}")))
                }
            };
        }
        self.data.eject().map_err(Into::into)
    }
}
impl Read for Lease {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.data.read(bytes)
    }
}
impl Write for Lease {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.data.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.data.flush()
    }
}
impl Seek for Lease {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.data.seek(position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn intent() -> Choice {
        Choice {
            bsd_name: "disk4294967295".into(),
            registry_id: 1,
            capacity: 32_000_000_000,
        }
    }
    fn rejected(
        choice: &Choice,
        minimum: u64,
        ack: bool,
        unmount: bool,
        cancel: &Token,
    ) -> anyhow::Error {
        Lease::prepare(choice, minimum, ack, unmount, DataAccess::ReadWrite, cancel)
            .err()
            .expect("invalid preflight reached native preparation")
    }
    #[test]
    fn cancellation_shape_capacity_and_consent_reject_before_native_collection() {
        let cancel = Token::default();
        cancel.request();
        assert!(crate::cancel::is_cancelled(&rejected(
            &intent(),
            8192,
            false,
            true,
            &cancel
        )));
        let mut choice = intent();
        choice.bsd_name = "not-a-device".into();
        assert!(
            rejected(&choice, 8192, false, true, &Token::default())
                .to_string()
                .contains("invalid whole-device")
        );
        let mut choice = intent();
        choice.capacity = 64 * 1024 * 1024;
        assert!(
            rejected(&choice, 8192, false, true, &Token::default())
                .to_string()
                .contains("capacity")
        );
        assert!(
            rejected(&intent(), u64::MAX, false, true, &Token::default())
                .to_string()
                .contains("too small")
        );
        let mut choice = intent();
        choice.capacity = 128 * 1024 * 1024 * 1024;
        assert!(
            rejected(&choice, 8192, false, true, &Token::default())
                .to_string()
                .contains("large-drive")
        );
        assert!(
            rejected(&intent(), 8192, false, false, &Token::default())
                .to_string()
                .contains("consent")
        );
    }
}
