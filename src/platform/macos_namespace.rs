//! Read-only installed namespace ownership. Never code identity or card authority.
use anyhow::{Context, Result, ensure};
use std::{ffi::c_void, io, ptr::NonNull};
unsafe extern "C" {
    fn nibos_macos_namespace_open(owner: *mut *mut c_void) -> i32;
    fn nibos_macos_namespace_revalidate(owner: *mut c_void) -> i32;
    fn nibos_macos_namespace_release(owner: *mut c_void) -> i32;
}
fn check(code: i32) -> Result<()> {
    ensure!(code == 0, io::Error::from_raw_os_error(code));
    Ok(())
}
/// Only the fixed protected namespace can be opened. No caller path, code pin,
/// raw descriptor, Clone, serialization or cross-thread ownership is exposed.
pub struct InstalledNamespace(Option<NonNull<c_void>>);
impl InstalledNamespace {
    pub fn open() -> Result<Self> {
        let mut raw = std::ptr::null_mut();
        // SAFETY: initialized unique output; native code uses only fixed directories.
        check(unsafe { nibos_macos_namespace_open(&mut raw) })
            .context("inspect administrator-installed application namespace")?;
        Ok(Self(Some(
            NonNull::new(raw).context("missing installed namespace handle")?,
        )))
    }
    pub fn revalidate(&self) -> Result<()> {
        let owner = self.0.context("namespace already closed")?;
        // SAFETY: live retained directory owner; read-only metadata checks.
        check(unsafe { nibos_macos_namespace_revalidate(owner.as_ptr()) })
    }
    pub fn release(mut self) -> Result<()> {
        let owner = self.0.take().context("namespace already closed")?;
        // SAFETY: consume the unique owner once; close only its own directory FDs.
        check(unsafe { nibos_macos_namespace_release(owner.as_ptr()) })
    }
}
impl Drop for InstalledNamespace {
    fn drop(&mut self) {
        if let Some(owner) = self.0.take() {
            // SAFETY: same uniquely held owner, fallback cleanup on early return.
            let _ = unsafe { nibos_macos_namespace_release(owner.as_ptr()) };
        }
    }
}
