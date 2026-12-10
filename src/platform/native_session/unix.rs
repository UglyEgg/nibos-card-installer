use super::pause;
use anyhow::{Context, Result, ensure};
use std::{
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    time::Instant,
};

pub(super) fn random() -> Result<[u8; 32]> {
    let mut bytes = [0; 32];
    // SAFETY: getentropy initializes at most 256 bytes in the supplied writable buffer.
    ensure!(
        unsafe { libc::getentropy(bytes.as_mut_ptr().cast(), bytes.len()) } == 0,
        "cannot generate session nonce: {}",
        io::Error::last_os_error()
    );
    Ok(bytes)
}
fn authenticate(stream: &UnixStream) -> Result<()> {
    #[cfg(target_os = "linux")]
    let uid = {
        use std::mem;
        let mut cred: libc::ucred = unsafe { mem::zeroed() };
        let mut length = mem::size_of_val(&cred) as libc::socklen_t;
        // SAFETY: owned connected socket and correctly sized writable SO_PEERCRED buffer.
        ensure!(
            unsafe {
                libc::getsockopt(
                    stream.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_PEERCRED,
                    (&mut cred as *mut libc::ucred).cast(),
                    &mut length,
                )
            } == 0
                && length as usize == mem::size_of_val(&cred),
            "cannot authenticate local peer"
        );
        cred.uid
    };
    #[cfg(target_os = "macos")]
    let uid = {
        let mut uid = 0;
        let mut gid = 0;
        // SAFETY: owned connected socket; kernel supplies peer credentials, not a wire PID/UID.
        ensure!(
            unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } == 0,
            "cannot authenticate local peer"
        );
        uid
    };
    // SAFETY: effective UID query does not mutate credentials.
    ensure!(uid == unsafe { libc::geteuid() }, "foreign local peer");
    Ok(())
}
pub(super) struct Listener {
    socket: UnixListener,
    endpoint: String,
    _directory: tempfile::TempDir,
}
impl Listener {
    pub fn bind() -> Result<Self> {
        let directory = tempfile::Builder::new().prefix("nibos-ipc-").tempdir()?;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))?;
        let path = directory.path().join("s");
        let socket = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        socket.set_nonblocking(true)?;
        let endpoint = path
            .to_str()
            .context("non-UTF8 session endpoint")?
            .to_owned();
        Ok(Self {
            socket,
            endpoint,
            _directory: directory,
        })
    }
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }
    pub fn accept(self, until: Instant) -> Result<Stream> {
        loop {
            match self.socket.accept() {
                Ok((socket, _)) => {
                    socket.set_nonblocking(true)?;
                    authenticate(&socket)?;
                    return Ok(Stream(socket));
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => pause(until)?,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                Err(e) => return Err(e.into()),
            }
        }
    }
}
pub(super) struct Stream(UnixStream);
impl Stream {
    pub fn connect(endpoint: &str, until: Instant) -> Result<Self> {
        use std::os::fd::FromRawFd;
        let path = endpoint.as_bytes();
        // SAFETY: sockaddr_un is a plain zero-initialized C address structure.
        let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        ensure!(
            !path.contains(&0) && path.len() < address.sun_path.len(),
            "invalid socket endpoint"
        );
        address.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (out, byte) in address.sun_path.iter_mut().zip(path) {
            *out = *byte as libc::c_char;
        }
        let length = std::mem::offset_of!(libc::sockaddr_un, sun_path) + path.len() + 1;
        #[cfg(target_os = "macos")]
        {
            address.sun_len = length as u8;
        }
        // SAFETY: create a new local stream socket, transferring its ownership immediately.
        #[cfg(target_os = "linux")]
        let kind = libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
        #[cfg(target_os = "macos")]
        let kind = libc::SOCK_STREAM;
        let raw = unsafe { libc::socket(libc::AF_UNIX, kind, 0) };
        ensure!(raw >= 0, "cannot create local socket");
        let socket = unsafe { UnixStream::from_raw_fd(raw) };
        #[cfg(target_os = "macos")]
        {
            // Darwin has no SOCK_CLOEXEC; set the flag before connecting/publishing the socket.
            ensure!(
                unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } == 0,
                "cannot prevent local socket inheritance"
            );
        }
        socket.set_nonblocking(true)?;
        // SAFETY: initialized local address of the exact supplied length; socket is nonblocking.
        let result = unsafe {
            libc::connect(
                socket.as_raw_fd(),
                (&address as *const libc::sockaddr_un).cast(),
                length as libc::socklen_t,
            )
        };
        if result != 0 {
            let error = io::Error::last_os_error();
            ensure!(
                error.raw_os_error() == Some(libc::EINPROGRESS),
                "cannot connect local socket: {error}"
            );
            loop {
                let mut fd = libc::pollfd {
                    fd: socket.as_raw_fd(),
                    events: libc::POLLOUT,
                    revents: 0,
                };
                // SAFETY: read-only readiness query on one retained socket descriptor.
                let ready = unsafe { libc::poll(&mut fd, 1, 0) };
                if ready < 0 {
                    return Err(io::Error::last_os_error().into());
                }
                if ready > 0 {
                    break;
                }
                pause(until)?;
            }
            let mut error: libc::c_int = 0;
            let mut size = std::mem::size_of_val(&error) as libc::socklen_t;
            ensure!(
                unsafe {
                    libc::getsockopt(
                        socket.as_raw_fd(),
                        libc::SOL_SOCKET,
                        libc::SO_ERROR,
                        (&mut error as *mut libc::c_int).cast(),
                        &mut size,
                    )
                } == 0
                    && size as usize == std::mem::size_of_val(&error),
                "cannot inspect socket connection"
            );
            ensure!(error == 0, "cannot finish local socket connection");
        }
        authenticate(&socket)?;
        Ok(Self(socket))
    }
    pub fn authenticate_client(&self) -> Result<()> {
        authenticate(&self.0)
    }
}
impl Read for Stream {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.0.read(bytes)
    }
}
impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // Revoke the connection even if a fork temporarily retained another descriptor.
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dropping_owner_revokes_a_retained_socket_duplicate() {
        let (socket, mut peer) = UnixStream::pair().unwrap();
        let owner = Stream(socket);
        let _duplicate = owner.0.try_clone().unwrap();
        peer.set_read_timeout(Some(std::time::Duration::from_millis(500)))
            .unwrap();
        drop(owner);
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }
    #[test]
    fn client_and_accepted_socket_are_close_on_exec() {
        let listener = Listener::bind().unwrap();
        let endpoint = listener.endpoint().to_owned();
        let until = Instant::now() + std::time::Duration::from_secs(5);
        let worker = std::thread::spawn(move || listener.accept(until).unwrap());
        let client = Stream::connect(&endpoint, until).unwrap();
        let server = worker.join().unwrap();
        for socket in [&client.0, &server.0] {
            // SAFETY: inspect flags on live retained test sockets.
            let flags = unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_GETFD) };
            assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0);
        }
    }
}
