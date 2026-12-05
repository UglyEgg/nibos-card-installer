//! Unix file/pipe primitives shared by Linux and macOS; no card operations here.
use anyhow::{Context, Result, ensure};
use std::{
    ffi::CString,
    fs::{File, OpenOptions},
    io,
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    },
    path::Path,
};

pub fn open_regular(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    ensure!(file.metadata()?.is_file(), "input is not a regular file");
    Ok(file)
}
pub fn available_space(path: &Path) -> Result<u64> {
    let path =
        CString::new(path.as_os_str().as_bytes()).context("invalid backup destination path")?;
    let mut data = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: terminated path and writable output of the exact platform ABI type.
    ensure!(
        unsafe { libc::statvfs(path.as_ptr(), data.as_mut_ptr()) } == 0,
        "cannot check backup destination capacity"
    );
    // SAFETY: successful statvfs initialized the structure.
    let data = unsafe { data.assume_init() };
    #[allow(clippy::unnecessary_cast)]
    Ok((data.f_bavail as u64).saturating_mul(data.f_frsize as u64))
}
pub fn ensure_unprivileged_gui() -> Result<()> {
    // SAFETY: read-only process credential query.
    ensure!(
        unsafe { libc::geteuid() } != 0,
        "run the desktop app as your normal user; only the card helper may be elevated"
    );
    Ok(())
}
pub trait PipeRead {
    fn wait_readable(&self) -> io::Result<bool>;
}
impl<T: AsRawFd> PipeRead for T {
    fn wait_readable(&self) -> io::Result<bool> {
        let mut fd = libc::pollfd {
            fd: self.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one live borrowed descriptor and bounded stack pollfd.
        let ready = unsafe { libc::poll(&mut fd, 1, 100) };
        if ready < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(ready > 0)
        }
    }
}
