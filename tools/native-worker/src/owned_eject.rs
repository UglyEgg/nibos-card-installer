//! The parent-created 64 MiB virtual medium arrives on stdin. This terminal test
//! owns that inherited handle and waits for parent closure. Mac preparation then
//! opens the same registry-bound disk exclusively under its retained claim, using
//! the actual prepared-data constructor. No caller pathname is accepted. This is
//! not production admission or an installer command.
use std::{
    fs::File,
    io::{self, Read},
};
#[cfg(target_os = "macos")]
fn take_stdin() -> io::Result<File> {
    use std::os::fd::FromRawFd;
    // SAFETY: this fixed mode exclusively consumes inherited stdin. No Rust
    // Stdin object is created and descriptor zero is never used again.
    Ok(unsafe { File::from_raw_fd(libc::STDIN_FILENO) })
}
#[cfg(windows)]
fn take_stdin() -> io::Result<File> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::Console::{GetStdHandle, STD_INPUT_HANDLE},
    };
    // SAFETY: this fixed mode owns the child's inherited standard input handle;
    // it creates no Rust Stdin object and never uses that standard handle again.
    let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::other("missing inherited scratch capability"));
    }
    Ok(unsafe { File::from_raw_handle(handle) })
}
#[cfg(target_os = "macos")]
fn take_gate() -> io::Result<File> {
    use std::os::fd::FromRawFd;
    let fd = std::env::var("NIBOS_TEST_PREPARATION_GATE")
        .ok()
        .and_then(|s| s.parse::<i32>().ok())
        .filter(|fd| *fd >= 3)
        .ok_or_else(|| io::Error::other("missing inherited eject gate"))?;
    let mut metadata = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstat initializes the output on success before it is read.
    if unsafe { libc::fstat(fd, metadata.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let metadata = unsafe { metadata.assume_init() };
    if metadata.st_mode & libc::S_IFMT != libc::S_IFIFO {
        return Err(io::Error::other("eject gate must be a pipe"));
    }
    // SAFETY: parent transfers this distinct inherited pipe descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}
#[cfg(windows)]
fn take_gate() -> io::Result<File> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType},
        System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
    };
    let value = std::env::var("NIBOS_TEST_PREPARATION_GATE")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|n| *n != 0)
        .ok_or_else(|| io::Error::other("missing inherited eject gate"))?;
    let handle = value as windows_sys::Win32::Foundation::HANDLE;
    // SAFETY: inspect only inherited handles. Reject standard streams so an
    // owned File cannot alias the scratch capability or the output channels.
    if handle == INVALID_HANDLE_VALUE
        || [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .iter()
            .any(|kind| unsafe { GetStdHandle(*kind) } == handle)
        || unsafe { GetFileType(handle) } != FILE_TYPE_PIPE
    {
        return Err(io::Error::other(
            "eject gate must be a distinct inherited pipe",
        ));
    }
    Ok(unsafe { File::from_raw_handle(handle) })
}
pub(super) fn run() -> io::Result<serde_json::Value> {
    let file = take_stdin()?;
    let mut gate = take_gate()?;
    let mut marker = [0];
    gate.read_exact(&mut marker)?;
    if marker != [b'C'] || gate.read(&mut [0])? != 0 {
        return Err(io::Error::other(
            "parent did not close the preparation capability",
        ));
    }
    drop(gate);
    #[cfg(target_os = "macos")]
    let result = (|| {
        let (name, registry) = crate::native_io::macos_binding::identity(&file, super::SIZE, None)?;
        let claim = crate::macos_claim::Claim::acquire(
            &file,
            super::SIZE,
            registry,
            true,
            crate::cancel::Token::default(),
        )?;
        drop(file); // Parent and actor clones are already closed as well.
        crate::macos_claimed_io::ClaimedIo::open_prepared(
            &name,
            super::SIZE,
            registry,
            crate::macos_claimed_io::DataAccess::ReadOnly,
            claim,
        )?
        .eject()
    })();
    #[cfg(windows)]
    let result = crate::native_io::NativeFile::from_opened(file, super::SIZE)?.eject();
    let error_detail = result
        .as_ref()
        .err()
        .map(|error| error.to_string().chars().take(256).collect::<String>());
    Ok(
        serde_json::json!({"owned_virtual_bytes":super::SIZE,"terminal_capability_consumed":true,
        "eject_succeeded":result.is_ok(),"os_error":result.err().and_then(|e|e.raw_os_error()),"error_detail":error_detail,"raw_bytes_written":0,
        "production_admission_tested":false,"physical_reader_qualified":false}),
    )
}
