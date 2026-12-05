//! Windows regular-file and process-pipe primitives. Physical card access is disabled.
use anyhow::{Result, ensure};
use std::{
    fs::{File, OpenOptions},
    io, mem,
    os::windows::{ffi::OsStrExt, io::AsRawHandle},
    path::{Component, Path, Prefix},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED},
    Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
    Storage::FileSystem::{FILE_TYPE_DISK, GetDiskFreeSpaceExW, GetFileType},
    System::{
        Pipes::PeekNamedPipe,
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

pub fn open_regular(path: &Path) -> Result<File> {
    if let Some(Component::Prefix(prefix)) = path.components().next() {
        ensure!(
            !matches!(prefix.kind(), Prefix::DeviceNS(_) | Prefix::Verbatim(_)),
            "device namespaces cannot be image/checksum inputs"
        );
    }
    let file = OpenOptions::new().read(true).open(path)?;
    // SAFETY: GetFileType borrows the live file handle. Reject pipes/consoles before any read.
    ensure!(
        unsafe { GetFileType(file.as_raw_handle()) } == FILE_TYPE_DISK
            && file.metadata()?.is_file(),
        "input is not a regular file"
    );
    Ok(file)
}
pub fn available_space(path: &Path) -> Result<u64> {
    let mut path: Vec<u16> = path.as_os_str().encode_wide().collect();
    ensure!(!path.contains(&0), "invalid backup destination path");
    path.push(0);
    let mut bytes = 0;
    // SAFETY: terminated UTF-16 path, writable u64 result, optional outputs are null.
    ensure!(
        unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut bytes, ptr::null_mut(), ptr::null_mut()) }
            != 0,
        "cannot check backup destination capacity: {}",
        io::Error::last_os_error()
    );
    Ok(bytes)
}
pub fn ensure_unprivileged_gui() -> Result<()> {
    let mut token = ptr::null_mut();
    // SAFETY: current-process pseudo handle is valid; output receives an owned token handle.
    ensure!(
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } != 0,
        "cannot inspect GUI process token: {}",
        io::Error::last_os_error()
    );
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0;
    // SAFETY: correctly sized initialized TOKEN_ELEVATION and output length.
    let result = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            &mut elevation as *mut _ as *mut _,
            mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )
    };
    let error = io::Error::last_os_error();
    // SAFETY: token is the owned non-null handle returned above.
    unsafe {
        CloseHandle(token);
    }
    ensure!(
        result != 0 && size as usize == mem::size_of::<TOKEN_ELEVATION>(),
        "cannot inspect GUI elevation: {error}"
    );
    ensure!(
        elevation.TokenIsElevated == 0,
        "run the desktop app as your normal user; only the card helper may be elevated"
    );
    Ok(())
}
pub trait PipeRead {
    fn wait_readable(&self) -> io::Result<bool>;
}
impl<T: AsRawHandle> PipeRead for T {
    fn wait_readable(&self) -> io::Result<bool> {
        let mut available = 0;
        // SAFETY: live borrowed pipe handle; optional buffer/output pointers are null.
        let ok = unsafe {
            PeekNamedPipe(
                self.as_raw_handle(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                &mut available,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            let error = io::Error::last_os_error();
            return match error.raw_os_error().map(|n| n as u32) {
                Some(ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED) => Ok(true),
                _ => Err(error),
            };
        }
        if available > 0 {
            return Ok(true);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        Ok(false)
    }
}
