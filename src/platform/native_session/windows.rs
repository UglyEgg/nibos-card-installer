use super::pause;
use anyhow::{Result, ensure};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    mem,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle},
    },
    ptr,
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_NO_TOKEN, ERROR_PIPE_CONNECTED,
        ERROR_PIPE_LISTENING, ERROR_PIPE_NOT_CONNECTED, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
    },
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SE_KERNEL_OBJECT,
        },
        Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
        GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID, RevertToSelf, SECURITY_ATTRIBUTES,
        TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_READ_ATTRIBUTES, FILE_READ_DATA,
        FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, READ_CONTROL,
        SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, SYNCHRONIZE,
    },
    System::{
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, ImpersonateNamedPipeClient, PIPE_NOWAIT,
            PIPE_REJECT_REMOTE_CLIENTS, PeekNamedPipe, SetNamedPipeHandleState,
        },
        Threading::{GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken},
    },
};
fn wide(value: &str) -> Result<Vec<u16>> {
    ensure!(!value.contains('\0'), "invalid local endpoint");
    Ok(OsStr::new(value).encode_wide().chain(Some(0)).collect())
}
struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
struct Local(*mut core::ffi::c_void);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}
fn sid_string(sid: PSID) -> Result<String> {
    let mut text = ptr::null_mut();
    // SAFETY: SID comes from a successful native token/descriptor query; output is LocalAlloc-owned.
    ensure!(
        unsafe { ConvertSidToStringSidW(sid, &mut text) } != 0,
        "cannot inspect local principal"
    );
    let allocation = Local(text.cast());
    let mut length = 0;
    while length < 256 && unsafe { *text.add(length) } != 0 {
        length += 1;
    }
    ensure!(length < 256, "oversized local principal");
    let result = String::from_utf16(unsafe { std::slice::from_raw_parts(text, length) })?;
    drop(allocation);
    Ok(result)
}
fn token_user(token: HANDLE) -> Result<String> {
    let mut needed = 0;
    // SAFETY: null/zero call obtains required token buffer size only.
    unsafe {
        GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut needed);
    }
    ensure!(
        needed as usize >= mem::size_of::<TOKEN_USER>() && needed <= 65536,
        "invalid token buffer size"
    );
    let mut data = vec![0usize; (needed as usize).div_ceil(mem::size_of::<usize>())];
    // SAFETY: aligned, sufficiently sized output allocation remains alive through SID conversion.
    ensure!(
        unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                data.as_mut_ptr().cast(),
                needed,
                &mut needed,
            )
        } != 0,
        "cannot inspect local token"
    );
    let user = unsafe { &*data.as_ptr().cast::<TOKEN_USER>() };
    sid_string(user.User.Sid)
}
fn unimpersonated_thread() -> Result<()> {
    let mut raw = ptr::null_mut();
    // SAFETY: query only. Never discard or replace a caller-owned impersonation context.
    let ok = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut raw) };
    if ok != 0 {
        drop(Handle(raw));
        anyhow::bail!("local session requires an unimpersonated worker thread");
    }
    ensure!(
        io::Error::last_os_error().raw_os_error() == Some(ERROR_NO_TOKEN as i32),
        "cannot inspect worker security context"
    );
    Ok(())
}
fn current_user() -> Result<String> {
    let mut raw = ptr::null_mut();
    // SAFETY: read-only current-process token query, with owned result handle.
    ensure!(
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } != 0,
        "cannot inspect current principal"
    );
    let token = Handle(raw);
    token_user(token.0)
}
pub(super) fn random() -> Result<[u8; 32]> {
    let mut bytes = [0; 32];
    // SAFETY: native system RNG fills exact writable buffer; no provider handle needed.
    ensure!(
        unsafe {
            BCryptGenRandom(
                ptr::null_mut(),
                bytes.as_mut_ptr(),
                bytes.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        } == 0,
        "cannot generate session nonce"
    );
    Ok(bytes)
}
pub(super) struct Listener {
    file: File,
    endpoint: String,
    principal: String,
}
impl Listener {
    pub fn bind() -> Result<Self> {
        unimpersonated_thread()?;
        let principal = current_user()?;
        let nonce = random()?;
        let endpoint = format!(
            r"\\.\pipe\nibos-session-{}",
            nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
        );
        let name = wide(&endpoint)?;
        // Protected DACL grants only this user read/write/attributes/read-control/sync.
        // Deliberately omit FILE_CREATE_PIPE_INSTANCE (0x4), including for this user.
        let sddl = wide(&format!("O:{principal}D:P(A;;0x120183;;;{principal})"))?;
        let mut descriptor = ptr::null_mut();
        // SAFETY: terminated SDDL; descriptor is owned LocalAlloc memory until CreateNamedPipe copies it.
        ensure!(
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    1,
                    &mut descriptor,
                    ptr::null_mut(),
                )
            } != 0,
            "cannot prepare private pipe security"
        );
        let allocation = Local(descriptor);
        let attributes = SECURITY_ATTRIBUTES {
            nLength: mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let raw = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                8192,
                8192,
                0,
                &attributes,
            )
        };
        drop(allocation);
        ensure!(
            raw != INVALID_HANDLE_VALUE,
            "cannot create private pipe: {}",
            io::Error::last_os_error()
        );
        // SAFETY: transfer unique owned pipe handle to File; inheritance disabled above.
        let file = unsafe { File::from_raw_handle(raw) };
        Ok(Self {
            file,
            endpoint,
            principal,
        })
    }
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }
    pub fn accept(self, until: Instant) -> Result<Stream> {
        loop {
            // SAFETY: nonblocking server pipe handle; no overlapped operation or borrowed buffers.
            let ok = unsafe { ConnectNamedPipe(self.file.as_raw_handle(), ptr::null_mut()) };
            let error = io::Error::last_os_error();
            if ok != 0 || error.raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32) {
                break;
            }
            ensure!(
                error.raw_os_error() == Some(ERROR_PIPE_LISTENING as i32),
                "cannot accept private pipe: {error}"
            );
            pause(until)?;
        }
        Ok(Stream {
            file: self.file,
            principal: self.principal,
        })
    }
}
pub(super) struct Stream {
    file: File,
    principal: String,
}
impl Stream {
    pub fn connect(endpoint: &str, _until: Instant) -> Result<Self> {
        unimpersonated_thread()?;
        ensure!(
            endpoint.starts_with(r"\\.\pipe\nibos-session-")
                && endpoint.len() == r"\\.\pipe\nibos-session-".len() + 64
                && endpoint.as_bytes()[endpoint.len() - 64..]
                    .iter()
                    .all(u8::is_ascii_hexdigit),
            "invalid local session endpoint"
        );
        let name = wide(endpoint)?;
        let access = FILE_READ_DATA
            | FILE_WRITE_DATA
            | FILE_READ_ATTRIBUTES
            | FILE_WRITE_ATTRIBUTES
            | READ_CONTROL
            | SYNCHRONIZE;
        // SAFETY: fixed local pipe namespace, no inheritance, identification-only QoS prevents delegation.
        let raw = unsafe {
            CreateFileW(
                name.as_ptr(),
                access,
                0,
                ptr::null(),
                OPEN_EXISTING,
                SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                ptr::null_mut(),
            )
        };
        ensure!(
            raw != INVALID_HANDLE_VALUE,
            "cannot connect private pipe: {}",
            io::Error::last_os_error()
        );
        let file = unsafe { File::from_raw_handle(raw) };
        let mut owner = ptr::null_mut();
        let mut descriptor = ptr::null_mut();
        let status = unsafe {
            GetSecurityInfo(
                file.as_raw_handle(),
                SE_KERNEL_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        ensure!(status == 0, "cannot inspect pipe owner");
        let allocation = Local(descriptor);
        let principal = current_user()?;
        ensure!(sid_string(owner)? == principal, "foreign local pipe owner");
        drop(allocation);
        let mode = PIPE_NOWAIT;
        ensure!(
            unsafe {
                SetNamedPipeHandleState(file.as_raw_handle(), &mode, ptr::null(), ptr::null())
            } != 0,
            "cannot configure nonblocking pipe"
        );
        Ok(Self { file, principal })
    }
    pub fn authenticate_client(&self) -> Result<()> {
        unimpersonated_thread()?;
        // Read the handshake first: Windows impersonates the context of the last read message.
        ensure!(
            unsafe { ImpersonateNamedPipeClient(self.file.as_raw_handle()) } != 0,
            "cannot authenticate pipe client"
        );
        struct Revert;
        impl Drop for Revert {
            fn drop(&mut self) {
                // Continuing with an unexpected impersonation context is unsafe, even on error paths.
                if unsafe { RevertToSelf() } == 0 {
                    std::process::abort();
                }
            }
        }
        let revert = Revert;
        let mut raw = ptr::null_mut();
        ensure!(
            unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut raw) } != 0,
            "cannot inspect pipe client token"
        );
        let token = Handle(raw);
        let principal = token_user(token.0)?;
        drop(token);
        drop(revert);
        ensure!(principal == self.principal, "foreign local pipe client");
        Ok(())
    }
}
impl Read for Stream {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let mut available = 0;
        let ok = unsafe {
            PeekNamedPipe(
                self.file.as_raw_handle(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                &mut available,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            let e = io::Error::last_os_error();
            return match e.raw_os_error().map(|c| c as u32) {
                Some(ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED) => Ok(0),
                _ => Err(e),
            };
        }
        if available == 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.file.read(bytes)
    }
}
impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self.file.write(bytes) {
            Err(e) if e.raw_os_error() == Some(ERROR_NO_DATA as i32) => {
                Err(io::ErrorKind::WouldBlock.into())
            }
            result => result,
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
