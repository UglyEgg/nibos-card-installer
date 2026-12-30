//! One authenticated XPC operation, not a reusable privilege or a card handle.
use super::macos_authorization::Authorization;
use crate::{cancel, native_unix::AnonymousStream};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::c_void,
    io,
    os::{fd::FromRawFd, unix::net::UnixStream},
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
#[repr(C)]
struct Monitor {
    context: *const c_void,
    lost: unsafe extern "C" fn(*const c_void),
    release: unsafe extern "C" fn(*const c_void),
}
unsafe extern "C" {
    fn nibos_macos_operation_preflight() -> i32;
    fn nibos_macos_operation_begin(
        form: *const u8,
        length: usize,
        monitor: Monitor,
        owner: *mut *mut c_void,
        descriptor: *mut i32,
    ) -> i32;
    fn nibos_macos_operation_activate(owner: *mut c_void) -> i32;
    fn nibos_macos_operation_finish(owner: *mut c_void) -> i32;
    fn nibos_macos_operation_abandon(owner: *mut c_void);
}
fn check(code: i32) -> Result<()> {
    ensure!(code == 0, io::Error::from_raw_os_error(code));
    Ok(())
}
unsafe extern "C" fn lost(raw: *const c_void) {
    // SAFETY: C retains this Arc reference until its monitor release callback;
    // the native owner serializes loss and release. No reentry or panic here.
    unsafe { &*raw.cast::<AtomicBool>() }.store(true, Ordering::SeqCst);
}
unsafe extern "C" fn release(raw: *const c_void) {
    // SAFETY: exactly the one Arc::into_raw reference consumed by begin on every
    // return path. Native late callbacks contain no Rust owner pointer.
    drop(unsafe { Arc::from_raw(raw.cast::<AtomicBool>()) });
}
/// Non-Send/non-Sync, one owned connection and right through operation cleanup.
/// Creation belongs on the operation worker after explicit review, never startup.
pub struct Installation {
    owner: Option<NonNull<c_void>>,
    channel: Option<AnonymousStream>,
    authorization: Option<Authorization>,
}
impl Installation {
    pub fn begin(cancelled: &AtomicBool) -> Result<Self> {
        super::ensure_unprivileged_gui()?;
        cancel::Check::check(cancelled)?;
        // SAFETY: read-only fixed installed-code checks. Fail before an OS dialog
        // when the running app or installed counterpart cannot be trusted.
        check(unsafe { nibos_macos_operation_preflight() })
            .context("verify installed application before authorization")?;
        let authorization = Authorization::request(&cancel::Token::default())?;
        if cancelled.load(Ordering::SeqCst) {
            authorization
                .release()
                .context("revoke cancelled authorization")?;
            return Err(cancel::Cancelled.into());
        }
        let peer_lost = Arc::new(AtomicBool::new(false));
        let monitor = Monitor {
            context: Arc::into_raw(peer_lost.clone()).cast(),
            lost,
            release,
        };
        let mut raw = std::ptr::null_mut();
        let mut fd = -1;
        // SAFETY: exact opaque form, initialized outputs and one monitor reference
        // transferred on every return path. No path or command reaches root.
        check(unsafe {
            nibos_macos_operation_begin(
                authorization.external_form().as_ptr(),
                authorization.external_form().len(),
                monitor,
                &mut raw,
                &mut fd,
            )
        })
        .context("open authenticated helper operation")?;
        let mut result = Self {
            owner: NonNull::new(raw),
            channel: None,
            authorization: Some(authorization),
        };
        // SAFETY: a nonnegative result is this bridge's unique transferred FD.
        // Bind it before validating the rest of the foreign result.
        let socket = (fd >= 0).then(|| unsafe { UnixStream::from_raw_fd(fd) });
        ensure!(result.owner.is_some(), "operation returned no owner");
        let socket = socket.context("operation returned no owned stream")?;
        result.channel = Some(AnonymousStream::from_operation_stream(socket, peer_lost)?);
        cancel::Check::check(cancelled)?;
        // SAFETY: live unique native session. The helper retires its publication
        // alias only after this receiver owns and has validated the byte endpoint.
        check(unsafe { nibos_macos_operation_activate(raw) })
            .context("activate the owned helper operation")?;
        Ok(result)
    }
    pub fn channel(&mut self) -> Result<AnonymousStream> {
        self.channel
            .take()
            .context("operation channel already transferred")
    }
    pub fn finish(mut self) -> Result<()> {
        ensure!(
            self.channel.is_none(),
            "operation channel was not transferred"
        );
        let owner = self
            .owner
            .take()
            .context("operation owner already consumed")?;
        // SAFETY: consume exactly this owner; completion waits for its worker's
        // cleanup. The controller drops all data aliases before invoking finish.
        let operation = check(unsafe { nibos_macos_operation_finish(owner.as_ptr()) })
            .context("finish the owned helper operation");
        let authorization = self
            .authorization
            .take()
            .context("missing operation authorization")?
            .release();
        match (operation, authorization) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
            (Err(error), Err(cleanup)) => {
                Err(error.context(format!("authorization cleanup also failed: {cleanup}")))
            }
        }
    }
}
impl Drop for Installation {
    fn drop(&mut self) {
        // Close our data endpoint before control loss. The native helper retains
        // its claimed right and worker until cooperative cancellation and cleanup.
        drop(self.channel.take());
        if let Some(owner) = self.owner.take() {
            // SAFETY: consume this unique session once. No writer is killed and
            // no card FD is closed from the control callback.
            unsafe { nibos_macos_operation_abandon(owner.as_ptr()) };
        }
    }
}
impl crate::native_client::OperationOwner for Installation {
    type Connection = AnonymousStream;
    fn channel(&mut self) -> Result<Self::Connection> {
        Self::channel(self)
    }
    fn finish(self) -> Result<()> {
        Self::finish(self)
    }
}
