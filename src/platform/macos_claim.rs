//! Disk Arbitration ownership for an already opened raw descriptor. No opener,
//! elevation, eligibility decision or write operation. A claim is not proof that
//! the disk is safe to erase or that its mounted filesystems are idle.
use super::native_io::macos_binding;
use core_foundation::base::{CFAllocatorRef, CFRelease, CFRetain, CFTypeRef};
use core_foundation::runloop::{
    CFRunLoopGetCurrent, CFRunLoopRef, CFRunLoopRunInMode, kCFRunLoopDefaultMode,
    kCFRunLoopRunHandledSource as RUN_HANDLED_SOURCE, kCFRunLoopRunTimedOut as RUN_TIMED_OUT,
};
use core_foundation::string::CFStringRef;
use std::{
    cell::Cell,
    ffi::{CString, c_char, c_void},
    fs::File,
    io, ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

type Ref = CFTypeRef;
type CompletionCallback = unsafe extern "C" fn(Ref, Ref, *mut c_void);
type ReleaseCallback = unsafe extern "C" fn(Ref, *mut c_void) -> Ref;
const BUSY: i32 = 0xf8da0002_u32 as i32;
const EXCLUSIVE: i32 = 0xf8da0004_u32 as i32;
// mach/error.h encodes BSD errors as err_kern | err_sub(3) | errno.
const BSD_BUSY: i32 = 0x0000c000 | libc::EBUSY;
const NOT_MOUNTED: i32 = 0xf8da0007_u32 as i32;
const PHASE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Claim,
    Unmount,
}
#[derive(Debug)]
struct Rejection {
    phase: Phase,
    status: i32,
}
impl std::fmt::Display for Rejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let phase = match self.phase {
            Phase::Claim => "Disk Arbitration claim",
            Phase::Unmount => "non-forced card unmount",
        };
        write!(f, "{phase} rejected ({:#x})", self.status)
    }
}
impl std::error::Error for Rejection {}
fn rejection(phase: Phase, status: i32) -> io::Error {
    let kind = if matches!(status, BUSY | EXCLUSIVE | BSD_BUSY) {
        io::ErrorKind::WouldBlock
    } else if matches!(status as u32, 0xf8da0008 | 0xf8da0009) {
        io::ErrorKind::PermissionDenied
    } else {
        io::ErrorKind::Other
    };
    io::Error::new(kind, Rejection { phase, status })
}

#[cfg_attr(
    target_os = "macos",
    link(name = "DiskArbitration", kind = "framework")
)]
unsafe extern "C" {
    fn DASessionCreate(allocator: CFAllocatorRef) -> Ref;
    fn DASessionScheduleWithRunLoop(session: Ref, run_loop: CFRunLoopRef, mode: CFStringRef);
    fn DASessionUnscheduleFromRunLoop(session: Ref, run_loop: CFRunLoopRef, mode: CFStringRef);
    fn DADiskCreateFromBSDName(allocator: CFAllocatorRef, session: Ref, name: *const c_char)
    -> Ref;
    fn DADiskCopyIOMedia(disk: Ref) -> u32;
    fn DADiskClaim(
        disk: Ref,
        options: u32,
        release: ReleaseCallback,
        release_context: *mut c_void,
        completed: CompletionCallback,
        context: *mut c_void,
    );
    fn DADiskUnclaim(disk: Ref);
    fn DADiskIsClaimed(disk: Ref) -> u8;
    fn DADiskUnmount(disk: Ref, options: u32, completed: CompletionCallback, context: *mut c_void);
    fn DADissenterCreate(allocator: CFAllocatorRef, status: i32, reason: CFStringRef) -> Ref;
    fn DADissenterGetStatus(dissenter: Ref) -> i32;
}
#[cfg_attr(target_os = "macos", link(name = "IOKit", kind = "framework"))]
unsafe extern "C" {
    fn IORegistryEntryGetRegistryEntryID(object: u32, identity: *mut u64) -> i32;
    fn IOObjectRelease(object: u32) -> i32;
}

#[derive(Default)]
struct Completion {
    done: Cell<bool>,
    status: Cell<i32>,
}
unsafe extern "C" fn completed(_: Ref, dissenter: Ref, context: *mut c_void) {
    // SAFETY: context is a stable heap allocation owned by this session's
    // dedicated run-loop thread. It outlives scheduling and all callback delivery.
    let result = unsafe { &*context.cast::<Completion>() };
    result.status.set(if dissenter.is_null() {
        0
    } else {
        unsafe { DADissenterGetStatus(dissenter) }
    });
    result.done.set(true);
}
unsafe extern "C" fn deny_release(_: Ref, context: *mut c_void) -> Ref {
    // SAFETY: the preallocated dissenter stays retained until the session is
    // unscheduled. The callback's caller receives its own owning reference.
    unsafe { CFRetain(context.cast_const()) }
}
fn tick() -> io::Result<()> {
    // SAFETY: only the owning dedicated thread runs this loop and its callbacks.
    let result = unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, 1) };
    if !matches!(result, RUN_TIMED_OUT | RUN_HANDLED_SOURCE) {
        return Err(io::Error::other(
            "Disk Arbitration run loop stopped or lost its source",
        ));
    }
    Ok(())
}
fn interrupted() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, crate::cancel::Cancelled)
}

// Every CF object and callback context stays on one short-lived OS thread.
// Cleanup unschedules/destroys the session before contexts are dropped, and this
// thread never runs its CF run loop again afterward. No Send impl for CF pointers.
struct Session {
    session: Ref,
    disk: Ref,
    busy: Ref,
    run_loop: CFRunLoopRef,
    claim: Box<Completion>,
    unmount: Box<Completion>,
    scheduled: bool,
    active: Arc<AtomicBool>,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.active.store(false, Ordering::SeqCst);
        unsafe {
            if self.claim.done.get() && self.claim.status.get() == 0 {
                DADiskUnclaim(self.disk);
            }
            if self.scheduled {
                DASessionUnscheduleFromRunLoop(self.session, self.run_loop, kCFRunLoopDefaultMode);
            }
            if !self.disk.is_null() {
                CFRelease(self.disk);
            }
            if !self.busy.is_null() {
                CFRelease(self.busy);
            }
            CFRelease(self.session);
        }
    }
}
impl Session {
    fn new(name: &str, expected: u64, active: Arc<AtomicBool>) -> io::Result<Self> {
        let name = CString::new(name).map_err(io::Error::other)?;
        let session = unsafe { DASessionCreate(ptr::null()) };
        if session.is_null() {
            return Err(io::Error::other("cannot create Disk Arbitration session"));
        }
        let mut owner = Self {
            session,
            disk: ptr::null(),
            busy: ptr::null(),
            run_loop: unsafe { CFRunLoopGetCurrent() },
            claim: Box::default(),
            unmount: Box::default(),
            scheduled: false,
            active,
        };
        owner.disk = unsafe { DADiskCreateFromBSDName(ptr::null(), session, name.as_ptr()) };
        if owner.disk.is_null() {
            return Err(io::Error::other("Disk Arbitration disk disappeared"));
        }
        // Independently bind Disk Arbitration's object to the selected IOMedia,
        // instead of treating a BSD name as a retained insertion capability.
        owner.check_identity(expected)?;
        owner.busy = unsafe { DADissenterCreate(ptr::null(), BUSY, ptr::null()) };
        if owner.busy.is_null() {
            return Err(io::Error::other("cannot retain claim refusal"));
        }
        unsafe {
            DASessionScheduleWithRunLoop(session, owner.run_loop, kCFRunLoopDefaultMode);
        }
        owner.scheduled = true;
        Ok(owner)
    }
    fn check_identity(&self, expected: u64) -> io::Result<()> {
        let media = unsafe { DADiskCopyIOMedia(self.disk) };
        if media == 0 {
            return Err(io::Error::other("Disk Arbitration has no IOMedia binding"));
        }
        let mut identity = 0;
        let code = unsafe { IORegistryEntryGetRegistryEntryID(media, &mut identity) };
        unsafe {
            IOObjectRelease(media);
        }
        if code != 0 || identity != expected {
            return Err(io::Error::other(
                "Disk Arbitration IOMedia identity changed",
            ));
        }
        Ok(())
    }
    fn wait(
        result: &Completion,
        cancel: &crate::cancel::Token,
        stop: &AtomicBool,
        phase: &str,
        deadline: Instant,
    ) -> io::Result<i32> {
        loop {
            if cancel.is_requested() || stop.load(Ordering::SeqCst) {
                return Err(interrupted());
            }
            if result.done.get() {
                return Ok(result.status.get());
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("{phase} callback expired; cleanup requires session teardown"),
                ));
            }
            tick()?;
        }
    }
    fn acquire(&mut self, cancel: &crate::cancel::Token, stop: &AtomicBool) -> io::Result<()> {
        if cancel.is_requested() || stop.load(Ordering::SeqCst) {
            return Err(interrupted());
        }
        unsafe {
            DADiskClaim(
                self.disk,
                0,
                deny_release,
                self.busy.cast_mut(),
                completed,
                (&*self.claim as *const Completion).cast_mut().cast(),
            );
        }
        let status = Self::wait(
            &self.claim,
            cancel,
            stop,
            "claim",
            Instant::now() + PHASE_TIMEOUT,
        )?;
        if status != 0 {
            return Err(rejection(Phase::Claim, status));
        }
        Ok(())
    }
    fn unmount(&mut self, cancel: &crate::cancel::Token, stop: &AtomicBool) -> io::Result<()> {
        if cancel.is_requested() || stop.load(Ordering::SeqCst) {
            return Err(interrupted());
        }
        // Whole disk, deliberately without kDADiskUnmountOptionForce.
        unsafe {
            DADiskUnmount(
                self.disk,
                1,
                completed,
                (&*self.unmount as *const Completion).cast_mut().cast(),
            );
        }
        let status = Self::wait(
            &self.unmount,
            cancel,
            stop,
            "non-forced unmount",
            Instant::now() + PHASE_TIMEOUT,
        )?;
        if status != 0 && status != NOT_MOUNTED {
            return Err(rejection(Phase::Unmount, status));
        }
        Ok(())
    }
}

/// Retains one arbitration session until explicit release or Drop. This primitive
/// requires an already admitted raw descriptor and its independently selected
/// registry identity. `unmount` means explicit consent to a non-forced whole-disk
/// unmount. `false` obtains a claim only, never a ready-to-write permission.
pub struct Claim {
    capacity: u64,
    registry_id: u64,
    unmounted: bool,
    stop: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    worker: Option<JoinHandle<io::Result<()>>>,
}
impl Claim {
    pub fn acquire(
        file: &File,
        capacity: u64,
        expected_registry_id: u64,
        unmount: bool,
        cancel: crate::cancel::Token,
    ) -> io::Result<Self> {
        if cancel.is_requested() {
            return Err(interrupted());
        }
        if expected_registry_id == 0 {
            return Err(io::Error::other("missing selected registry identity"));
        }
        let file = file.try_clone()?;
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        let active = Arc::new(AtomicBool::new(false));
        let health = active.clone();
        let (send, receive) = mpsc::sync_channel::<Result<(), ()>>(1);
        let worker = thread::Builder::new()
            .name("nibos-disk-claim".into())
            .spawn(move || {
                let attempt = (|| {
                    let (name, identity) = macos_binding::identity(&file, capacity, None)?;
                    if identity != expected_registry_id {
                        return Err(io::Error::other(
                            "selected registry identity changed before claim",
                        ));
                    }
                    let mut session = Session::new(&name, identity, health.clone())?;
                    session.acquire(&cancel, &signal)?;
                    let observed = macos_binding::identity(&file, capacity, Some(&name))?;
                    if observed.1 != identity {
                        return Err(io::Error::other("selected IOMedia changed during claim"));
                    }
                    session.check_identity(identity)?;
                    if unmount {
                        session.unmount(&cancel, &signal)?;
                        // Darwin can revoke the preparation descriptor during
                        // filesystem teardown. The retained arbitration object,
                        // not that obsolete descriptor, binds this transition.
                        // The producer must bind fresh data I/O to the SAME
                        // registry identity before review/write confirmation.
                        session.check_identity(identity)?;
                    }
                    if cancel.is_requested() || signal.load(Ordering::SeqCst) {
                        return Err(interrupted());
                    }
                    if unsafe { DADiskIsClaimed(session.disk) } == 0 {
                        return Err(io::Error::other(
                            "Disk Arbitration claim was lost before readiness",
                        ));
                    }
                    drop(file); // Preparation descriptor is never a retained data adapter.
                    health.store(true, Ordering::SeqCst);
                    send.send(Ok(()))
                        .map_err(|_| io::Error::other("claim owner disappeared"))?;
                    while !signal.load(Ordering::SeqCst) {
                        // Cancellation of data I/O must not release the claim
                        // beneath a writer that is still flushing/cleaning up.
                        // Only the owner's release/Drop ends this retained claim.
                        tick()?;
                        if unsafe { DADiskIsClaimed(session.disk) } == 0 {
                            return Err(io::Error::other("Disk Arbitration claim was lost"));
                        }
                    }
                    drop(session); // Release before publishing a joined cleanup result.
                    Ok(())
                })();
                if attempt.is_err() {
                    // Join returns the original typed error after session
                    // teardown; a readiness notification must not stringify it.
                    let _ = send.try_send(Err(()));
                }
                attempt
            })?;
        let mut owner = Self {
            capacity,
            registry_id: expected_registry_id,
            unmounted: unmount,
            stop,
            active,
            worker: Some(worker),
        };
        match receive.recv() {
            Ok(Ok(())) => Ok(owner),
            _ => match owner.join() {
                Ok(()) => Err(io::Error::other("claim worker stopped before readiness")),
                Err(error) => Err(error),
            },
        }
    }
    pub fn check(&self) -> io::Result<()> {
        if self.stop.load(Ordering::SeqCst)
            || !self.active.load(Ordering::SeqCst)
            || self.worker.as_ref().is_none_or(|w| w.is_finished())
        {
            return Err(io::Error::other("native claim is no longer held"));
        }
        Ok(())
    }
    pub fn check_binding(&self, capacity: u64, registry_id: u64) -> io::Result<()> {
        if !self.unmounted {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "claim-only preparation does not establish an unmounted data capability",
            ));
        }
        if self.capacity != capacity || self.registry_id != registry_id {
            return Err(io::Error::other(
                "data intent differs from retained claim binding",
            ));
        }
        self.check()
    }
    fn join(&mut self) -> io::Result<()> {
        self.stop.store(true, Ordering::SeqCst);
        match self.worker.take() {
            Some(worker) => worker
                .join()
                .map_err(|_| io::Error::other("native claim thread failed"))?,
            None => Ok(()),
        }
    }
    pub fn release(mut self) -> io::Result<()> {
        self.join()
    }
}
impl Drop for Claim {
    fn drop(&mut self) {
        let _ = self.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_rejections_keep_phase_status_and_recoverable_error_class() {
        for status in [BUSY, EXCLUSIVE, BSD_BUSY] {
            let error = rejection(Phase::Unmount, status);
            assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
            let native = error
                .get_ref()
                .unwrap()
                .downcast_ref::<Rejection>()
                .unwrap();
            assert_eq!(native.phase, Phase::Unmount);
            assert_eq!(native.status, status);
        }
        assert_eq!(
            rejection(Phase::Claim, 0xf8da0009_u32 as i32).kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            rejection(Phase::Unmount, 0x1234).kind(),
            io::ErrorKind::Other
        );
    }
    #[test]
    fn phase_waits_preserve_cancellation_deadline_and_dissenter_status() {
        let result = Completion::default();
        let cancel = crate::cancel::Token::default();
        let stop = AtomicBool::new(false);
        let wait = || Session::wait(&result, &cancel, &stop, "fixture", Instant::now());
        assert_eq!(wait().unwrap_err().kind(), io::ErrorKind::TimedOut);
        result.status.set(BUSY);
        result.done.set(true);
        assert_eq!(wait().unwrap(), BUSY);
        cancel.request();
        assert_eq!(wait().unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert!(crate::cancel::is_cancelled(&interrupted().into()));
        stop.store(true, Ordering::SeqCst);
        assert_eq!(
            Session::wait(
                &result,
                &crate::cancel::Token::default(),
                &stop,
                "fixture",
                Instant::now()
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::Interrupted
        );
    }
    #[test]
    fn precancelled_and_ordinary_file_inputs_never_claim() {
        let file = tempfile::tempfile().unwrap();
        let cancel = crate::cancel::Token::default();
        cancel.request();
        assert_eq!(
            Claim::acquire(&file, 8192, 1, false, cancel)
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::Interrupted
        );
        assert!(
            Claim::acquire(&file, 8192, 1, false, crate::cancel::Token::default())
                .err()
                .unwrap()
                .to_string()
                .contains("held raw descriptor")
        );
    }
    #[test]
    #[ignore = "requires a mounted busy filesystem on the owned 64 MiB stdin capability"]
    fn owned_busy_volume_rejects_unmount() -> io::Result<()> {
        use std::os::fd::AsFd;
        assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
        assert_eq!(
            std::env::var("RUNNER_ENVIRONMENT").as_deref(),
            Ok("github-hosted")
        );
        let file = File::from(io::stdin().as_fd().try_clone_to_owned()?);
        let (_, identity) = macos_binding::identity(&file, 64 * 1024 * 1024, None)?;
        let error = Claim::acquire(
            &file,
            64 * 1024 * 1024,
            identity,
            true,
            crate::cancel::Token::default(),
        )
        .err()
        .expect("busy filesystem was unmounted");
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
        let native = error
            .get_ref()
            .and_then(|e| e.downcast_ref::<Rejection>())
            .expect("unmount rejection lost its native cause");
        assert_eq!(
            native.phase,
            Phase::Unmount,
            "claim failed before the busy unmount test"
        );
        assert!(matches!(native.status, BUSY | BSD_BUSY), "{error}");
        println!("NIBOS_BUSY_CONTROL=unmount-rejected");
        Ok(())
    }
    #[test]
    #[ignore = "requires the owned 64 MiB virtual-disk stdin capability on a hosted Mac"]
    fn owned_claim_rejects_contender_and_releases() -> io::Result<()> {
        use std::os::fd::AsFd;
        assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
        assert_eq!(
            std::env::var("RUNNER_ENVIRONMENT").as_deref(),
            Ok("github-hosted")
        );
        let file = File::from(io::stdin().as_fd().try_clone_to_owned()?);
        let (_, identity) = macos_binding::identity(&file, 64 * 1024 * 1024, None)?;
        let make = |unmount| {
            Claim::acquire(
                &file,
                64 * 1024 * 1024,
                identity,
                unmount,
                crate::cancel::Token::default(),
            )
        };
        let wrong = Claim::acquire(
            &file,
            64 * 1024 * 1024,
            if identity == u64::MAX {
                1
            } else {
                identity + 1
            },
            false,
            crate::cancel::Token::default(),
        )
        .err()
        .expect("changed selection was admitted");
        assert!(
            wrong
                .to_string()
                .contains("selected registry identity changed"),
            "{wrong}"
        );
        let cancel = crate::cancel::Token::default();
        let first = Claim::acquire(&file, 64 * 1024 * 1024, identity, true, cancel.clone())?;
        // Once admitted, cancellation must not release ownership underneath
        // still-running data I/O or flush cleanup. The contender forces the
        // active run loop to respond after this signal has been set.
        cancel.request();
        first.check()?;
        let error = make(false).err().expect("contending claim was accepted");
        let detail = error.to_string();
        assert!(
            detail.contains("claim rejected")
                && (detail.contains("0xf8da0002") || detail.contains("0xf8da0004")),
            "{error}"
        );
        first.check()?;
        first.release()?;
        let second = make(true)?;
        second.check()?;
        second.release()?;
        let claim_only = make(false)?;
        assert_eq!(
            claim_only
                .check_binding(64 * 1024 * 1024, identity)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        claim_only.release()?;
        println!("NIBOS_CLAIM_CONTROL=exclusive,unmounted,cancel-held,released,reacquired");
        Ok(())
    }
}
