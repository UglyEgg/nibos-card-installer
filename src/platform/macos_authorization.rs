//! One-operation administrator right, not caller identity or device authority.
//! The authenticated operation owner must retain this ticket through cleanup.
use crate::cancel;
use anyhow::{Context, Result, ensure};
use std::{ffi::c_void, io, ptr::NonNull};

const FORM_BYTES: usize = 32;
unsafe extern "C" {
    fn nibos_macos_authorization_request(
        ticket: *mut *mut c_void,
        form: *mut u8,
        length: usize,
    ) -> i32;
    fn nibos_macos_authorization_claim(
        ticket: *mut *mut c_void,
        form: *const u8,
        length: usize,
    ) -> i32;
    fn nibos_macos_authorization_release(ticket: *mut c_void) -> i32;
}
fn check(code: i32) -> Result<()> {
    if code == libc::ECANCELED {
        return Err(cancel::Cancelled.into());
    }
    ensure!(code == 0, io::Error::from_raw_os_error(code));
    Ok(())
}
struct Ticket(Option<NonNull<c_void>>);
impl Ticket {
    fn new(raw: *mut c_void) -> Result<Self> {
        Ok(Self(Some(
            NonNull::new(raw).context("authorization returned no ticket")?,
        )))
    }
    fn release(mut self) -> Result<()> {
        let ticket = self.0.take().context("authorization already released")?;
        // SAFETY: one owned AuthorizationRef, consumed once; no caller pointer.
        check(unsafe { nibos_macos_authorization_release(ticket.as_ptr()) })
            .context("revoke operation authorization")
    }
}
impl Drop for Ticket {
    fn drop(&mut self) {
        if let Some(ticket) = self.0.take() {
            // SAFETY: fallback revocation of the same uniquely held reference.
            let _ = unsafe { nibos_macos_authorization_release(ticket.as_ptr()) };
        }
    }
}
/// Not Clone, Debug, serializable, Send or Sync. Opaque token bytes must travel
/// only through authenticated IPC, never argv, environment, diagnostics or files.
pub struct Authorization {
    ticket: Option<Ticket>,
    form: [u8; FORM_BYTES],
}
impl Authorization {
    /// May wait for the OS dialog. Cancellation waits for that owned request to
    /// return, then revokes its right; it never claims to dismiss the dialog.
    pub fn request(cancel: &impl cancel::Check) -> Result<Self> {
        cancel.check()?;
        let mut result = Self {
            ticket: None,
            form: [0; FORM_BYTES],
        };
        let mut raw = std::ptr::null_mut();
        // SAFETY: exact writable form and initialized single-owner output.
        check(unsafe {
            nibos_macos_authorization_request(&mut raw, result.form.as_mut_ptr(), FORM_BYTES)
        })?;
        result.ticket = Some(Ticket::new(raw)?);
        if let Err(cancelled) = cancel.check() {
            result
                .release()
                .context("authorization cleanup after cancellation")?;
            return Err(cancelled);
        }
        Ok(result)
    }
    pub fn external_form(&self) -> &[u8; FORM_BYTES] {
        &self.form
    }
    pub fn release(mut self) -> Result<()> {
        self.ticket
            .take()
            .context("authorization already released")?
            .release()
    }
}
impl Drop for Authorization {
    fn drop(&mut self) {
        for byte in &mut self.form {
            // SAFETY: live uniquely borrowed token storage; prevent elided wiping.
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
    }
}
/// Validates only an existing administrator right, after caller authentication.
/// It cannot extend rights, display UI or choose media. The operation owner must
/// separately bind it to the authenticated connection and one admitted operation.
pub struct Claim(Ticket);
impl Claim {
    pub fn from_external_form(form: &[u8], cancel: &cancel::Token) -> Result<Self> {
        cancel.check()?;
        ensure!(
            form.len() == FORM_BYTES,
            "invalid operation authorization form length"
        );
        let mut raw = std::ptr::null_mut();
        // SAFETY: exact input length and initialized single-owner output.
        check(unsafe { nibos_macos_authorization_claim(&mut raw, form.as_ptr(), form.len()) })?;
        let result = Self(Ticket::new(raw)?);
        if cancel.is_requested() {
            result
                .release()
                .context("authorization cleanup after cancellation")?;
            return Err(cancel::Cancelled.into());
        }
        Ok(result)
    }
    pub fn release(self) -> Result<()> {
        self.0.release()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn atomic_precancellation_cannot_request_a_right() {
        let cancelled = std::sync::atomic::AtomicBool::new(true);
        let error = match Authorization::request(&cancelled) {
            Err(error) => error,
            Ok(_) => panic!("cancelled request returned an authorization"),
        };
        assert!(cancel::is_cancelled(&error));
    }
    #[test]
    fn precancellation_and_invalid_forms_cannot_request_rights() {
        let token = cancel::Token::default();
        token.request();
        assert!(cancel::is_cancelled(
            &Authorization::request(&token).err().unwrap()
        ));
        for length in [0, 1, 31, 32, 33] {
            assert!(cancel::is_cancelled(
                &Claim::from_external_form(&vec![0; length], &token)
                    .err()
                    .unwrap()
            ));
        }
        let active = cancel::Token::default();
        for length in [0, 1, 31, 33] {
            assert!(Claim::from_external_form(&vec![0; length], &active).is_err());
        }
        // Ordinary test runners are not the helper. No rights or UI is requested.
        if unsafe { libc::geteuid() } != 0 {
            assert!(Claim::from_external_form(&[0; FORM_BYTES], &active).is_err());
        }
    }
}
