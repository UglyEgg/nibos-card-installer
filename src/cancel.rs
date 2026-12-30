//! Cooperative cancellation with an explicit, non-cancellable publication boundary.
use anyhow::Result;
#[cfg(unix)]
use std::io::Write;
use std::io::{self, Read};
#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

const RUNNING: u8 = 0;
const STOPPING: u8 = 1;
const COMMITTING: u8 = 2;

#[derive(Clone, Default)]
pub struct Token(Arc<AtomicU8>);
#[derive(Debug)]
pub struct Cancelled;
impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("operation cancelled")
    }
}
impl std::error::Error for Cancelled {}
impl Token {
    pub fn request(&self) -> bool {
        self.0
            .compare_exchange(RUNNING, STOPPING, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
            || self.is_requested()
    }
    pub fn is_requested(&self) -> bool {
        self.0.load(Ordering::SeqCst) == STOPPING
    }
    pub fn check(&self) -> Result<()> {
        if self.is_requested() {
            Err(Cancelled.into())
        } else {
            Ok(())
        }
    }
    /// Keep the concrete cause as the I/O payload. Wrapping an anyhow::Error
    /// here hides Cancelled from the standard error chain and get_ref().
    pub(crate) fn check_io(&self) -> io::Result<()> {
        if self.is_requested() {
            Err(io::Error::other(Cancelled))
        } else {
            Ok(())
        }
    }
    pub fn commit(&self) -> Result<()> {
        match self
            .0
            .compare_exchange(RUNNING, COMMITTING, Ordering::SeqCst, Ordering::SeqCst)
        {
            Ok(_) => Ok(()),
            Err(STOPPING) => Err(Cancelled.into()),
            Err(_) => anyhow::bail!("publication already started"),
        }
    }
}
/// Shared read-only cancellation boundary for file work and controlled helpers.
pub trait Check {
    fn check(&self) -> Result<()>;
}
impl Check for Token {
    fn check(&self) -> Result<()> {
        Token::check(self)
    }
}
impl Check for std::sync::atomic::AtomicBool {
    fn check(&self) -> Result<()> {
        if self.load(Ordering::Relaxed) {
            Err(Cancelled.into())
        } else {
            Ok(())
        }
    }
}
pub fn is_cancelled(error: &anyhow::Error) -> bool {
    error.chain().any(|e| {
        e.is::<Cancelled>()
            || e.downcast_ref::<io::Error>()
                .and_then(|e| e.get_ref())
                .is_some_and(|e| e.is::<Cancelled>())
    })
}

// A quiet pipe must remain cancellable (curl stalled, or polkit still open).
// This wrapper is for owned pipes, not host block-device reads.
pub struct Reader<R> {
    inner: R,
    cancel: Token,
}
impl<R> Reader<R> {
    pub fn new(inner: R, cancel: Token) -> Self {
        Self { inner, cancel }
    }
}
impl<R: Read + crate::platform::PipeRead> Read for Reader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        loop {
            if self.cancel.is_requested() {
                return Err(io::Error::other(Cancelled));
            }
            let ready = match self.inner.wait_readable() {
                Ok(ready) => ready,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            if ready {
                if self.cancel.is_requested() {
                    return Err(io::Error::other(Cancelled));
                }
                return self.inner.read(buffer);
            }
        }
    }
}
/// Cancellable pipe/socket output. A stalled consumer cannot hide cancellation
/// behind a blocking write_all. Storage/device kernel I/O may still block.
#[cfg(unix)]
pub struct Writer<'a, W: AsRawFd> {
    inner: W,
    cancel: &'a std::sync::atomic::AtomicBool,
    original_flags: libc::c_int,
}
#[cfg(unix)]
impl<'a, W: Write + AsRawFd> Writer<'a, W> {
    pub fn new(inner: W, cancel: &'a std::sync::atomic::AtomicBool) -> io::Result<Self> {
        // SAFETY: fcntl borrows this live owned writer descriptor.
        let original_flags = unsafe { libc::fcntl(inner.as_raw_fd(), libc::F_GETFL) };
        if original_flags < 0
            || unsafe {
                libc::fcntl(
                    inner.as_raw_fd(),
                    libc::F_SETFL,
                    original_flags | libc::O_NONBLOCK,
                )
            } < 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            inner,
            cancel,
            original_flags,
        })
    }
    fn ready(&self) -> io::Result<()> {
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(io::Error::other(Cancelled));
            }
            let mut fd = libc::pollfd {
                fd: self.inner.as_raw_fd(),
                events: libc::POLLOUT,
                revents: 0,
            };
            // SAFETY: one valid borrowed descriptor and bounded stack pollfd.
            let ready = unsafe { libc::poll(&mut fd, 1, 100) };
            if ready < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            if ready > 0 {
                return Ok(());
            }
        }
    }
}
#[cfg(unix)]
impl<W: Write + AsRawFd> Write for Writer<'_, W> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        loop {
            self.ready()?;
            if self.cancel.load(Ordering::Relaxed) {
                return Err(io::Error::other(Cancelled));
            }
            match self.inner.write(buffer) {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                result => return result,
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        loop {
            self.ready()?;
            match self.inner.flush() {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                result => return result,
            }
        }
    }
}
#[cfg(unix)]
impl<W: AsRawFd> Drop for Writer<'_, W> {
    fn drop(&mut self) {
        // SAFETY: inner is still live; restore its original shared open-file flags.
        let _ = unsafe { libc::fcntl(self.inner.as_raw_fd(), libc::F_SETFL, self.original_flags) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn io_boundary_preserves_cancellation_without_reclassifying_other_failures() {
        let token = Token::default();
        token.check_io().unwrap();
        token.request();
        let error = token.check_io().unwrap_err();
        assert!(error.get_ref().unwrap().is::<Cancelled>());
        assert!(is_cancelled(
            &anyhow::Error::new(error).context("stream failed")
        ));
        for kind in [
            io::ErrorKind::Other,
            io::ErrorKind::UnexpectedEof,
            io::ErrorKind::BrokenPipe,
        ] {
            assert!(!is_cancelled(&anyhow::Error::new(io::Error::new(
                kind,
                "operation cancelled"
            ))));
        }
    }
    #[test]
    fn publication_and_cancel_have_one_winner() {
        let token = Token::default();
        assert!(token.request());
        assert!(token.commit().is_err());
        let token = Token::default();
        token.commit().unwrap();
        assert!(!token.request());
        token.check().unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn silent_pipe_cancels_without_waiting_for_data() {
        let (reader, _writer) = std::os::unix::net::UnixStream::pair().unwrap();
        let token = Token::default();
        let other = token.clone();
        let thread = std::thread::spawn(move || Reader::new(reader, other).read(&mut [0]));
        token.request();
        let error = anyhow::Error::new(thread.join().unwrap().unwrap_err()).context("read failed");
        assert!(is_cancelled(&error));
    }
    #[cfg(unix)]
    #[test]
    fn stalled_output_remains_cancellable_and_restores_flags() {
        use std::sync::atomic::AtomicBool;
        let (writer, reader) = std::os::unix::net::UnixStream::pair().unwrap();
        let inspected = writer.try_clone().unwrap();
        // SAFETY: inspect one live owned socket descriptor.
        let flags = unsafe { libc::fcntl(inspected.as_raw_fd(), libc::F_GETFL) };
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = cancel.clone();
        let (send, receive) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let result = Writer::new(writer, &signal)
                .unwrap()
                .write_all(&vec![7; 8 * 1024 * 1024]);
            send.send(result).unwrap();
        });
        let mut fd = libc::pollfd {
            fd: reader.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: bounded wait proves data was admitted before cancellation.
        assert!(unsafe { libc::poll(&mut fd, 1, 3000) } > 0);
        cancel.store(true, Ordering::SeqCst);
        let result = receive.recv_timeout(std::time::Duration::from_secs(3));
        if result.is_err() {
            drop(reader);
            thread.join().unwrap();
            panic!("stalled output ignored cancellation");
        }
        assert!(is_cancelled(&anyhow::Error::new(
            result.unwrap().unwrap_err()
        )));
        thread.join().unwrap();
        // SAFETY: inspected retains the same open-file description through writer drop.
        assert_eq!(
            unsafe { libc::fcntl(inspected.as_raw_fd(), libc::F_GETFL) },
            flags
        );
    }
}
