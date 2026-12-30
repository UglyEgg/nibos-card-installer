//! Process-bound Windows bootstrap channel. Separate from the same-user file session.
//! No file/device path, handle number or operation dispatcher is accepted.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs::File,
    io::{self, Read, Write},
    mem,
    os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle},
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING,
        ERROR_PIPE_NOT_CONNECTED, FILETIME, INVALID_HANDLE_VALUE, LocalFree, WAIT_TIMEOUT,
    },
    Security::{
        Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
        Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
        SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_READ_ATTRIBUTES, FILE_READ_DATA,
        FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, READ_CONTROL,
        SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, SYNCHRONIZE,
    },
    System::{
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId,
            GetNamedPipeServerProcessId, PIPE_NOWAIT, PIPE_REJECT_REMOTE_CLIENTS, PeekNamedPipe,
            SetNamedPipeHandleState,
        },
        Threading::{
            GetProcessId, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            WaitForSingleObject,
        },
    },
};
const MAX_FRAME: usize = 4096;
const OPERATION_FRAME: usize = 128 * 1024;
const SEND_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

struct SendBudget {
    timeout: Duration,
    until: Instant,
}
impl SendBudget {
    fn new(timeout: Duration) -> Result<Self> {
        ensure!(
            !timeout.is_zero() && timeout <= SEND_IDLE_TIMEOUT,
            "invalid control send idle budget"
        );
        Ok(Self {
            timeout,
            until: Instant::now() + timeout,
        })
    }
    fn check(&self) -> Result<()> {
        if Instant::now() >= self.until {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "control output stalled").into());
        }
        Ok(())
    }
    fn progressed(&mut self) {
        self.until = Instant::now() + self.timeout;
    }
}
fn deadline(timeout: Duration, maximum: u64) -> Result<Instant> {
    ensure!(
        !timeout.is_zero() && timeout <= Duration::from_secs(maximum),
        "invalid control session lifetime"
    );
    Instant::now()
        .checked_add(timeout)
        .context("control deadline overflow")
}
fn pause(until: Instant) -> Result<()> {
    ensure!(Instant::now() < until, "control session deadline expired");
    std::thread::sleep(Duration::from_millis(5));
    Ok(())
}
fn pipe_name(nonce: &str) -> Result<Vec<u16>> {
    ensure!(
        nonce.len() == 64
            && nonce
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
        "invalid control nonce"
    );
    Ok(format!("\\\\.\\pipe\\nibos-control-{nonce}\0")
        .encode_utf16()
        .collect())
}
fn live(process: &OwnedHandle) -> Result<()> {
    ensure!(
        unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } == WAIT_TIMEOUT,
        "control peer exited or cannot be observed"
    );
    Ok(())
}

/// Bind the controller PID to the original launch instance before a delayed UAC return.
pub fn creation_time(process: BorrowedHandle<'_>) -> Result<u64> {
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    ensure!(
        unsafe {
            GetProcessTimes(
                process.as_raw_handle(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
        } != 0,
        "cannot inspect control peer creation time"
    );
    let value = ((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64;
    ensure!(value != 0, "missing control peer creation time");
    Ok(value)
}

pub struct Listener {
    file: File,
    nonce: String,
}
impl Listener {
    pub fn bind() -> Result<Self> {
        let mut bytes = [0u8; 32];
        ensure!(
            unsafe {
                BCryptGenRandom(
                    ptr::null_mut(),
                    bytes.as_mut_ptr(),
                    32,
                    BCRYPT_USE_SYSTEM_PREFERRED_RNG,
                )
            } == 0,
            "cannot generate control nonce"
        );
        let nonce = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let name = pipe_name(&nonce)?;
        // Only the owner and administrative principals may transfer bytes. Omit
        // FILE_CREATE_PIPE_INSTANCE; PID binding below remains mandatory for all SIDs.
        let sddl: Vec<_> = "D:P(A;;0x120183;;;OW)(A;;0x120183;;;BA)(A;;0x120183;;;SY)\0"
            .encode_utf16()
            .collect();
        let mut descriptor = ptr::null_mut();
        ensure!(
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    1,
                    &mut descriptor,
                    ptr::null_mut(),
                )
            } != 0,
            "cannot construct control pipe DACL"
        );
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
        ensure!(
            raw != INVALID_HANDLE_VALUE,
            "cannot create control pipe: {}",
            io::Error::last_os_error()
        );
        Ok(Self {
            file: unsafe { File::from_raw_handle(raw) },
            nonce,
        })
    }
    pub fn nonce(&self) -> &str {
        &self.nonce
    }
    /// `child` must be the retained OS-returned launch handle, never an IPC PID.
    pub fn accept(self, child: BorrowedHandle<'_>, timeout: Duration) -> Result<Endpoint> {
        self.accept_inner(child, timeout, false)
    }
    pub fn accept_operation(self, child: BorrowedHandle<'_>) -> Result<Endpoint> {
        let mut endpoint = self.accept_inner(child, Duration::from_secs(10), true)?;
        endpoint.until = deadline(Duration::from_secs(7200), 7200)?;
        Ok(endpoint)
    }
    fn accept_inner(
        self,
        child: BorrowedHandle<'_>,
        timeout: Duration,
        operation: bool,
    ) -> Result<Endpoint> {
        let until = deadline(timeout, if operation { 7200 } else { 60 })?;
        let peer = child.try_clone_to_owned()?;
        live(&peer)?;
        loop {
            let ok = unsafe { ConnectNamedPipe(self.file.as_raw_handle(), ptr::null_mut()) };
            let error = io::Error::last_os_error();
            if ok != 0 || error.raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32) {
                break;
            }
            ensure!(
                error.raw_os_error() == Some(ERROR_PIPE_LISTENING as i32),
                "control accept failed: {error}"
            );
            live(&peer)?;
            pause(until)?;
        }
        let mut pid = 0;
        ensure!(
            unsafe { GetNamedPipeClientProcessId(self.file.as_raw_handle(), &mut pid) } != 0
                && pid != 0
                && pid == unsafe { GetProcessId(peer.as_raw_handle()) },
            "control client is not the launched process"
        );
        live(&peer)?;
        Ok(Endpoint {
            file: self.file,
            peer,
            until,
            valid: true,
            max_frame: if operation {
                OPERATION_FRAME
            } else {
                MAX_FRAME
            },
            stop: None,
        })
    }
}

/// Owns a nonblocking pipe and a retained process object. Nothing is cloneable or
/// serializable; every read/write checks the same process is still alive.
pub struct Endpoint {
    file: File,
    peer: OwnedHandle,
    until: Instant,
    valid: bool,
    max_frame: usize,
    stop: Option<Arc<AtomicBool>>,
}
impl Endpoint {
    pub fn connect(
        nonce: &str,
        controller_pid: u32,
        controller_created: u64,
        timeout: Duration,
    ) -> Result<Self> {
        Self::connect_inner(nonce, controller_pid, controller_created, timeout, false)
    }
    pub fn connect_operation(
        nonce: &str,
        controller_pid: u32,
        controller_created: u64,
    ) -> Result<Self> {
        Self::connect_inner(
            nonce,
            controller_pid,
            controller_created,
            Duration::from_secs(7200),
            true,
        )
    }
    fn connect_inner(
        nonce: &str,
        controller_pid: u32,
        controller_created: u64,
        timeout: Duration,
        operation: bool,
    ) -> Result<Self> {
        let name = pipe_name(nonce)?;
        let until = deadline(timeout, if operation { 7200 } else { 60 })?;
        ensure!(controller_pid != 0, "invalid controller process");
        let raw = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE,
                0,
                controller_pid,
            )
        };
        ensure!(
            !raw.is_null(),
            "cannot retain controller process: {}",
            io::Error::last_os_error()
        );
        let peer = unsafe { OwnedHandle::from_raw_handle(raw) };
        live(&peer)?;
        use std::os::windows::io::AsHandle;
        ensure!(
            creation_time(peer.as_handle())? == controller_created,
            "control process instance changed"
        );
        let access = FILE_READ_DATA
            | FILE_WRITE_DATA
            | FILE_READ_ATTRIBUTES
            | FILE_WRITE_ATTRIBUTES
            | READ_CONTROL
            | SYNCHRONIZE;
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
            "cannot open fixed local control pipe: {}",
            io::Error::last_os_error()
        );
        let file = unsafe { File::from_raw_handle(raw) };
        let mut pid = 0;
        ensure!(
            unsafe { GetNamedPipeServerProcessId(file.as_raw_handle(), &mut pid) } != 0
                && pid == controller_pid
                && pid == unsafe { GetProcessId(peer.as_raw_handle()) },
            "control server is not the retained controller"
        );
        live(&peer)?;
        let mode = PIPE_NOWAIT;
        ensure!(
            unsafe {
                SetNamedPipeHandleState(file.as_raw_handle(), &mode, ptr::null(), ptr::null())
            } != 0,
            "cannot set nonblocking control pipe"
        );
        Ok(Self {
            file,
            peer,
            until,
            valid: true,
            max_frame: if operation {
                OPERATION_FRAME
            } else {
                MAX_FRAME
            },
            stop: None,
        })
    }
    /// Split one authenticated operation channel into one reader and one writer.
    /// Both retain the same kernel process object; no handle number is exported.
    pub fn operation_reader(&self, stop: Arc<AtomicBool>) -> Result<Self> {
        ensure!(
            self.max_frame == OPERATION_FRAME,
            "not an operation channel"
        );
        self.check()?;
        Ok(Self {
            file: self.file.try_clone()?,
            peer: self.peer.try_clone()?,
            until: self.until,
            valid: self.valid,
            max_frame: self.max_frame,
            stop: Some(stop),
        })
    }
    fn check(&self) -> Result<()> {
        if self.stop.as_ref().is_some_and(|s| s.load(Ordering::SeqCst)) {
            return Err(crate::cancel::Cancelled.into());
        }
        ensure!(self.valid, "control channel invalidated");
        ensure!(
            Instant::now() < self.until,
            "control session deadline expired"
        );
        live(&self.peer)
    }
    fn read_exact(&mut self, mut bytes: &mut [u8]) -> Result<()> {
        while !bytes.is_empty() {
            self.check()?;
            let mut available = 0;
            if unsafe {
                PeekNamedPipe(
                    self.file.as_raw_handle(),
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                    &mut available,
                    ptr::null_mut(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error()).context("control pipe disconnected");
            }
            if available == 0 {
                pause(self.until)?;
                continue;
            }
            let quantum = bytes.len().min(4096).min(available as usize);
            let n = self.file.read(&mut bytes[..quantum])?;
            ensure!(n > 0, "control frame was truncated");
            bytes = &mut bytes[n..];
        }
        Ok(())
    }
    fn write_all(&mut self, mut bytes: &[u8], budget: &mut SendBudget) -> Result<()> {
        while !bytes.is_empty() {
            self.check()?;
            budget.check()?;
            // Keep each synchronous syscall below the pipe's fixed quota;
            // framing may exceed it, but no individual transfer needs to.
            match self.file.write(&bytes[..bytes.len().min(4096)]) {
                Ok(0) => pause(self.until)?,
                Ok(n) => {
                    bytes = &bytes[n..];
                    budget.progressed();
                }
                Err(e) if e.raw_os_error() == Some(ERROR_NO_DATA as i32) => pause(self.until)?,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
    pub(crate) fn await_controller_close(&self) -> Result<()> {
        loop {
            self.check()?;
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
                let error = io::Error::last_os_error();
                return match error.raw_os_error().map(|c| c as u32) {
                    Some(ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED | ERROR_NO_DATA) => Ok(()),
                    _ => Err(error.into()),
                };
            }
            ensure!(available == 0, "trailing control bytes after release");
            pause(self.until)?;
        }
    }
    pub fn send<T: Serialize>(&mut self, frame: &T) -> Result<()> {
        self.send_with_idle_timeout(frame, SEND_IDLE_TIMEOUT)
    }
    fn send_with_idle_timeout<T: Serialize>(&mut self, frame: &T, timeout: Duration) -> Result<()> {
        let result = (|| {
            let bytes = serde_json::to_vec(frame)?;
            ensure!(
                !bytes.is_empty() && bytes.len() <= self.max_frame,
                "control frame exceeds bound"
            );
            let mut budget = SendBudget::new(timeout)?;
            self.write_all(&(bytes.len() as u32).to_be_bytes(), &mut budget)?;
            self.write_all(&bytes, &mut budget)
        })();
        if result.is_err() {
            self.valid = false;
        }
        result
    }
    pub fn receive<T: DeserializeOwned>(&mut self) -> Result<T> {
        let result = (|| {
            let mut header = [0u8; 4];
            self.read_exact(&mut header)?;
            let count = u32::from_be_bytes(header) as usize;
            ensure!(
                count > 0 && count <= self.max_frame,
                "invalid control frame length"
            );
            let mut bytes = vec![0u8; count];
            self.read_exact(&mut bytes)?;
            Ok(serde_json::from_slice(&bytes)?)
        })();
        if result.is_err() {
            self.valid = false;
        }
        result
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    protocol: u32,
    sequence: u32,
    nonce: String,
    kind: Kind,
}
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Probe,
    Reply,
    Release,
    Released,
}
fn frame(nonce: &str, sequence: u32, kind: Kind) -> Frame {
    Frame {
        protocol: 1,
        sequence,
        nonce: nonce.into(),
        kind,
    }
}
fn require(value: &Frame, nonce: &str, sequence: u32, kind: Kind) -> Result<()> {
    ensure!(
        value.protocol == 1
            && value.sequence == sequence
            && value.nonce == nonce
            && value.kind == kind,
        "unexpected control message"
    );
    Ok(())
}
pub fn prove_controller(mut endpoint: Endpoint, nonce: &str) -> Result<()> {
    endpoint.send(&frame(nonce, 1, Kind::Probe))?;
    require(&endpoint.receive()?, nonce, 2, Kind::Reply)?;
    endpoint.send(&frame(nonce, 3, Kind::Release))?;
    require(&endpoint.receive()?, nonce, 4, Kind::Released)
}
pub fn serve(nonce: &str, controller_pid: u32, controller_created: u64) -> Result<()> {
    ensure!(
        super::windows_helper_entry::is_elevated()?,
        "control helper must be elevated"
    );
    let mut endpoint = Endpoint::connect(
        nonce,
        controller_pid,
        controller_created,
        Duration::from_secs(15),
    )?;
    require(&endpoint.receive()?, nonce, 1, Kind::Probe)?;
    endpoint.send(&frame(nonce, 2, Kind::Reply))?;
    require(&endpoint.receive()?, nonce, 3, Kind::Release)?;
    endpoint.send(&frame(nonce, 4, Kind::Released))?;
    endpoint.await_controller_close()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::BorrowedHandle;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId};
    #[test]
    fn unread_live_peer_expires_output_and_invalidates_partial_frame() {
        let listener = Listener::bind().unwrap();
        let nonce = listener.nonce().to_owned();
        let pid = unsafe { GetCurrentProcessId() };
        let process = unsafe { BorrowedHandle::borrow_raw(GetCurrentProcess()) };
        let created = creation_time(process).unwrap();
        let (ready_send, ready_receive) = std::sync::mpsc::channel();
        let (close_send, close_receive) = std::sync::mpsc::channel();
        let client = std::thread::spawn(move || -> Result<()> {
            let endpoint =
                Endpoint::connect_inner(&nonce, pid, created, Duration::from_secs(10), true)?;
            ready_send.send(())?;
            // Deliberately retain a live authenticated endpoint without reading.
            // A bounded fallback also lets the test clean up if its owner fails.
            let _ = close_receive.recv_timeout(Duration::from_secs(5));
            drop(endpoint);
            Ok(())
        });
        let mut endpoint = listener
            .accept_inner(process, Duration::from_secs(10), true)
            .unwrap();
        ready_receive.recv_timeout(Duration::from_secs(5)).unwrap();
        let start = Instant::now();
        let initial = endpoint.send_with_idle_timeout(&true, Duration::from_millis(250));
        let payload = vec![7u8; 16384];
        let mut failure = None;
        // The fixed pipe quota must fill long before this bounded total.
        for _ in 0..64 {
            if initial.is_err() {
                break;
            }
            if let Err(error) =
                endpoint.send_with_idle_timeout(&payload, Duration::from_millis(250))
            {
                failure = Some(error);
                break;
            }
        }
        // Independent backpressure observation: this deliberately invalidated
        // test channel cannot progress at the writer's actual 4 KiB quantum.
        // Small spare capacity does not imply a full-sized request can progress.
        // A mere scheduler delay must not satisfy the backpressure oracle.
        let probe = endpoint.file.write(&[0; 4096]);
        let full = match &probe {
            Ok(0) => true,
            Err(error) => error.raw_os_error() == Some(ERROR_NO_DATA as i32),
            Ok(_) => false,
        };
        let invalidated = endpoint
            .send(&true)
            .err()
            .is_some_and(|error| error.to_string().contains("control channel invalidated"));
        let elapsed = start.elapsed();
        drop(endpoint);
        let _ = close_send.send(());
        client.join().unwrap().unwrap();
        assert!(
            initial.is_ok(),
            "healthy initial frame did not fit: {initial:?}"
        );
        assert!(full, "timeout had no request-sized backpressure: {probe:?}");
        let error = failure.expect("unread peer accepted more than the pipe quota");
        assert!(
            error.chain().any(|cause| cause
                .downcast_ref::<io::Error>()
                .is_some_and(|error| error.kind() == io::ErrorKind::TimedOut)),
            "{error:#}"
        );
        assert!(
            elapsed < Duration::from_secs(3),
            "output used session deadline instead of idle budget"
        );
        assert!(invalidated, "a partially published frame was reused");
    }
    #[test]
    fn operation_channel_has_separate_bounds_and_its_reader_can_be_stopped() {
        let listener = Listener::bind().unwrap();
        let nonce = listener.nonce().to_owned();
        let pid = unsafe { GetCurrentProcessId() };
        let process = unsafe { BorrowedHandle::borrow_raw(GetCurrentProcess()) };
        let created = creation_time(process).unwrap();
        let client = std::thread::spawn(move || -> Result<()> {
            let mut channel =
                Endpoint::connect_inner(&nonce, pid, created, Duration::from_secs(5), true)?;
            let data: Vec<u8> = channel.receive()?;
            ensure!(data == vec![5; 16384], "operation bytes changed");
            channel.send(&true)?;
            channel.await_controller_close()
        });
        let mut endpoint = listener
            .accept_inner(process, Duration::from_secs(5), true)
            .unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let mut reader = endpoint.operation_reader(stop.clone()).unwrap();
        endpoint.send(&vec![5u8; 16384]).unwrap();
        assert!(reader.receive::<bool>().unwrap());
        stop.store(true, Ordering::SeqCst);
        assert!(reader.receive::<bool>().is_err());
        drop(reader);
        drop(endpoint);
        client.join().unwrap().unwrap();
    }
    #[test]
    fn native_pipe_binds_both_kernel_peers_and_completes_the_bounded_exchange() {
        let listener = Listener::bind().unwrap();
        let nonce = listener.nonce().to_owned();
        let name = nonce.clone();
        let pid = unsafe { GetCurrentProcessId() };
        let created =
            creation_time(unsafe { BorrowedHandle::borrow_raw(GetCurrentProcess()) }).unwrap();
        let client = std::thread::spawn(move || -> Result<()> {
            let mut channel = Endpoint::connect(&name, pid, created, Duration::from_secs(5))?;
            require(&channel.receive()?, &name, 1, Kind::Probe)?;
            channel.send(&frame(&name, 2, Kind::Reply))?;
            require(&channel.receive()?, &name, 3, Kind::Release)?;
            channel.send(&frame(&name, 4, Kind::Released))?;
            channel.await_controller_close()
        });
        let process = unsafe { BorrowedHandle::borrow_raw(GetCurrentProcess()) };
        let endpoint = listener.accept(process, Duration::from_secs(5)).unwrap();
        prove_controller(endpoint, &nonce).unwrap();
        client.join().unwrap().unwrap();
    }
    #[test]
    fn malformed_protocol_nonce_sequence_and_operation_are_not_a_probe() {
        for value in [
            frame("a", 2, Kind::Probe),
            frame("b", 1, Kind::Probe),
            frame("a", 1, Kind::Release),
            Frame {
                protocol: 2,
                sequence: 1,
                nonce: "a".into(),
                kind: Kind::Probe,
            },
        ] {
            assert!(require(&value, "a", 1, Kind::Probe).is_err());
        }
        assert!(
            serde_json::from_str::<Frame>(
                r#"{"protocol":1,"sequence":1,"nonce":"a","kind":"write"}"#
            )
            .is_err()
        );
        for name in ["", "Global\\foreign", &"a".repeat(63), &"A".repeat(64)] {
            assert!(pipe_name(name).is_err());
        }
    }
    #[test]
    fn overlong_frames_invalidate_an_existing_owned_channel() {
        let listener = Listener::bind().unwrap();
        let nonce = listener.nonce().to_owned();
        let pid = unsafe { GetCurrentProcessId() };
        let created =
            creation_time(unsafe { BorrowedHandle::borrow_raw(GetCurrentProcess()) }).unwrap();
        let client = std::thread::spawn(move || {
            let mut endpoint =
                Endpoint::connect(&nonce, pid, created, Duration::from_secs(5)).unwrap();
            let result = endpoint.receive::<Frame>();
            assert!(result.is_err());
        });
        let process = unsafe { BorrowedHandle::borrow_raw(GetCurrentProcess()) };
        let mut endpoint = listener.accept(process, Duration::from_secs(5)).unwrap();
        assert!(endpoint.send(&"x".repeat(MAX_FRAME + 1)).is_err());
        assert!(endpoint.send(&frame("ignored", 1, Kind::Probe)).is_err());
        drop(endpoint);
        client.join().unwrap();
    }
    #[test]
    #[ignore = "owned subprocess fixture for kernel peer rejection"]
    fn control_peer_process_fixture() {
        let mut byte = [0u8; 1];
        std::io::stdin().read_exact(&mut byte).unwrap();
    }
    #[test]
    fn a_live_different_process_cannot_be_used_as_either_peer_identity() {
        struct Fixture(std::process::Child);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = self.0.kill();
                self.0.wait().expect("reap owned peer fixture");
            }
        }
        let fixture = Fixture(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "control_peer_process_fixture"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
        let listener = Listener::bind().unwrap();
        use std::os::windows::io::AsHandle;
        let fixture_created = creation_time(fixture.0.as_handle()).unwrap();
        let error = Endpoint::connect(
            listener.nonce(),
            fixture.0.id(),
            fixture_created,
            Duration::from_secs(5),
        )
        .err()
        .unwrap();
        assert!(
            error
                .to_string()
                .contains("control server is not the retained controller")
        );
        drop(listener);
        let listener = Listener::bind().unwrap();
        let nonce = listener.nonce().to_owned();
        let pid = unsafe { GetCurrentProcessId() };
        let created =
            creation_time(unsafe { BorrowedHandle::borrow_raw(GetCurrentProcess()) }).unwrap();
        let client = std::thread::spawn(move || {
            let mut endpoint =
                Endpoint::connect(&nonce, pid, created, Duration::from_secs(5)).unwrap();
            assert!(endpoint.receive::<Frame>().is_err());
        });
        let error = listener
            .accept(fixture.0.as_handle(), Duration::from_secs(5))
            .err()
            .unwrap();
        assert!(
            error
                .to_string()
                .contains("control client is not the launched process")
        );
        client.join().unwrap();
    }
    #[test]
    fn a_reused_or_fabricated_controller_instance_rejects_before_connect() {
        let listener = Listener::bind().unwrap();
        let pid = unsafe { GetCurrentProcessId() };
        let created =
            creation_time(unsafe { BorrowedHandle::borrow_raw(GetCurrentProcess()) }).unwrap();
        let error = Endpoint::connect(listener.nonce(), pid, created + 1, Duration::from_secs(5))
            .err()
            .unwrap();
        assert!(
            error
                .to_string()
                .contains("control process instance changed")
        );
    }
}
