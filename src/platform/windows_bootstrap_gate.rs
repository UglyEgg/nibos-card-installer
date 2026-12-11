//! One-shot lifecycle gate only. Its random name grants no file or device authority.
use std::{
    io, mem,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, LocalFree, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Security::{
        Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
        Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
        SECURITY_ATTRIBUTES,
    },
    System::Threading::{
        CREATE_EVENT_MANUAL_RESET, CreateEventExW, EVENT_MODIFY_STATE, OpenEventW, SetEvent,
        WaitForSingleObject,
    },
};
const SYNCHRONIZE: u32 = 0x0010_0000;
fn name(nonce: &str) -> io::Result<Vec<u16>> {
    if nonce.len() != 64
        || !nonce
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid bootstrap nonce",
        ));
    }
    Ok(format!("Local\\nibos-bootstrap-{nonce}\0")
        .encode_utf16()
        .collect())
}
pub struct Controller {
    event: OwnedHandle,
    nonce: String,
}
impl Controller {
    pub fn new() -> io::Result<Self> {
        let mut bytes = [0_u8; 32];
        // SAFETY: fixed writable nonce buffer and the system-preferred RNG.
        if unsafe {
            BCryptGenRandom(
                ptr::null_mut(),
                bytes.as_mut_ptr(),
                32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        } < 0
        {
            return Err(io::Error::other("cannot generate bootstrap nonce"));
        }
        Self::create(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }
    fn create(nonce: String) -> io::Result<Self> {
        let name = name(&nonce)?;
        // Owner retains control; SYSTEM/administrators may wait, not signal.
        // No inherited grants or caller-provided descriptor/namespace.
        let sddl: Vec<_> = "D:P(A;;0x001F0003;;;OW)(A;;0x00100000;;;SY)(A;;0x00100000;;;BA)\0"
            .encode_utf16()
            .collect();
        let mut descriptor = ptr::null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        struct Local(*mut core::ffi::c_void);
        impl Drop for Local {
            fn drop(&mut self) {
                unsafe {
                    LocalFree(self.0);
                }
            }
        }
        let _allocation = Local(descriptor);
        let attributes = SECURITY_ATTRIBUTES {
            nLength: mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        // SAFETY: live descriptor/name; request only state modification and waiting.
        let raw = unsafe {
            CreateEventExW(
                &attributes,
                name.as_ptr(),
                CREATE_EVENT_MANUAL_RESET,
                EVENT_MODIFY_STATE | SYNCHRONIZE,
            )
        };
        let error = unsafe { GetLastError() };
        if raw.is_null() {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        let event = unsafe { OwnedHandle::from_raw_handle(raw) };
        if error == ERROR_ALREADY_EXISTS {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "bootstrap gate collision",
            ));
        }
        Ok(Self { event, nonce })
    }
    pub fn nonce(&self) -> &str {
        &self.nonce
    }
    pub fn release(&self) -> io::Result<()> {
        if unsafe { SetEvent(self.event.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

pub fn wait(nonce: &str) -> io::Result<()> {
    wait_for(nonce, 15_000)
}
fn wait_for(nonce: &str, timeout: u32) -> io::Result<()> {
    let name = name(nonce)?;
    // A child only opens an existing event with wait rights; it never creates one.
    let raw = unsafe { OpenEventW(SYNCHRONIZE, 0, name.as_ptr()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let event = unsafe { OwnedHandle::from_raw_handle(raw) };
    match unsafe { WaitForSingleObject(event.as_raw_handle(), timeout) } {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_TIMEOUT => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "bootstrap controller did not release child",
        )),
        _ => Err(io::Error::last_os_error()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_gate_requires_release_rejects_collisions_and_disappears_with_owner() {
        let gate = Controller::new().unwrap();
        assert_eq!(
            wait_for(gate.nonce(), 10).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert_eq!(
            Controller::create(gate.nonce().into())
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        let nonce = gate.nonce().to_owned();
        gate.release().unwrap();
        wait_for(&nonce, 10).unwrap();
        drop(gate);
        assert!(wait_for(&nonce, 10).is_err());
    }
    #[test]
    fn namespace_and_argument_injection_never_reach_an_os_open() {
        for nonce in [
            "",
            "Global\\other",
            &"a".repeat(63),
            &"A".repeat(64),
            &"g".repeat(64),
        ] {
            assert!(name(nonce).is_err());
        }
    }
}
