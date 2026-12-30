//! Claim and data-descriptor lifetime composition. Admission remains the caller's
//! responsibility: this module does not discover or authorize a target. A fresh
//! exclusive opener is available only for the prepared claim transition.
use super::{
    macos_claim::Claim,
    native_io::NativeFile,
    sector_io::{Geometry, SectorIo},
};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
};

#[derive(Clone, Copy)]
pub enum DataAccess {
    ReadOnly,
    ReadWrite,
}
// Only the successful O_EXLOCK constructor can produce this proof. A supplied
// descriptor, claim or serialized intent cannot assert kernel exclusivity.
struct ExclusiveData;

fn raw_path(name: &str) -> io::Result<String> {
    let number = name
        .strip_prefix("disk")
        .and_then(|n| n.parse::<u32>().ok());
    if number.is_none_or(|n| name != format!("disk{n}")) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "data open requires a canonical whole-disk BSD name",
        ));
    }
    Ok(format!("/dev/r{name}"))
}

/// The same opened capability stays claimed through I/O, flush and cleanup.
/// The producer must independently establish system backing and eligibility.
/// Construction from an existing claim follows preparation/unmount. This is not
/// a complete admitted media lease: admission remains a separate gate. Only
/// open_prepared requests kernel exclusivity; constructors from supplied handles
/// do not retroactively establish it.
pub struct ClaimedIo {
    // Rust drops fields in declaration order: data closes before claim teardown.
    io: Option<SectorIo<NativeFile>>,
    claim: Option<Claim>,
    exclusive: Option<ExclusiveData>,
}
impl ClaimedIo {
    /// Open once after preparation, before review/confirmation. Every preparation
    /// descriptor must already be closed. No busy fallback, retry or path reopen
    /// occurs after this transition. Eligibility and system protection are the
    /// caller's responsibility; the claim alone does not authorize this open.
    pub fn open_prepared(
        name: &str,
        capacity: u64,
        selected_registry_id: u64,
        access: DataAccess,
        prepared_claim: Claim,
    ) -> io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        let path = raw_path(name)?;
        prepared_claim.check_binding(capacity, selected_registry_id)?;
        // Darwin's IOMedia BSD open maps O_EXLOCK to IOStorage exclusive
        // access. O_NONBLOCK rejects contention rather than waiting for it.
        // NativeFile independently checks the opened geometry and registry ID.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(matches!(access, DataAccess::ReadWrite))
            .custom_flags(libc::O_EXLOCK | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(path)?;
        let mut data = Self::from_claimed(file, capacity, selected_registry_id, prepared_claim)?;
        data.exclusive = Some(ExclusiveData);
        Ok(data)
    }
    pub fn from_admitted(
        file: File,
        capacity: u64,
        selected_registry_id: u64,
        cancel: crate::cancel::Token,
    ) -> io::Result<Self> {
        // Convenience for an already admitted, unmounted data capability. A
        // mounted preparation handle must not become the data handle after
        // unmount: Darwin may revoke it. Use from_claimed after that transition.
        let claim = Claim::acquire(&file, capacity, selected_registry_id, true, cancel)?;
        Self::from_claimed(file, capacity, selected_registry_id, claim)
    }
    pub fn from_claimed(
        data_file: File,
        capacity: u64,
        selected_registry_id: u64,
        prepared_claim: Claim,
    ) -> io::Result<Self> {
        // Move parameters into locals with explicit failure-drop order.
        let claim = prepared_claim;
        let file = data_file;
        claim.check_binding(capacity, selected_registry_id)?;
        // The declaration order also closes data before the local claim on
        // construction errors. The adapter checks this exact selected identity.
        let native = NativeFile::from_selected(file, capacity, selected_registry_id)?;
        let io = SectorIo::new(native)?;
        claim.check()?;
        Ok(Self {
            io: Some(io),
            claim: Some(claim),
            exclusive: None,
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
    pub fn revalidate(&mut self) -> io::Result<()> {
        self.guarded(|io| io.revalidate())
    }
    /// Attempts flush after a data failure without restoring SectorIo validity.
    /// A missing claim rejects even cleanup I/O; it is never silently bypassed.
    pub fn synchronize_incomplete(&mut self) -> io::Result<()> {
        self.guarded(|io| io.synchronize_incomplete())
    }
    /// Transfer terminal ownership to the SAME exclusive descriptor. End the
    /// arbitration actor before the intentional media removal: a successful
    /// eject otherwise revokes its claim and falsely fails its health monitor.
    /// O_EXLOCK protects the transition; no competing opener or mount is admitted.
    fn prepare_eject(mut self) -> io::Result<SectorIo<NativeFile>> {
        let ready = self.revalidate().and_then(|()| {
            if self.exclusive.is_none() {
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "eject requires proven exclusive data ownership",
                ))
            } else {
                Ok(())
            }
        });
        if let Err(primary) = ready {
            return match self.release() {
                Ok(()) => Err(primary),
                Err(cleanup) => Err(io::Error::other(format!(
                    "eject preparation failed: {primary}; cleanup also failed: {cleanup}"
                ))),
            };
        }
        // Keep data open while joining arbitration teardown. A real lost claim
        // still fails before any eject; do not ignore or reclassify that error.
        self.claim
            .take()
            .ok_or_else(|| io::Error::other("claim released"))?
            .release()?;
        self.io
            .take()
            .ok_or_else(|| io::Error::other("data handle released"))
    }
    /// One consuming control after the ownership handoff. NativeFile checks the
    /// exact retained insertion again. No claim/geometry check follows removal.
    pub fn eject(self) -> io::Result<()> {
        self.prepare_eject()?.eject()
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

    #[test]
    fn data_path_rejects_aliases_partitions_and_overflow() {
        for bad in [
            "",
            "disk",
            "disk01",
            "disk-1",
            "disk+1",
            "disk1s1",
            "/dev/disk1",
            "rdisk1",
            "disk4294967296",
            "disk1/../disk0",
        ] {
            assert_eq!(
                raw_path(bad).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
        assert_eq!(raw_path("disk0").unwrap(), "/dev/rdisk0");
        assert_eq!(raw_path("disk4294967295").unwrap(), "/dev/rdisk4294967295");
    }

    #[test]
    fn precancelled_constructor_rejects_without_data_io() {
        let file = tempfile::tempfile().unwrap();
        let cancel = crate::cancel::Token::default();
        cancel.request();
        assert_eq!(
            ClaimedIo::from_admitted(file, 8192, 1, cancel)
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::Interrupted
        );
    }

    #[test]
    #[ignore = "requires a separately owned 64 MiB stdin capability on a disposable Mac runner"]
    fn owned_eject_rejects_unproven_exclusivity() -> io::Result<()> {
        use std::os::fd::AsFd;
        assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
        assert_eq!(
            std::env::var("RUNNER_ENVIRONMENT").as_deref(),
            Ok("github-hosted")
        );
        let file = File::from(io::stdin().as_fd().try_clone_to_owned()?);
        let size = 64 * 1024 * 1024;
        let (_, registry) = super::super::native_io::macos_binding::identity(&file, size, None)?;
        let data = ClaimedIo::from_admitted(file, size, registry, crate::cancel::Token::default())?;
        let error = data
            .eject()
            .expect_err("a supplied descriptor asserted exclusive ownership");
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert!(error.to_string().contains("proven exclusive"));
        println!("NIBOS_EJECT_EXCLUSIVE_CONTROL=unproven-rejected,released");
        Ok(())
    }

    #[test]
    #[ignore = "requires transferred owned 64 MiB stdin and parent-closed pipe gate"]
    fn owned_eject_handoff_retains_exclusive_data() -> io::Result<()> {
        use std::os::{fd::AsFd, unix::fs::OpenOptionsExt};
        assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
        assert_eq!(
            std::env::var("RUNNER_ENVIRONMENT").as_deref(),
            Ok("github-hosted")
        );
        let file = File::from(io::stdin().as_fd().try_clone_to_owned()?);
        let size = 64 * 1024 * 1024;
        let (name, registry) = super::super::native_io::macos_binding::identity(&file, size, None)?;
        let claim = Claim::acquire(&file, size, registry, true, crate::cancel::Token::default())?;
        drop(file);
        close_transferred_preparation()?;
        let data = ClaimedIo::open_prepared(&name, size, registry, DataAccess::ReadOnly, claim)?;
        let mut terminal = data.prepare_eject()?; // Actor is joined, claim released.
        for path in [format!("/dev/{name}"), format!("/dev/r{name}")] {
            for writable in [false, true] {
                let error = std::fs::OpenOptions::new()
                    .read(true)
                    .write(writable)
                    .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW)
                    .open(&path)
                    .expect_err("eject handoff admitted a competing open");
                assert_eq!(error.raw_os_error(), Some(libc::EBUSY));
            }
        }
        terminal.revalidate()?;
        drop(terminal); // No eject in this control; the next fresh operation tests it.
        println!(
            "NIBOS_EJECT_HANDOFF_CONTROL=claim-released,exclusive,contenders-rejected,data-closed"
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires a mounted idle filesystem on the owned 64 MiB stdin capability"]
    fn owned_mounted_preparation_binds_fresh_data() -> io::Result<()> {
        mounted_preparation(false, false)
    }

    #[test]
    #[ignore = "requires the owned 64 MiB whole disk with exactly one mounted s1 FAT child"]
    fn owned_partition_preparation_binds_exclusive_whole_data() -> io::Result<()> {
        mounted_preparation(true, false)
    }

    #[test]
    #[ignore = "requires a separate owned 64 MiB mounted filesystem, not the positive lease fixture"]
    fn owned_nonexclusive_whole_writer_control() -> io::Result<()> {
        mounted_preparation(false, true)
    }
    #[test]
    #[ignore = "requires a separate owned 64 MiB image with one mounted s1 FAT child"]
    fn owned_partition_nonexclusive_whole_writer_control() -> io::Result<()> {
        mounted_preparation(true, true)
    }

    #[test]
    #[ignore = "requires a separate new owned 64 MiB mounted filesystem"]
    fn owned_readonly_preparation_binds_fresh_data() -> io::Result<()> {
        readonly_preparation()
    }
    #[test]
    #[ignore = "requires a separate new owned 64 MiB disk with one mounted s1 FAT child"]
    fn owned_partition_readonly_preparation_binds_fresh_data() -> io::Result<()> {
        readonly_preparation()
    }

    fn close_transferred_preparation() -> io::Result<()> {
        use std::os::fd::{AsRawFd, FromRawFd};
        let gate: i32 = std::env::var("NIBOS_TEST_PREPARATION_GATE")
            .ok()
            .and_then(|s| s.parse().ok())
            .filter(|fd| *fd > 2)
            .ok_or_else(|| io::Error::other("missing owned preparation transfer gate"))?;
        // Test-only inherited pipe, passed by the fixed owned-image harness.
        let mut metadata: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(gate, &mut metadata) } != 0
            || metadata.st_mode & libc::S_IFMT != libc::S_IFIFO
        {
            return Err(io::Error::other(
                "preparation gate is not an inherited pipe",
            ));
        }
        let mut gate = unsafe { File::from_raw_fd(gate) };
        let mut marker = [0; 1];
        gate.read_exact(&mut marker)?;
        if marker != [b'C'] || gate.read(&mut [0; 1])? != 0 {
            return Err(io::Error::other(
                "preparation transfer was not acknowledged",
            ));
        }
        assert_ne!(gate.as_raw_fd(), libc::STDIN_FILENO);
        // This dedicated ignored test is the only stdin consumer. Its clone and
        // the actor's clone are already closed. The pipe acknowledges parent
        // closure, so this closes the last preparation alias before data open.
        if unsafe { libc::close(libc::STDIN_FILENO) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn mounted_preparation(partitioned: bool, writer_control_only: bool) -> io::Result<()> {
        use std::os::{fd::AsFd, unix::fs::OpenOptionsExt};
        assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
        assert_eq!(
            std::env::var("RUNNER_ENVIRONMENT").as_deref(),
            Ok("github-hosted")
        );
        let file = File::from(io::stdin().as_fd().try_clone_to_owned()?);
        let size = 64 * 1024 * 1024;
        let (name, identity) = super::super::native_io::macos_binding::identity(&file, size, None)?;
        let filesystem = if partitioned {
            format!("{name}s1")
        } else {
            name.clone()
        };
        let mut contenders = vec![format!("/dev/r{name}"), format!("/dev/{name}")];
        if partitioned {
            contenders.extend([format!("/dev/r{filesystem}"), format!("/dev/{filesystem}")]);
        }
        let claim = Claim::acquire(&file, size, identity, true, crate::cancel::Token::default())?;
        drop(file); // Preparation capability is not the future data capability.
        claim.check_binding(size, identity)?;
        assert!(claim.check_binding(size + 512, identity).is_err());
        assert!(
            claim
                .check_binding(
                    size,
                    if identity == u64::MAX {
                        1
                    } else {
                        identity + 1
                    }
                )
                .is_err()
        );
        claim.check_binding(size, identity)?;
        close_transferred_preparation()?;
        // All preparation aliases are explicitly closed, whether or not this
        // filesystem unmount caused Darwin to revoke them.
        // Known-bad control: claim plus ordinary read-only whole descriptor
        // permits independent opens. Do child reads before any whole writer:
        // Darwin may tear down partition services even for an ordinary writer.
        // https://github.com/apple-oss-distributions/IOStorageFamily/blob/main/IOMedia.cpp
        let ordinary = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(raw_path(&name)?)
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("ordinary whole control open: {error}"),
                )
            })?;
        for (slot, path) in contenders.iter().enumerate() {
            drop(
                std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW)
                    .open(path)
                    .map_err(|error| {
                        io::Error::new(
                            error.kind(),
                            format!("ordinary contender slot {slot}: {error}"),
                        )
                    })?,
            );
        }
        if partitioned {
            assert!(super::super::native_io::macos_binding::child_service_present(&filesystem)?);
        }
        if writer_control_only {
            // This known-bad writer can tear down/reprobe partition services
            // even without data writes. Keep it on a separate image: closing it
            // immediately before an exclusive-open test contaminates that test
            // with asynchronous reprobe opens. Do not mask EBUSY with retries.
            drop(
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW)
                    .open(raw_path(&name)?)?,
            );
            drop(ordinary);
            claim.release()?;
            println!("NIBOS_NONEXCLUSIVE_WHOLE_WRITER_CONTROL=opened,released");
            return Ok(());
        }
        drop(ordinary);
        let mut data =
            ClaimedIo::open_prepared(&name, size, identity, DataAccess::ReadWrite, claim).map_err(
                |error| io::Error::new(error.kind(), format!("exclusive data transition: {error}")),
            )?;
        data.read_exact(&mut [0; 512])?;
        for path in &contenders[..2] {
            for writable in [false, true] {
                let error = std::fs::OpenOptions::new()
                    .read(true)
                    .write(writable)
                    .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW)
                    .open(path)
                    .expect_err("exclusive data handle allowed a contender");
                assert_eq!(error.raw_os_error(), Some(libc::EBUSY), "{error}");
            }
        }
        if partitioned {
            data.revalidate()?;
            for writable in [false, true] {
                let mut absent = 0;
                for path in &contenders[2..] {
                    let error = std::fs::OpenOptions::new()
                        .read(true)
                        .write(writable)
                        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW)
                        .open(path)
                        .expect_err("exclusive whole writer allowed child access");
                    if error.raw_os_error() == Some(libc::ENOENT) {
                        assert_eq!(
                            std::fs::symlink_metadata(path).unwrap_err().kind(),
                            io::ErrorKind::NotFound
                        );
                        absent += 1;
                    } else {
                        assert_eq!(error.raw_os_error(), Some(libc::EBUSY), "{error}");
                    }
                }
                if absent != 0 {
                    assert_eq!(absent, 2, "only one partition node disappeared");
                    assert!(
                        !super::super::native_io::macos_binding::child_service_present(
                            &filesystem
                        )?,
                        "missing child nodes still had a live BSD service"
                    );
                }
                // ENOENT on a child cannot stand in for loss of the selected
                // whole disk. Keep its claim, registry ID, node and geometry.
                data.revalidate()?;
            }
        }
        // Fixed command and the exact newly owned whole disk only. The outer
        // harness proves a successful mount before/after this rejection.
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        let mut mount = Command::new("/usr/sbin/diskutil")
            .args(["mount", "nobrowse", &format!("/dev/{filesystem}")])
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let deadline = Instant::now() + Duration::from_secs(40);
        loop {
            if let Some(status) = mount.try_wait()? {
                assert!(
                    !status.success(),
                    "exclusive data handle allowed a filesystem mount"
                );
                break;
            }
            if Instant::now() >= deadline {
                let _ = mount.kill();
                let _ = mount.wait();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "owned mount rejection timed out",
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        data.read_exact(&mut [0; 512])?;
        data.flush()?;
        data.release()?;
        if partitioned {
            let until = Instant::now() + Duration::from_secs(15);
            loop {
                if super::super::native_io::macos_binding::child_service_present(&filesystem)?
                    && contenders[2..]
                        .iter()
                        .all(|p| std::fs::symlink_metadata(p).is_ok())
                {
                    break;
                }
                if Instant::now() >= until {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "owned partition did not reappear after exclusive release",
                    ));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        println!(
            "NIBOS_MOUNTED_DATA_CONTROL=unmounted,nonexclusive-control-accepted,exclusive,contenders-rejected,mount-rejected,read,released"
        );
        Ok(())
    }

    fn readonly_preparation() -> io::Result<()> {
        use std::os::fd::AsFd;
        assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
        assert_eq!(
            std::env::var("RUNNER_ENVIRONMENT").as_deref(),
            Ok("github-hosted")
        );
        let preparation = File::from(io::stdin().as_fd().try_clone_to_owned()?);
        let capacity = 64 * 1024 * 1024;
        let (name, identity) =
            super::super::native_io::macos_binding::identity(&preparation, capacity, None)?;
        // This image has never had a raw data writer. Its operation starts with
        // mounted, idle preparation rather than a previous writer's reprobes.
        let claim = Claim::acquire(
            &preparation,
            capacity,
            identity,
            true,
            crate::cancel::Token::default(),
        )?;
        drop(preparation);
        close_transferred_preparation()?;
        let backup =
            ClaimedIo::open_prepared(&name, capacity, identity, DataAccess::ReadOnly, claim)?;
        readonly_data_control(backup, &name, capacity, identity)?;
        println!(
            "NIBOS_READONLY_DATA_CONTROL=unmounted,exclusive,readonly-write-denied,read,unchanged,released"
        );
        Ok(())
    }

    fn readonly_data_control(
        mut backup: ClaimedIo,
        name: &str,
        capacity: u64,
        identity: u64,
    ) -> io::Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let observe = || {
            std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW)
                .open(raw_path(name)?)
        };
        let mut before = [0; 512];
        backup.read_exact(&mut before)?;
        backup.rewind()?;
        // A would-be writer must fail even when this hosted process is root.
        // This is newly owned scratch media; a broken mode would fail the test
        // and remain contained to its disposable image.
        let denied = backup
            .write(&[0xa5; 512])
            .expect_err("read-only capability accepted a write");
        assert!(
            matches!(denied.raw_os_error(), Some(libc::EBADF | libc::EACCES)),
            "write refusal was not a native access/mode denial: {denied}"
        );
        let busy = observe().expect_err("failed read-only write released exclusivity");
        assert_eq!(busy.raw_os_error(), Some(libc::EBUSY), "{busy}");
        backup.release()?;
        // Independent observer after explicit release, still bound to the exact
        // owned IOMedia. This is not production recovery/reopen behavior.
        let mut observer =
            SectorIo::new(NativeFile::from_selected(observe()?, capacity, identity)?)?;
        let mut after = [0; 512];
        observer.read_exact(&mut after)?;
        assert_eq!(
            before, after,
            "read-only rejection changed the first sector"
        );
        Ok(())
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
        let cancel = crate::cancel::Token::default();
        let mut owned =
            ClaimedIo::from_admitted(file.try_clone()?, size, identity, cancel.clone())?;
        cancel.request();
        let mut before = [0; 512];
        owned.read_exact(&mut before)?;
        owned.flush()?; // Data cancellation must retain ownership for cleanup.
        let contender = Claim::acquire(
            &file,
            size,
            identity,
            false,
            crate::cancel::Token::default(),
        )
        .err()
        .expect("wrapper released its claim after data cancellation");
        assert_eq!(contender.kind(), io::ErrorKind::WouldBlock, "{contender}");
        owned.release()?;
        let mut owned = ClaimedIo::from_admitted(
            file.try_clone()?,
            size,
            identity,
            crate::cancel::Token::default(),
        )?;
        // Known-bad control: remove only the wrapper's claim, leaving an otherwise
        // valid data adapter. Every entry point must reject before using that adapter.
        owned.claim.take().unwrap().release()?;
        assert!(owned.revalidate().is_err());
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
