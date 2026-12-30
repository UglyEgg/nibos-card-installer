//! Staged Mac adapter for shared native installation and read-only backup. The shipped
//! bootstrap registers no operation callbacks and GUI card actions stay disabled.
use super::{macos_claimed_io::DataAccess, macos_lease::Lease, macos_media::Choice};
use crate::{native_client::Upload, native_install::PreparedInstall, native_unix::AnonymousStream};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::c_void,
    os::{fd::FromRawFd, unix::net::UnixStream},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
#[repr(C)]
struct Callbacks {
    create: unsafe extern "C" fn(i32) -> *mut c_void,
    run: unsafe extern "C" fn(*mut c_void) -> i32,
    cancel: unsafe extern "C" fn(*mut c_void),
    release: unsafe extern "C" fn(*mut c_void),
}
unsafe extern "C" {
    fn nibos_macos_service_main_with_operations(callbacks: *const Callbacks) -> i32;
}
struct Operation {
    stream: Mutex<Option<AnonymousStream>>,
    peer_lost: Arc<AtomicBool>,
}
unsafe extern "C" fn create(fd: i32) -> *mut c_void {
    if fd < 0 {
        return std::ptr::null_mut();
    }
    // SAFETY: native service transfers this socketpair endpoint exactly once.
    // Bind ownership before fallible work so every return path consumes the FD.
    let socket = unsafe { UnixStream::from_raw_fd(fd) };
    catch_unwind(AssertUnwindSafe(|| -> Result<*mut c_void> {
        let peer_lost = Arc::new(AtomicBool::new(false));
        let stream = AnonymousStream::from_operation_stream(socket, peer_lost.clone())?;
        Ok(Box::into_raw(Box::new(Operation {
            stream: Mutex::new(Some(stream)),
            peer_lost,
        }))
        .cast())
    }))
    .ok()
    .and_then(Result::ok)
    .unwrap_or(std::ptr::null_mut())
}
unsafe extern "C" fn run(raw: *mut c_void) -> i32 {
    if raw.is_null() {
        return libc::EINVAL;
    }
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<()> {
        // SAFETY: service keeps this allocation through run and serializes its
        // final release after return. Concurrent cancel touches only the atomic.
        let operation = unsafe { &*raw.cast::<Operation>() };
        let stream = operation
            .stream
            .lock()
            .map_err(|_| anyhow::anyhow!("operation stream poisoned"))?
            .take()
            .context("operation already run")?;
        crate::native_stream::serve_all_operations_using(
            stream,
            |choice: &Choice, minimum, large_ack, unmount, cancel| {
                Lease::prepare(
                    choice,
                    minimum,
                    large_ack,
                    unmount,
                    DataAccess::ReadWrite,
                    cancel,
                )
            },
            |choice, large_ack, unmount, cancel| {
                crate::native_backup::NativeSource::prepare(choice, large_ack, unmount, cancel)
            },
            |choice, large_ack, unmount, cancel| {
                cancel.check()?;
                Lease::prepare(
                    choice,
                    choice.capacity,
                    large_ack,
                    unmount,
                    DataAccess::ReadOnly,
                    cancel,
                )
            },
            |source, input, cancel, progress| {
                PreparedInstall::receive_using(source, input, cancel, progress, || {
                    private_snapshot(source.compressed_bytes)
                })
            },
        )
    }));
    match result {
        Ok(Ok(())) => 0,
        _ => libc::EIO,
    }
}
unsafe extern "C" fn cancel(raw: *mut c_void) {
    if !raw.is_null() {
        // SAFETY: service serializes cancel against final release. No device
        // access, allocation, lock, panic or forced descriptor close here.
        unsafe { &*raw.cast::<Operation>() }
            .peer_lost
            .store(true, Ordering::SeqCst);
    }
}
unsafe extern "C" fn release(raw: *mut c_void) {
    if !raw.is_null() {
        // SAFETY: consume the unique Box only after run has returned, or before
        // it ever started. Drop contains only transport/atomic ownership.
        drop(unsafe { Box::from_raw(raw.cast::<Operation>()) });
    }
}
static CALLBACKS: Callbacks = Callbacks {
    create,
    run,
    cancel,
    release,
};
/// Separate staged service entry. It is not used by the packaged launchd plist;
/// no physical operation has been qualified by compiling this adapter.
pub fn service() -> std::io::Result<()> {
    // SAFETY: static callbacks with C ABI; the native listener validates root,
    // exact installed code, existing authorization and one-operation ownership.
    let code = unsafe { nibos_macos_service_main_with_operations(&CALLBACKS) };
    if code == 0 {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(code))
    }
}
fn private_snapshot(bytes: u64) -> Result<std::fs::File> {
    ensure!(
        unsafe { libc::geteuid() } == 0,
        "source staging requires the helper"
    );
    let installed = super::macos_namespace::InstalledNamespace::open()?;
    // Fixed protected parent, outside the signed app. Never honor TMPDIR, argv
    // paths or a source path supplied by the controller in an elevated process.
    let parent =
        std::path::Path::new("/Library/Application Support/io.github.uglyegg.nibos-card-installer");
    ensure!(
        super::available_space(parent)?
            >= bytes
                .checked_add(1024 * 1024 * 1024)
                .context("source staging capacity overflow")?,
        "insufficient private snapshot capacity"
    );
    let file =
        tempfile::tempfile_in(parent).context("create anonymous protected source snapshot")?;
    installed.revalidate()?;
    installed.release()?;
    Ok(file)
}
impl crate::native_client::SelectionIntent for Choice {
    fn capacity(&self) -> u64 {
        self.capacity
    }
}
/// Staged controller entry, after explicit GUI review/erase consent. The desktop
/// backend does not call it until the remaining native qualification gates pass.
pub fn install(
    image: &crate::image::CheckedImage,
    card: Choice,
    settings: Option<crate::provision::Settings>,
    large_target_acknowledged: bool,
    allow_unmount: bool,
    cancel: Arc<AtomicBool>,
    progress: impl FnMut(&str, u64, u64),
) -> Result<crate::native_transaction::Receipt> {
    super::ensure_unprivileged_gui()?;
    crate::cancel::Check::check(cancel.as_ref())?;
    card.validate()?;
    if let Some(settings) = &settings {
        settings.render()?;
    }
    ensure!(
        card.capacity
            >= image
                .data_start
                .checked_add(1024 * 1024)
                .context("reviewed image capacity overflow")?,
        "card is too small"
    );
    ensure!(
        card.capacity <= crate::media_policy::LARGE_TARGET_BYTES || large_target_acknowledged,
        "large card confirmation is required"
    );
    ensure!(
        allow_unmount,
        "explicit non-forced unmount consent is required"
    );
    let upload = Upload::open(image)?;
    let intent = upload.intent(
        image,
        card,
        settings,
        large_target_acknowledged,
        allow_unmount,
    );
    let owner = super::macos_operation::Installation::begin(cancel.as_ref())?;
    crate::native_client::transfer(image, intent, cancel, progress, upload, owner)
}
/// Desktop-worker backup entry. No archive path crosses the helper boundary;
/// the caller still owns cooperative publication after this stage returns.
pub fn stage_backup(
    card: Choice,
    output: &std::path::Path,
    large_target_acknowledged: bool,
    allow_unmount: bool,
    cancel: &crate::cancel::Token,
    progress: impl FnMut(crate::backup::Progress),
) -> Result<crate::backup::StagedBackup> {
    super::ensure_unprivileged_gui()?;
    cancel.check()?;
    card.validate()?;
    ensure!(
        card.capacity <= crate::media_policy::LARGE_TARGET_BYTES || large_target_acknowledged,
        "large card confirmation is required"
    );
    crate::backup::check_destination(output, card.capacity)?;
    let intent = crate::native_backup_stream::Intent {
        expected_bytes: card.capacity,
        card,
        large_target_acknowledged,
        allow_unmount,
    };
    let owner = super::macos_operation::Installation::begin(cancel)?;
    crate::native_backup_client::stage(intent, output, cancel, progress, owner)
}

/// Staged fresh eject operation. The GUI must retain its native capability gate
/// until installed lifecycle and actual media qualification are complete.
pub fn eject(
    card: Choice,
    large_target_acknowledged: bool,
    allow_unmount: bool,
    cancel: &crate::cancel::Token,
) -> Result<()> {
    cancel.check()?;
    super::ensure_unprivileged_gui()?;
    card.validate()?;
    ensure!(
        allow_unmount,
        "explicit non-forced unmount consent is required"
    );
    ensure!(
        card.capacity <= crate::media_policy::LARGE_TARGET_BYTES || large_target_acknowledged,
        "large card confirmation is required"
    );
    let intent = crate::native_eject_stream::Intent {
        card,
        large_target_acknowledged,
        allow_unmount,
    };
    let owner = super::macos_operation::Installation::begin(cancel)?;
    crate::native_eject_client::eject(intent, cancel, owner)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelled_adapter_never_requests_an_authorization_or_opens_media() {
        // Exercise the actual operation owner before its native preflight.
        let cancel = AtomicBool::new(true);
        assert!(crate::cancel::is_cancelled(
            &super::super::macos_operation::Installation::begin(&cancel)
                .err()
                .unwrap()
        ));
        let error = super::super::macos_operation::Installation::begin(&AtomicBool::new(false))
            .err()
            .unwrap();
        assert!(!crate::cancel::is_cancelled(&error));
        assert!(unsafe { create(-1) }.is_null());
        assert_eq!(unsafe { run(std::ptr::null_mut()) }, libc::EINVAL);
        unsafe {
            super::cancel(std::ptr::null_mut());
            release(std::ptr::null_mut());
        }
    }
    #[test]
    fn callback_transport_rejects_reuse_and_cleans_up_without_a_begin_intent() {
        use std::os::fd::IntoRawFd;
        let (socket, peer) = UnixStream::pair().unwrap();
        let raw = unsafe { create(socket.into_raw_fd()) };
        assert!(!raw.is_null());
        // Control loss, not a user message, wakes the quiet owned transport.
        unsafe {
            super::cancel(raw);
        }
        assert_eq!(unsafe { run(raw) }, libc::EIO);
        assert_eq!(unsafe { run(raw) }, libc::EIO);
        unsafe {
            release(raw);
        }
        drop(peer);
    }
}
