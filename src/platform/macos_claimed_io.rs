//! Claim and data-descriptor lifetime composition. Admission remains the caller's
//! responsibility: this module does not discover, open or authorize a target.
use super::{
    macos_claim::Claim,
    native_io::NativeFile,
    sector_io::{Geometry, SectorIo},
};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    sync::{Arc, atomic::AtomicBool},
};

/// The same opened capability stays claimed through I/O, flush and cleanup.
/// The producer must independently establish system backing and eligibility.
/// Construction requires consent to non-forced whole-disk unmount. This is not
/// a complete media lease: remount prevention and admission remain separate gates.
pub struct ClaimedIo {
    // Rust drops fields in declaration order: data closes before claim teardown.
    io: Option<SectorIo<NativeFile>>,
    claim: Option<Claim>,
}
impl ClaimedIo {
    pub fn from_admitted(
        file: File,
        capacity: u64,
        selected_registry_id: u64,
        cancel: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        let claim = Claim::acquire(&file, capacity, selected_registry_id, true, cancel)?;
        // The declaration order also closes data before the local claim on
        // construction errors. The adapter checks this exact selected identity.
        let native = NativeFile::from_selected(file, capacity, selected_registry_id)?;
        let io = SectorIo::new(native)?;
        claim.check()?;
        Ok(Self {
            io: Some(io),
            claim: Some(claim),
        })
    }
    fn guarded<T>(
        &mut self,
        operation: impl FnOnce(&mut SectorIo<NativeFile>) -> io::Result<T>,
    ) -> io::Result<T> {
        self.claim
            .as_ref()
            .ok_or_else(|| io::Error::other("claim released"))?
            .check()?;
        let result = operation(
            self.io
                .as_mut()
                .ok_or_else(|| io::Error::other("data handle released"))?,
        )?;
        self.claim
            .as_ref()
            .ok_or_else(|| io::Error::other("claim released"))?
            .check()?;
        Ok(result)
    }
    pub fn geometry(&self) -> Geometry {
        // release consumes self; no live caller can observe a missing adapter.
        self.io.as_ref().expect("live claimed adapter").geometry()
    }
    /// Attempts flush after a data failure without restoring SectorIo validity.
    /// A missing claim rejects even cleanup I/O; it is never silently bypassed.
    pub fn synchronize_incomplete(&mut self) -> io::Result<()> {
        self.guarded(|io| io.synchronize_incomplete())
    }
    /// Call flush/synchronize_incomplete first. Close the data descriptor before
    /// joining arbitration teardown; no detached claim reference can escape.
    pub fn release(mut self) -> io::Result<()> {
        drop(self.io.take());
        self.claim
            .take()
            .ok_or_else(|| io::Error::other("claim released"))?
            .release()
    }
}
impl Read for ClaimedIo {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.guarded(|io| io.read(bytes))
    }
}
impl Write for ClaimedIo {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.guarded(|io| io.write(bytes))
    }
    fn flush(&mut self) -> io::Result<()> {
        self.guarded(|io| io.flush())
    }
}
impl Seek for ClaimedIo {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.guarded(|io| io.seek(position))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn precancelled_constructor_rejects_without_data_io() {
        let file = tempfile::tempfile().unwrap();
        assert_eq!(
            ClaimedIo::from_admitted(file, 8192, 1, Arc::new(AtomicBool::new(true)))
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::Interrupted
        );
    }

    #[test]
    #[ignore = "requires the owned 64 MiB virtual-disk stdin capability on a hosted Mac"]
    fn owned_claimed_io_retains_guard_and_rejects_missing_guard() -> io::Result<()> {
        use std::os::fd::AsFd;
        assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
        assert_eq!(
            std::env::var("RUNNER_ENVIRONMENT").as_deref(),
            Ok("github-hosted")
        );
        let file = File::from(io::stdin().as_fd().try_clone_to_owned()?);
        let size = 64 * 1024 * 1024;
        let (_, identity) = super::super::native_io::macos_binding::identity(&file, size, None)?;
        let wrong = if identity == u64::MAX {
            1
        } else {
            identity + 1
        };
        assert!(NativeFile::from_selected(file.try_clone()?, size, wrong).is_err());
        let cancel = Arc::new(AtomicBool::new(false));
        let mut owned =
            ClaimedIo::from_admitted(file.try_clone()?, size, identity, cancel.clone())?;
        cancel.store(true, Ordering::SeqCst);
        let mut before = [0; 512];
        owned.read_exact(&mut before)?;
        owned.flush()?; // Data cancellation must retain ownership for cleanup.
        let contender = Claim::acquire(
            &file,
            size,
            identity,
            false,
            Arc::new(AtomicBool::new(false)),
        )
        .err()
        .expect("wrapper released its claim after data cancellation");
        assert_eq!(contender.kind(), io::ErrorKind::WouldBlock, "{contender}");
        owned.release()?;
        let mut owned = ClaimedIo::from_admitted(
            file.try_clone()?,
            size,
            identity,
            Arc::new(AtomicBool::new(false)),
        )?;
        // Known-bad control: remove only the wrapper's claim, leaving an otherwise
        // valid data adapter. Every entry point must reject before using that adapter.
        owned.claim.take().unwrap().release()?;
        assert!(owned.read(&mut [0; 1]).is_err());
        assert!(owned.write(&[0xff]).is_err());
        assert!(owned.seek(SeekFrom::Start(0)).is_err());
        assert!(owned.flush().is_err());
        assert!(owned.synchronize_incomplete().is_err());
        assert!(owned.release().is_err());
        let mut independent = NativeFile::from_opened(file, size)?;
        let mut after = [0; 512];
        independent.read_exact(&mut after)?;
        assert_eq!(before, after, "missing-claim write changed the fixture");
        println!("NIBOS_CLAIMED_IO_CONTROL=cancel-held,released,missing-guard-rejected,unchanged");
        Ok(())
    }
}
