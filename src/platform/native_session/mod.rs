//! Same-user local IPC and read-only held-file sessions. No elevation or device authority.
use super::regular_lease::Review;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{self, Read, Write},
    time::{Duration, Instant},
};
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
#[cfg(unix)]
use unix as os;
#[cfg(windows)]
use windows as os;

pub(crate) fn fresh_nonce() -> Result<String> {
    Ok(os::random()?.iter().map(|b| format!("{b:02x}")).collect())
}

pub const VERSION: u32 = 2;
pub const MAX_FRAME: usize = 4096;
const HELLO: &[u8; 4] = b"NIS2";
const ACK: &[u8; 4] = b"NIA2";

fn deadline(timeout: Duration) -> Result<Instant> {
    ensure!(
        !timeout.is_zero() && timeout <= Duration::from_secs(60),
        "invalid session timeout"
    );
    Instant::now()
        .checked_add(timeout)
        .context("invalid session deadline")
}
fn pause(until: Instant) -> io::Result<()> {
    if Instant::now() >= until {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "local helper session deadline",
        ));
    }
    std::thread::sleep(
        Duration::from_millis(5).min(until.saturating_duration_since(Instant::now())),
    );
    Ok(())
}

/// An owned private endpoint. Dropping it removes Unix socket storage / closes the pipe.
pub struct Listener(os::Listener);
impl Listener {
    pub fn bind() -> Result<Self> {
        Ok(Self(os::Listener::bind()?))
    }
    pub fn endpoint(&self) -> &str {
        self.0.endpoint()
    }
    pub fn accept(self, timeout: Duration) -> Result<Channel> {
        let until = deadline(timeout)?;
        let stream = self.0.accept(until)?;
        let mut channel = Channel {
            stream,
            until,
            valid: true,
        };
        let mut hello = [0; 4];
        channel.read_exact(&mut hello)?;
        ensure!(&hello == HELLO, "unsupported local helper handshake");
        // Windows obtains the security context of the last bytes read from this pipe.
        channel.stream.authenticate_client()?;
        channel.write_all(ACK)?;
        Ok(channel)
    }
}

/// Non-cloneable connection with an absolute, bounded lifetime. No caller-supplied identity.
pub struct Channel {
    stream: os::Stream,
    until: Instant,
    valid: bool,
}
impl Channel {
    pub fn connect(endpoint: &str, timeout: Duration) -> Result<Self> {
        let until = deadline(timeout)?;
        let stream = os::Stream::connect(endpoint, until)?;
        let mut channel = Self {
            stream,
            until,
            valid: true,
        };
        channel.write_all(HELLO)?;
        let mut ack = [0; 4];
        channel.read_exact(&mut ack)?;
        ensure!(&ack == ACK, "unsupported local helper response");
        Ok(channel)
    }
    fn check(&self) -> io::Result<()> {
        if !self.valid {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "local session invalidated",
            ));
        }
        if Instant::now() >= self.until {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "local helper session deadline",
            ));
        }
        Ok(())
    }
    fn read_some(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        loop {
            self.check()?;
            match self.stream.read(bytes) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => pause(self.until)?,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                result => return result,
            }
        }
    }
    fn read_exact(&mut self, mut bytes: &mut [u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            let n = self.read_some(bytes)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            bytes = &mut bytes[n..];
        }
        Ok(())
    }
    fn write_all(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            self.check()?;
            match self.stream.write(bytes) {
                Ok(0) => pause(self.until)?,
                Ok(n) => bytes = &bytes[n..],
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => pause(self.until)?,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    pub fn send<T: Serialize>(&mut self, message: &T) -> Result<()> {
        let result = (|| {
            let bytes = serde_json::to_vec(message)?;
            ensure!(
                !bytes.is_empty() && bytes.len() <= MAX_FRAME,
                "local session frame exceeds limit"
            );
            self.write_all(&(bytes.len() as u32).to_be_bytes())?;
            self.write_all(&bytes)?;
            Ok(())
        })();
        if result.is_err() {
            self.valid = false;
        }
        result
    }
    /// EOF before a frame is abandonment; EOF inside a frame is a protocol error.
    pub fn receive<T: DeserializeOwned>(&mut self) -> Result<Option<T>> {
        let result = (|| {
            let mut header = [0; 4];
            if self.read_some(&mut header[..1])? == 0 {
                self.valid = false;
                return Ok(None);
            }
            self.read_exact(&mut header[1..])?;
            let count = u32::from_be_bytes(header) as usize;
            ensure!(
                count > 0 && count <= MAX_FRAME,
                "invalid local session frame length"
            );
            let mut bytes = vec![0; count];
            self.read_exact(&mut bytes)?;
            Ok(Some(
                serde_json::from_slice(&bytes).context("invalid local session message")?,
            ))
        })();
        if result.is_err() {
            self.valid = false;
        }
        result
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub version: u32,
    pub lease: [u8; 32],
    pub capacity: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Check { sequence: u64, lease: [u8; 32] },
    Release { sequence: u64, lease: [u8; 32] },
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
pub enum Response {
    Checked { sequence: u64 },
    Released { sequence: u64 },
}
#[derive(Debug, PartialEq, Eq)]
pub enum End {
    Released,
    Abandoned,
}

/// Operates only on a previously opened regular file, never a request pathname or raw device.
/// File identity/capacity checks are not a content-integrity or physical-media proof.
pub fn serve_review(mut channel: Channel, review: Review) -> Result<End> {
    let capacity = review.capacity();
    let mut held = review.try_lock()?;
    let lease = os::random()?;
    channel.send(&Offer {
        version: VERSION,
        lease,
        capacity,
    })?;
    let mut expected = 1_u64;
    loop {
        let Some(request) = channel.receive::<Request>()? else {
            return Ok(End::Abandoned);
        };
        let (sequence, presented) = match &request {
            Request::Check { sequence, lease } | Request::Release { sequence, lease } => {
                (*sequence, *lease)
            }
        };
        ensure!(
            sequence == expected && presented == lease,
            "stale or foreign local session request"
        );
        expected = expected
            .checked_add(1)
            .context("local session sequence exhausted")?;
        match request {
            Request::Check { .. } => {
                held.verify()?;
                channel.send(&Response::Checked { sequence })?;
            }
            Request::Release { .. } => {
                held.release()?; // Failed cleanup never receives a successful acknowledgement.
                channel.send(&Response::Released { sequence })?;
                return Ok(End::Released);
            }
        }
    }
}
