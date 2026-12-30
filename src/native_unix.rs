//! Anonymous byte transport, never identity, authorization or device authority.
//! The native operation owner must authenticate XPC, bind the right and retain
//! cleanup before supplying a socketpair endpoint. No pathname connection exists.
use crate::cancel;
use anyhow::{Context, Result, bail, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    io::{self, Read, Write},
    net::Shutdown,
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::{
        Arc, RwLock, RwLockReadGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
const MAX_FRAME: usize = 128 * 1024;
const SESSION_LIMIT: Duration = Duration::from_secs(7200);
const SEND_IDLE: Duration = Duration::from_secs(30);
const CLOSE_LIMIT: Duration = Duration::from_secs(15);
struct State {
    socket: RwLock<Option<UnixStream>>,
    valid: AtomicBool,
    peer_lost: Arc<AtomicBool>,
    until: Instant,
}
struct FrameBuffer(Vec<u8>);
impl Write for FrameBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_FRAME.saturating_sub(self.0.len()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "anonymous frame exceeds bound",
            ));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
pub struct AnonymousStream {
    state: Arc<State>,
    stop: Option<Arc<AtomicBool>>,
    reader_only: bool,
}
impl AnonymousStream {
    pub fn from_anonymous_stream(socket: UnixStream) -> Result<Self> {
        Self::from_operation_stream(socket, Arc::new(AtomicBool::new(false)))
    }
    /// A control owner signals loss without closing a data descriptor under I/O.
    /// This flag is distinct from a user cancellation message on the byte stream.
    pub fn from_operation_stream(socket: UnixStream, peer_lost: Arc<AtomicBool>) -> Result<Self> {
        Self::with_owner(socket, SESSION_LIMIT, peer_lost)
    }
    #[cfg(test)]
    fn with_lifetime(socket: UnixStream, lifetime: Duration) -> Result<Self> {
        Self::with_owner(socket, lifetime, Arc::new(AtomicBool::new(false)))
    }
    fn with_owner(
        socket: UnixStream,
        lifetime: Duration,
        peer_lost: Arc<AtomicBool>,
    ) -> Result<Self> {
        ensure!(
            !lifetime.is_zero() && lifetime <= SESSION_LIMIT,
            "invalid anonymous session lifetime"
        );
        prepare(&socket)?;
        Ok(Self {
            state: Arc::new(State {
                socket: RwLock::new(Some(socket)),
                valid: AtomicBool::new(true),
                peer_lost,
                until: Instant::now()
                    .checked_add(lifetime)
                    .context("anonymous deadline overflow")?,
            }),
            stop: None,
            reader_only: false,
        })
    }
    pub fn reader(&self, stop: Arc<AtomicBool>) -> Result<Self> {
        self.check()?;
        Ok(Self {
            state: self.state.clone(),
            stop: Some(stop),
            reader_only: true,
        })
    }
    fn check(&self) -> Result<()> {
        ensure!(
            !self.state.peer_lost.load(Ordering::SeqCst),
            "authenticated operation control connection lost"
        );
        if self
            .stop
            .as_ref()
            .is_some_and(|stop| stop.load(Ordering::SeqCst))
        {
            return Err(cancel::Cancelled.into());
        }
        ensure!(
            self.state.valid.load(Ordering::SeqCst),
            "anonymous stream invalidated"
        );
        ensure!(
            Instant::now() < self.state.until,
            "anonymous session deadline expired"
        );
        Ok(())
    }
    fn socket(&self) -> Result<RwLockReadGuard<'_, Option<UnixStream>>> {
        self.check()?;
        let socket = self
            .state
            .socket
            .read()
            .map_err(|_| anyhow::anyhow!("anonymous socket owner poisoned"))?;
        self.check()?;
        ensure!(socket.is_some(), "anonymous socket already closed");
        Ok(socket)
    }
    fn finish<T>(&self, result: Result<T>) -> Result<T> {
        if result.is_err() {
            self.state.valid.store(false, Ordering::SeqCst);
            if let Ok(mut socket) = self.state.socket.write()
                && let Some(socket) = socket.take()
            {
                // Shutdown alone can fail after a Darwin peer half-close.
                // One owner closes the FD after bounded in-flight I/O guards
                // drain. Logical reader aliases never keep a duplicate FD.
                let _ = socket.shutdown(Shutdown::Both);
                drop(socket);
            }
        }
        result
    }
    fn wait(&self, events: libc::c_short, until: Instant) -> Result<()> {
        self.check()?;
        let remaining = until.saturating_duration_since(Instant::now());
        ensure!(!remaining.is_zero(), "anonymous I/O deadline expired");
        let socket = self.socket()?;
        let mut fd = libc::pollfd {
            fd: socket
                .as_ref()
                .context("anonymous socket missing")?
                .as_raw_fd(),
            events,
            revents: 0,
        };
        let millis = remaining.as_millis().clamp(1, 50) as i32;
        // SAFETY: one live retained socket and exact writable pollfd ABI.
        let code = unsafe { libc::poll(&mut fd, 1, millis) };
        if code < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error.into());
            }
        } else {
            ensure!(
                fd.revents & libc::POLLNVAL == 0,
                "anonymous descriptor is invalid"
            );
        }
        Ok(())
    }
    fn read_exact(&mut self, mut bytes: &mut [u8]) -> Result<()> {
        while !bytes.is_empty() {
            self.check()?;
            let attempted = {
                let socket = self.socket()?;
                let mut stream = socket.as_ref().context("anonymous socket missing")?;
                stream.read(bytes)
            };
            match attempted {
                Ok(0) => {
                    return Err(io::Error::from(io::ErrorKind::UnexpectedEof))
                        .context("anonymous frame truncated");
                }
                Ok(n) => bytes = &mut bytes[n..],
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    self.wait(libc::POLLIN, self.state.until)?
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }
    fn write_all(&mut self, mut bytes: &[u8], last: &mut Instant, idle: Duration) -> Result<()> {
        while !bytes.is_empty() {
            self.check()?;
            let idle_until = last
                .checked_add(idle)
                .context("anonymous idle deadline overflow")?;
            ensure!(
                Instant::now() < idle_until,
                "anonymous sender made no progress"
            );
            let attempted = {
                let socket = self.socket()?;
                let mut stream = socket.as_ref().context("anonymous socket missing")?;
                stream.write(&bytes[..bytes.len().min(4096)])
            };
            match attempted {
                Ok(0) => bail!("anonymous writer returned zero bytes"),
                Ok(n) => {
                    bytes = &bytes[n..];
                    *last = Instant::now();
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    self.wait(libc::POLLOUT, idle_until.min(self.state.until))?
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }
    pub fn send<T: Serialize>(&mut self, message: &T) -> Result<()> {
        self.send_with_idle(message, SEND_IDLE)
    }
    fn send_with_idle<T: Serialize>(&mut self, message: &T, idle: Duration) -> Result<()> {
        let result = (|| {
            self.check()?;
            ensure!(!self.reader_only, "reader alias cannot send");
            ensure!(
                !idle.is_zero() && idle <= SEND_IDLE,
                "invalid send idle budget"
            );
            let mut buffer = FrameBuffer(Vec::new());
            serde_json::to_writer(&mut buffer, message)?;
            let bytes = buffer.0;
            ensure!(!bytes.is_empty(), "empty anonymous frame");
            let mut last = Instant::now();
            self.write_all(&(bytes.len() as u32).to_be_bytes(), &mut last, idle)?;
            self.write_all(&bytes, &mut last, idle)?;
            self.check()
        })();
        self.finish(result)
    }
    pub fn receive<T: DeserializeOwned>(&mut self) -> Result<T> {
        let result = (|| {
            let mut header = [0; 4];
            self.read_exact(&mut header)?;
            let count = u32::from_be_bytes(header) as usize;
            ensure!(
                count > 0 && count <= MAX_FRAME,
                "invalid anonymous frame length"
            );
            let mut bytes = vec![0; count];
            self.read_exact(&mut bytes)?;
            let message = serde_json::from_slice(&bytes)?;
            self.check()?;
            Ok(message)
        })();
        self.finish(result)
    }
    pub fn await_controller_close(&self) -> Result<()> {
        self.await_close_until((Instant::now() + CLOSE_LIMIT).min(self.state.until))
    }
    fn await_close_until(&self, until: Instant) -> Result<()> {
        let result = (|| {
            loop {
                self.check()?;
                ensure!(
                    Instant::now() < until,
                    "anonymous close acknowledgement expired"
                );
                let attempted = {
                    let socket = self.socket()?;
                    let mut stream = socket.as_ref().context("anonymous socket missing")?;
                    stream.read(&mut [0])
                };
                match attempted {
                    Ok(0) => {
                        self.check()?;
                        return Ok(());
                    }
                    Ok(_) => bail!("trailing anonymous bytes after release"),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        self.wait(libc::POLLIN, until)?
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                    Err(error) => return Err(error.into()),
                }
            }
        })();
        self.finish(result)
    }
}
fn prepare(socket: &UnixStream) -> Result<()> {
    let fd = socket.as_raw_fd();
    let mut kind: libc::c_int = 0;
    let mut length = std::mem::size_of_val(&kind) as libc::socklen_t;
    // SAFETY: query the exact socket type before modifying flags or doing byte I/O.
    ensure!(
        unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_TYPE,
                (&mut kind as *mut libc::c_int).cast(),
                &mut length,
            )
        } == 0
            && length as usize == std::mem::size_of_val(&kind)
            && kind == libc::SOCK_STREAM,
        "only a stream socket is accepted"
    );
    ensure!(
        socket.local_addr()?.is_unnamed() && socket.peer_addr()?.is_unnamed(),
        "only an anonymous socketpair is accepted"
    );
    // SAFETY: inspect/set descriptor flags on the uniquely owned socket, preserving existing flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    ensure!(
        flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } == 0,
        "cannot prevent anonymous descriptor inheritance"
    );
    #[cfg(target_os = "macos")]
    {
        let one: libc::c_int = 1;
        // SAFETY: exact SOL_SOCKET option on this retained socket, suppress SIGPIPE on imported endpoints.
        ensure!(
            unsafe {
                libc::setsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_NOSIGPIPE,
                    (&one as *const libc::c_int).cast(),
                    std::mem::size_of_val(&one) as libc::socklen_t,
                )
            } == 0,
            "cannot suppress anonymous socket SIGPIPE"
        );
    }
    socket.set_nonblocking(true)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, thread};
    fn pair() -> (AnonymousStream, UnixStream) {
        let (socket, peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        peer.set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        (
            AnonymousStream::from_anonymous_stream(socket).unwrap(),
            peer,
        )
    }
    #[test]
    fn lost_control_revokes_quiet_transport_without_becoming_user_cancellation() {
        let (socket, mut peer) = UnixStream::pair().unwrap();
        let lost = Arc::new(AtomicBool::new(false));
        let owner = AnonymousStream::from_operation_stream(socket, lost.clone()).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let mut reader = owner.reader(stop.clone()).unwrap();
        let thread = std::thread::spawn(move || {
            let error = reader.receive::<serde_json::Value>().unwrap_err();
            assert!(!cancel::is_cancelled(&error));
            assert!(error.to_string().contains("control connection lost"));
        });
        lost.store(true, Ordering::SeqCst);
        thread.join().unwrap();
        assert!(!stop.load(Ordering::SeqCst));
        // The byte peer remains alive. All logical aliases share a closed FD,
        // rather than depending on the peer to disappear to wake the reader.
        assert!(owner.state.socket.read().unwrap().is_none());
        let mut byte = [0];
        assert_eq!(peer.read(&mut byte).unwrap(), 0);
    }

    #[test]
    fn independent_fragmented_peer_and_bounded_reply_use_actual_bytes() {
        let (mut channel, mut peer) = pair();
        let reader = channel.reader(Arc::new(AtomicBool::new(false))).unwrap();
        for channel in [&channel, &reader] {
            let guard = channel.socket().unwrap();
            let socket = guard.as_ref().unwrap();
            let flags = unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_GETFD) };
            assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0);
            let flags = unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_GETFL) };
            assert!(flags >= 0 && flags & libc::O_NONBLOCK != 0);
        }
        drop(reader); // Closing a reader alias must not shut down the writer.
        let worker = thread::spawn(move || {
            let bytes = br#"{"value":42}"#;
            for byte in (bytes.len() as u32).to_be_bytes().iter().chain(bytes) {
                peer.write_all(&[*byte]).unwrap();
            }
            let mut header = [0; 4];
            peer.read_exact(&mut header).unwrap();
            let size = u32::from_be_bytes(header) as usize;
            assert!(size > 0 && size <= MAX_FRAME);
            let mut body = vec![0; size];
            peer.read_exact(&mut body).unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                serde_json::json!({"ok":true})
            );
        });
        assert_eq!(channel.receive::<serde_json::Value>().unwrap()["value"], 42);
        channel.send(&serde_json::json!({"ok":true})).unwrap();
        worker.join().unwrap();
        channel.await_controller_close().unwrap();
    }
    #[test]
    fn malformed_oversized_and_truncated_frames_revoke_every_alias() {
        let frames = [
            vec![0, 0, 0, 0],
            ((MAX_FRAME + 1) as u32).to_be_bytes().to_vec(),
            vec![0, 0],
            vec![0, 0, 0, 1, b'x'],
        ];
        for (index, bytes) in frames.into_iter().enumerate() {
            let (channel, mut peer) = pair();
            let mut reader = channel.reader(Arc::new(AtomicBool::new(false))).unwrap();
            peer.write_all(&bytes).unwrap();
            peer.shutdown(Shutdown::Write).unwrap();
            assert!(reader.receive::<serde_json::Value>().is_err());
            let mut writer = channel;
            assert!(writer.send(&true).is_err());
            let observed = peer.read(&mut [0]);
            eprintln!("ANON_META invalid_frame={index} peer_read={observed:?}");
            assert_eq!(observed.unwrap(), 0);
        }
    }
    #[test]
    fn stopped_quiet_reader_terminates_without_closing_a_foreign_resource() {
        let (channel, mut peer) = pair();
        let stop = Arc::new(AtomicBool::new(false));
        let mut reader = channel.reader(stop.clone()).unwrap();
        let (ready, started) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        let worker = thread::spawn(move || {
            ready.send(()).unwrap();
            let result = reader.receive::<bool>();
            done.send(
                result
                    .unwrap_err()
                    .downcast_ref::<cancel::Cancelled>()
                    .is_some(),
            )
            .unwrap();
        });
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        stop.store(true, Ordering::SeqCst);
        assert!(finished.recv_timeout(Duration::from_secs(2)).unwrap());
        worker.join().unwrap();
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        drop(channel);
    }
    #[test]
    fn live_unread_peer_expires_partial_frame_and_invalidates_aliases() {
        let (mut channel, mut peer) = pair();
        let one: libc::c_int = 8192;
        let guard = channel.socket().unwrap();
        assert_eq!(
            unsafe {
                libc::setsockopt(
                    guard.as_ref().unwrap().as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_SNDBUF,
                    (&one as *const libc::c_int).cast(),
                    std::mem::size_of_val(&one) as libc::socklen_t,
                )
            },
            0
        );
        drop(guard);
        let message = "a".repeat(90_000);
        let start = Instant::now();
        let failure = channel
            .send_with_idle(&message, Duration::from_millis(100))
            .unwrap_err();
        eprintln!(
            "ANON_META backpressure_error={failure:#} elapsed_ms={}",
            start.elapsed().as_millis()
        );
        assert!(start.elapsed() < Duration::from_secs(2));
        let mut bytes = Vec::new();
        peer.read_to_end(&mut bytes).unwrap();
        eprintln!("ANON_META backpressure_bytes={}", bytes.len());
        assert!(bytes.len() >= 4);
        assert_eq!(u32::from_be_bytes(bytes[..4].try_into().unwrap()), 90_002);
        assert!(
            bytes.len() > 4 && bytes.len() < 90_006,
            "control must stall inside an admitted frame"
        );
        assert!(channel.send(&true).is_err());
    }
    #[test]
    fn final_close_requires_eof_and_refuses_trailing_bytes_or_live_aliases() {
        let (channel, mut peer) = pair();
        peer.write_all(b"x").unwrap();
        peer.shutdown(Shutdown::Write).unwrap();
        assert!(channel.await_controller_close().is_err());
        let (channel, peer) = pair();
        let retained = peer.try_clone().unwrap();
        drop(peer);
        assert!(
            channel
                .await_close_until(Instant::now() + Duration::from_millis(100))
                .is_err()
        );
        drop(retained);
        let (channel, peer) = pair();
        drop(peer);
        channel.await_controller_close().unwrap();
    }
    #[test]
    fn oversized_output_never_publishes_a_header_and_reader_cannot_send() {
        let (mut channel, mut peer) = pair();
        assert!(channel.send(&"x".repeat(MAX_FRAME + 1)).is_err());
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        let (channel, _peer) = pair();
        assert!(
            channel
                .reader(Arc::new(AtomicBool::new(false)))
                .unwrap()
                .send(&true)
                .is_err()
        );
    }
    #[test]
    fn absolute_deadline_and_named_socket_rejection_do_not_depend_on_peer_exit() {
        let (socket, _peer) = UnixStream::pair().unwrap();
        let mut channel =
            AnonymousStream::with_lifetime(socket, Duration::from_millis(80)).unwrap();
        assert!(channel.receive::<bool>().is_err());
        let directory = tempfile::tempdir().unwrap();
        let listener =
            std::os::unix::net::UnixListener::bind(directory.path().join("socket")).unwrap();
        let client = UnixStream::connect(directory.path().join("socket")).unwrap();
        let (_server, _) = listener.accept().unwrap();
        assert!(AnonymousStream::from_anonymous_stream(client).is_err());
    }
    #[test]
    fn imported_datagram_and_regular_file_are_rejected_before_byte_io() {
        use std::os::fd::{FromRawFd, IntoRawFd};
        let (datagram, _peer) = std::os::unix::net::UnixDatagram::pair().unwrap();
        // SAFETY: transfer ownership once; deliberately wrong imported endpoint type.
        let malformed = unsafe { UnixStream::from_raw_fd(datagram.into_raw_fd()) };
        assert!(AnonymousStream::from_anonymous_stream(malformed).is_err());
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(b"preserve this regular file").unwrap();
        let retained = file.reopen().unwrap();
        // SAFETY: same single-owner malformed-input control, never a block device.
        let malformed = unsafe { UnixStream::from_raw_fd(retained.into_raw_fd()) };
        assert!(AnonymousStream::from_anonymous_stream(malformed).is_err());
        assert_eq!(
            std::fs::read(file.path()).unwrap(),
            b"preserve this regular file"
        );
    }
}
