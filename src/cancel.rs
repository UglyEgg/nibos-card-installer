//! Cooperative cancellation with an explicit, non-cancellable publication boundary.
use anyhow::Result;
use std::io::{self, Read};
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
impl<R: Read + AsRawFd> Read for Reader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        loop {
            if self.cancel.is_requested() {
                return Err(io::Error::other(Cancelled));
            }
            let mut fd = libc::pollfd {
                fd: self.inner.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid pollfd referring to our live, owned reader.
            let ready = unsafe { libc::poll(&mut fd, 1, 100) };
            if ready < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            if ready > 0 {
                if self.cancel.is_requested() {
                    return Err(io::Error::other(Cancelled));
                }
                return self.inner.read(buffer);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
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
}
