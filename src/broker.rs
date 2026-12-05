//! Unprivileged session-bus bridge. Only the installed native helper may elevate.
//! Client paths are never opened by the host: image inputs cross as regular-file FDs.
use crate::{backend, cancel, helper, image, operation, target, write};
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{BufReader, Read, Seek, Write},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use zbus::{
    blocking::{Connection, Proxy},
    message::Header,
    zvariant::OwnedFd as BusFd,
};

pub const NAME: &str = "io.github.UglyEgg.NibosCardHost1";
pub const PATH: &str = "/io/github/UglyEgg/NibosCardHost1";
const REQUEST_LIMIT: usize = 64 * 1024;
const IMAGE_LIMIT: u64 = 32 * 1024 * 1024 * 1024;
type Pipes = (BusFd, BusFd, BusFd, BusFd);
type Launcher = dyn Fn(backend::Operation) -> Result<Command> + Send + Sync;

fn bounded(request: &str) -> Result<()> {
    ensure!(
        request.len() < REQUEST_LIMIT && !request.contains('\n'),
        "invalid broker request framing"
    );
    Ok(())
}
fn regular(fd: BusFd, limit: u64) -> Result<File> {
    let file = File::from(OwnedFd::from(fd));
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() <= limit,
        "broker input must be a bounded regular file"
    );
    Ok(file)
}
fn descriptor(file: File) -> BusFd {
    BusFd::from(OwnedFd::from(file))
}
// One-way kernel capabilities: cancellation and completion cannot reset each other.
fn pipe() -> Result<(File, File)> {
    let mut fds = [-1; 2];
    // SAFETY: pipe2 initializes two distinct owned descriptors on success.
    ensure!(
        unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } == 0,
        "cannot create broker pipe"
    );
    // SAFETY: both descriptors were returned by pipe2 and have no other Rust owner.
    Ok(unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) })
}
fn failed(error: anyhow::Error) -> zbus::fdo::Error {
    zbus::fdo::Error::Failed(error.to_string())
}

struct Permit(Arc<AtomicBool>);
impl Permit {
    fn acquire(busy: &Arc<AtomicBool>) -> Result<Self> {
        ensure!(
            !busy.swap(true, Ordering::SeqCst),
            "another host card operation is running"
        );
        Ok(Self(busy.clone()))
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

pub struct Host {
    busy: Arc<AtomicBool>,
    launcher: Arc<Launcher>,
}
impl Default for Host {
    fn default() -> Self {
        Self {
            busy: Arc::new(AtomicBool::new(false)),
            launcher: Arc::new(backend::native_command),
        }
    }
}

async fn caller(connection: &zbus::Connection, header: &Header<'_>) -> zbus::fdo::Result<String> {
    let sender = header
        .sender()
        .ok_or_else(|| zbus::fdo::Error::AccessDenied("missing bus sender".into()))?
        .to_string();
    let bus = zbus::Proxy::new(
        connection,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    )
    .await?;
    let uid: u32 = bus
        .call("GetConnectionUnixUser", &(sender.as_str(),))
        .await?;
    // SAFETY: geteuid only reads the service credential; no caller-supplied UID is trusted.
    if uid != unsafe { libc::geteuid() } {
        return Err(zbus::fdo::Error::AccessDenied("foreign bus user".into()));
    }
    Ok(sender)
}

#[zbus::interface(name = "io.github.UglyEgg.NibosCardHost1")]
impl Host {
    async fn version(
        &self,
        #[zbus(connection)] c: &zbus::Connection,
        #[zbus(header)] h: Header<'_>,
    ) -> zbus::fdo::Result<String> {
        caller(c, &h).await?;
        Ok(helper::PROTOCOL_VERSION.into())
    }
    async fn inventory(
        &self,
        #[zbus(connection)] c: &zbus::Connection,
        #[zbus(header)] h: Header<'_>,
    ) -> zbus::fdo::Result<String> {
        caller(c, &h).await?;
        let entries = target::inventory().map_err(failed)?;
        serde_json::to_string(&entries)
            .map_err(|_| zbus::fdo::Error::Failed("cannot encode inventory".into()))
    }
    async fn eject(
        &self,
        request: &str,
        #[zbus(connection)] c: &zbus::Connection,
        #[zbus(header)] h: Header<'_>,
    ) -> zbus::fdo::Result<()> {
        caller(c, &h).await?;
        bounded(request).map_err(failed)?;
        let _permit = Permit::acquire(&self.busy).map_err(failed)?;
        let selected: target::Target = serde_json::from_str(request)
            .context("invalid eject request")
            .map_err(failed)?;
        crate::eject::eject(&selected).map_err(failed)
    }
    async fn begin_write(
        &self,
        request: &str,
        image: BusFd,
        sums: BusFd,
        #[zbus(connection)] c: &zbus::Connection,
        #[zbus(header)] h: Header<'_>,
    ) -> zbus::fdo::Result<Pipes> {
        let sender = caller(c, &h).await?;
        bounded(request).map_err(failed)?;
        let request: helper::WriteRequest = serde_json::from_str(request)
            .context("invalid write request")
            .map_err(failed)?;
        if request.mode != write::DataMode::Fresh {
            return Err(zbus::fdo::Error::InvalidArgs("fresh installs only".into()));
        }
        let name = request
            .image_path
            .file_name()
            .and_then(|n| n.to_str())
            .context("invalid image filename")
            .map_err(failed)?;
        image::filename_identity(std::path::Path::new(name)).map_err(failed)?;
        let image = regular(image, IMAGE_LIMIT).map_err(failed)?;
        let sums = regular(sums, image::MAX_CHECKSUM_BYTES).map_err(failed)?;
        self.start(
            Job::Write {
                request,
                image,
                sums,
            },
            sender,
            Connection::from(c.clone()),
        )
        .map_err(failed)
    }
    async fn begin_backup(
        &self,
        request: &str,
        #[zbus(connection)] c: &zbus::Connection,
        #[zbus(header)] h: Header<'_>,
    ) -> zbus::fdo::Result<Pipes> {
        let sender = caller(c, &h).await?;
        bounded(request).map_err(failed)?;
        let request: helper::BackupRequest = serde_json::from_str(request)
            .context("invalid backup request")
            .map_err(failed)?;
        self.start(Job::Backup(request), sender, Connection::from(c.clone()))
            .map_err(failed)
    }
}

enum Job {
    Write {
        request: helper::WriteRequest,
        image: File,
        sums: File,
    },
    Backup(helper::BackupRequest),
}
impl Host {
    fn start(&self, job: Job, sender: String, connection: Connection) -> Result<Pipes> {
        let permit = Permit::acquire(&self.busy)?;
        let action = match &job {
            Job::Write { .. } => backend::Operation::Write,
            Job::Backup(_) => backend::Operation::Backup,
        };
        let command = (self.launcher)(action)?;
        let (control, control_client) = pipe()?;
        let (data_client, mut data) = pipe()?;
        let (errors_client, mut errors) = pipe()?;
        let (status_client, mut status) = pipe()?;
        std::thread::Builder::new()
            .name("card-host-operation".into())
            .spawn(move || {
                let _permit = permit;
                let cancel = Arc::new(AtomicBool::new(false));
                let finished = Arc::new(AtomicBool::new(false));
                let flag = cancel.clone();
                let done = finished.clone();
                let monitor = std::thread::Builder::new()
                    .name("card-operation-owner".into())
                    .spawn(move || watch_owner(control, connection, &sender, &flag, &done));
                let result = match &monitor {
                    Ok(_) => run_job(job, &mut data, &mut errors, &cancel, command),
                    Err(error) => Err(anyhow::anyhow!("cannot monitor operation owner: {error}")),
                };
                if let Err(error) = &result {
                    let _ = writeln!(errors, "Host card operation failed: {error:#}");
                }
                // Completion belongs to the exact helper exit, never just data-pipe EOF.
                let _ = status.write_all(if result.is_ok() { b"ok\n" } else { b"failed\n" });
                finished.store(true, Ordering::SeqCst);
                if let Ok(thread) = monitor {
                    let _ = thread.join();
                }
            })?;
        Ok((
            descriptor(control_client),
            descriptor(data_client),
            descriptor(errors_client),
            descriptor(status_client),
        ))
    }
}

fn watch_owner(
    mut control: File,
    connection: Connection,
    sender: &str,
    cancel: &AtomicBool,
    finished: &AtomicBool,
) {
    while !finished.load(Ordering::SeqCst) {
        let mut fd = libc::pollfd {
            fd: control.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one live owned pipe descriptor, bounded wait and stack pollfd.
        let ready = unsafe { libc::poll(&mut fd, 1, 100) };
        if ready < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        if ready != 0 {
            if ready > 0 {
                let _ = control.read(&mut [0; 64]);
            }
            cancel.store(true, Ordering::SeqCst);
            return;
        }
        let alive = Proxy::new(
            &connection,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
        )
        .and_then(|p| p.call::<_, _, bool>("NameHasOwner", &(sender,)));
        if !matches!(alive, Ok(true)) {
            cancel.store(true, Ordering::SeqCst);
            return;
        }
    }
}

fn copy_input(
    mut input: File,
    output: &std::path::Path,
    limit: u64,
    cancel: &AtomicBool,
) -> Result<()> {
    input.rewind()?;
    let mut output = File::create(output)?;
    let mut buffer = vec![0; 1024 * 1024];
    let mut copied = 0u64;
    loop {
        cancel::Check::check(cancel)?;
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        copied += count as u64;
        ensure!(copied <= limit, "broker input grew beyond limit");
        output.write_all(&buffer[..count])?;
    }
    Ok(())
}

fn run_job(
    job: Job,
    data: &mut File,
    errors: &mut File,
    cancel: &AtomicBool,
    mut command: Command,
) -> Result<()> {
    let directory = tempfile::Builder::new().prefix("nibos-host-").tempdir()?;
    let request = match job {
        Job::Write {
            mut request,
            image,
            sums,
        } => {
            writeln!(
                data,
                "{{\"phase\":\"staging image\",\"done\":0,\"total\":1}}"
            )?;
            let name = request
                .image_path
                .file_name()
                .context("missing image filename")?;
            let host_image = directory.path().join(name);
            let host_sums = directory.path().join("SHA256SUMS");
            copy_input(image, &host_image, IMAGE_LIMIT, cancel)?;
            copy_input(sums, &host_sums, image::MAX_CHECKSUM_BYTES, cancel)?;
            request.image_path = host_image;
            request.sums_path = host_sums;
            serde_json::to_string(&request)?
        }
        Job::Backup(request) => serde_json::to_string(&request)?,
    };
    cancel::Check::check(cancel)?;
    operation::isolate_descriptors(&mut command);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::from(OwnedFd::from(data.try_clone()?)))
        .stderr(Stdio::from(OwnedFd::from(errors.try_clone()?)))
        .spawn()
        .context("start authorized native helper")?;
    let mut stdin = child.stdin.take().expect("piped helper stdin");
    let sent = (|| -> Result<()> {
        // Nonblocking request delivery keeps owner cancellation observable before authorization.
        // SAFETY: fcntl operates on this live owned pipe; it does not change the child reader.
        let flags = unsafe { libc::fcntl(stdin.as_raw_fd(), libc::F_GETFL) };
        ensure!(
            flags >= 0
                && unsafe {
                    libc::fcntl(stdin.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK)
                } == 0,
            "cannot configure helper pipe"
        );
        let framed = format!("{request}\n");
        let mut left = framed.as_bytes();
        while !left.is_empty() {
            cancel::Check::check(cancel)?;
            match stdin.write(left) {
                Ok(n) if n > 0 => left = &left[n..],
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                Err(e) => return Err(e.into()),
                _ => anyhow::bail!("helper request pipe closed"),
            }
        }
        Ok(())
    })();
    if sent.is_err() {
        drop(stdin);
    } else {
        loop {
            if cancel.load(Ordering::SeqCst) {
                let _ = stdin.write_all(b"cancel\n");
                break;
            }
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {}
                Err(_) => break,
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        drop(stdin);
    }
    let status = child.wait().context("wait for exact native helper")?;
    sent?;
    ensure!(status.success(), "native helper exited unsuccessfully");
    Ok(())
}

pub fn serve() -> Result<()> {
    // SAFETY: read-only credential query. A root broker is a deployment error.
    ensure!(
        unsafe { libc::geteuid() } != 0,
        "the host broker must run as the desktop user"
    );
    let _connection = zbus::blocking::connection::Builder::session()?
        .method_timeout(Duration::from_secs(1))
        .max_queued(32)
        .name(NAME)?
        .serve_at(PATH, Host::default())?
        .build()?;
    loop {
        std::thread::park();
    }
}

fn connection() -> Result<Connection> {
    let c = zbus::blocking::connection::Builder::session()?
        .method_timeout(Duration::from_secs(120))
        .build()?;
    let bus = Proxy::new(
        &c,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    )?;
    let uid: u32 = bus.call("GetConnectionUnixUser", &(NAME,)).or_else(|_| {
        let _: bool = bus
            .call("StartServiceByName", &(NAME, 0u32))
            .map(|_: u32| true)?;
        bus.call("GetConnectionUnixUser", &(NAME,))
    })?;
    // SAFETY: compare the actual service bus credential, not a protocol UID field.
    ensure!(
        uid == unsafe { libc::geteuid() },
        "host broker belongs to another user"
    );
    Ok(c)
}
fn proxy(c: &Connection) -> Result<Proxy<'_>> {
    Ok(Proxy::new(c, NAME, PATH, NAME)?)
}
pub fn inventory() -> Result<Vec<target::InventoryEntry>> {
    let c = connection()?;
    let text: String = proxy(&c)?.call("Inventory", &())?;
    ensure!(
        text.len() <= 1024 * 1024,
        "host inventory response too large"
    );
    Ok(serde_json::from_str(&text)?)
}
pub fn eject(selected: &target::Target) -> Result<()> {
    let c = connection()?;
    proxy(&c)?.call::<_, _, ()>("Eject", &(serde_json::to_string(selected)?,))?;
    Ok(())
}

/// Runs only as an unprivileged sandbox child; existing supervisors retain their protocol.
pub fn client(write: bool) -> Result<()> {
    let mut input = BufReader::new(std::io::stdin());
    let (request, controlled) = operation::read_request(&mut input)?;
    let request = request.trim_end();
    bounded(request)?;
    let c = connection()?;
    let p = proxy(&c)?;
    let (control, data, errors, status): Pipes = if write {
        let request_value: helper::WriteRequest = serde_json::from_str(request)?;
        let image = image::open_regular(&request_value.image_path)?;
        let sums = image::open_regular(&request_value.sums_path)?;
        p.call(
            "BeginWrite",
            &(
                request,
                BusFd::from(OwnedFd::from(image)),
                BusFd::from(OwnedFd::from(sums)),
            ),
        )?
    } else {
        p.call("BeginBackup", &(request,))?
    };
    let control = File::from(OwnedFd::from(control));
    let mut data = File::from(OwnedFd::from(data));
    let mut errors = File::from(OwnedFd::from(errors));
    let finished = Arc::new(AtomicBool::new(false));
    let stop = finished.clone();
    let mut output = control;
    let controller = std::thread::spawn(move || {
        while controlled && !stop.load(Ordering::SeqCst) {
            if input.buffer().is_empty() {
                let mut fd = libc::pollfd {
                    fd: libc::STDIN_FILENO,
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: poll borrows one valid stdin descriptor and bounded stack buffer.
                let ready = unsafe { libc::poll(&mut fd, 1, 100) };
                if ready == 0 {
                    continue;
                }
                if ready < 0 {
                    if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    let _ = output.write_all(b"cancel\n");
                    return;
                }
                if stop.load(Ordering::SeqCst) {
                    return;
                }
            }
            let _ = input.read(&mut [0]);
            let _ = output.write_all(b"cancel\n");
            return;
        }
    });
    let progress =
        std::thread::spawn(move || std::io::copy(&mut data, &mut std::io::stdout().lock()));
    let diagnostics =
        std::thread::spawn(move || std::io::copy(&mut errors, &mut std::io::stderr().lock()));
    let mut acknowledgement = File::from(OwnedFd::from(status));
    let mut status = String::new();
    let status_result = Read::by_ref(&mut acknowledgement)
        .take(16)
        .read_to_string(&mut status);
    finished.store(true, Ordering::SeqCst);
    controller
        .join()
        .map_err(|_| anyhow::anyhow!("broker control thread failed"))?;
    progress
        .join()
        .map_err(|_| anyhow::anyhow!("broker data thread failed"))??;
    diagnostics
        .join()
        .map_err(|_| anyhow::anyhow!("broker diagnostic thread failed"))??;
    status_result?;
    ensure!(
        status == "ok\n",
        "host operation did not complete successfully"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::PathBuf, process::Child};
    struct Bus {
        child: Child,
        address: String,
    }
    impl Bus {
        fn new() -> Self {
            let mut command = Command::new("dbus-daemon");
            operation::isolate_descriptors(&mut command);
            let mut child = command
                .args(["--session", "--nofork", "--print-address=1"])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let mut address = String::new();
            std::io::BufRead::read_line(
                &mut BufReader::new(child.stdout.take().unwrap()),
                &mut address,
            )
            .unwrap();
            Self {
                child,
                address: address.trim().into(),
            }
        }
        fn connect(&self) -> Connection {
            zbus::blocking::connection::Builder::address(self.address.as_str())
                .unwrap()
                .method_timeout(Duration::from_secs(3))
                .build()
                .unwrap()
        }
        fn serve(&self, host: Host) -> Connection {
            zbus::blocking::connection::Builder::address(self.address.as_str())
                .unwrap()
                .method_timeout(Duration::from_secs(1))
                .name(NAME)
                .unwrap()
                .serve_at(PATH, host)
                .unwrap()
                .build()
                .unwrap()
        }
    }
    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
    fn backup_request() -> String {
        serde_json::json!({"target":{"stable_path":"/fixture-only","device_path":"/fixture-only","size":16_000_000_000u64,
            "diskseq":1,"major_minor":"0:0","serial":"fixture","model":"fixture"}}).to_string()
    }
    fn host(script: &str, marker: &std::path::Path) -> Host {
        let script = script.to_string();
        let marker = marker.to_path_buf();
        Host {
            busy: Arc::new(AtomicBool::new(false)),
            launcher: Arc::new(move |_| {
                let mut command = Command::new("python3");
                command.args(["-c", &script]).arg(&marker);
                Ok(command)
            }),
        }
    }
    fn read_result(data: BusFd, errors: BusFd, status: BusFd) -> (String, Vec<u8>, String) {
        let mut data = File::from(OwnedFd::from(data));
        let mut errors = File::from(OwnedFd::from(errors));
        let mut status_file = File::from(OwnedFd::from(status));
        // Poll before each short fixture read: a hung fixture is not a passing oracle.
        for file in [&data, &errors, &status_file] {
            let mut fd = libc::pollfd {
                fd: file.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one borrowed live descriptor and bounded timeout.
            assert!(
                unsafe { libc::poll(&mut fd, 1, 3000) } > 0,
                "broker fixture did not finish"
            );
        }
        let mut bytes = Vec::new();
        data.read_to_end(&mut bytes).unwrap();
        let mut diagnostic = String::new();
        errors.read_to_string(&mut diagnostic).unwrap();
        let mut status = String::new();
        status_file.read_to_string(&mut status).unwrap();
        (status, bytes, diagnostic)
    }
    #[test]
    fn actual_bus_transfers_regular_fds_and_rewrites_only_private_host_paths() {
        let bus = Bus::new();
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("path");
        let service = bus.serve(host(
            r#"
import json,pathlib,sys
r=json.loads(sys.stdin.readline())
p=pathlib.Path(r['image_path']); s=pathlib.Path(r['sums_path'])
assert p.name == 'dslot-test-rg-ds-plus.img.xz'
assert p.read_bytes() == b'fixture compressed bytes'
assert s.read_bytes() == b'fixture checksum bytes'
assert p.parent == s.parent and p.parent.name.startswith('nibos-host-')
pathlib.Path(sys.argv[1]).write_text(str(p.parent))
print('{"phase":"complete","done":8,"total":8}', flush=True)
"#,
            &marker,
        ));
        let client = bus.connect();
        let p = proxy(&client).unwrap();
        assert_eq!(p.call::<_, _, String>("Version", &()).unwrap(), "1");
        let image = dir.path().join("caller-image");
        let sums = dir.path().join("caller-sums");
        std::fs::write(&image, b"fixture compressed bytes").unwrap();
        std::fs::write(&sums, b"fixture checksum bytes").unwrap();
        let mut request: serde_json::Value = serde_json::from_str(&backup_request()).unwrap();
        request["image_path"] = "/not-a-host-path/dslot-test-rg-ds-plus.img.xz".into();
        request["sums_path"] = "/not-a-host-path/SHA256SUMS".into();
        request["compressed_sha256"] = "a".repeat(64).into();
        request["raw_sha256"] = "b".repeat(64).into();
        request["mode"] = "Fresh".into();
        let fds = (
            BusFd::from(OwnedFd::from(File::open(&image).unwrap())),
            BusFd::from(OwnedFd::from(File::open(&sums).unwrap())),
        );
        let pipes: Pipes = p
            .call("BeginWrite", &(request.to_string(), fds.0, fds.1))
            .unwrap();
        let (_control, data, errors, status) = pipes;
        let (status, bytes, diagnostic) = read_result(data, errors, status);
        assert_eq!(status, "ok\n");
        assert!(diagnostic.is_empty(), "{diagnostic}");
        assert!(String::from_utf8(bytes).unwrap().contains("complete"));
        assert!(!PathBuf::from(std::fs::read_to_string(marker).unwrap()).exists());
        service.close().unwrap();
    }
    #[test]
    fn nonregular_or_oversized_input_fails_before_any_job_or_authorization() {
        let bus = Bus::new();
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("must-not-run");
        let service = bus.serve(host(
            "import pathlib,sys;pathlib.Path(sys.argv[1]).write_text('BAD')",
            &marker,
        ));
        let client = bus.connect();
        let p = proxy(&client).unwrap();
        let mut request: serde_json::Value = serde_json::from_str(&backup_request()).unwrap();
        request["image_path"] = "/not-host/dslot-test-rg-ds-plus.img.xz".into();
        request["sums_path"] = "/not-host/SHA256SUMS".into();
        request["compressed_sha256"] = "a".repeat(64).into();
        request["raw_sha256"] = "b".repeat(64).into();
        request["mode"] = "Fresh".into();
        let sums = tempfile::tempfile().unwrap();
        let (socket, _peer) = pipe().unwrap();
        let result: zbus::Result<Pipes> = p.call(
            "BeginWrite",
            &(
                request.to_string(),
                descriptor(socket),
                BusFd::from(OwnedFd::from(sums)),
            ),
        );
        assert!(result.is_err());
        let huge = "x".repeat(REQUEST_LIMIT);
        assert!(p.call::<_, _, Pipes>("BeginBackup", &(huge,)).is_err());
        assert!(!marker.exists());
        service.close().unwrap();
    }
    #[test]
    fn helper_failure_cannot_be_confused_with_data_eof_success() {
        let bus = Bus::new();
        let dir = tempfile::tempdir().unwrap();
        let service = bus.serve(host(
            "import sys;sys.stdin.readline();sys.stdout.write('partial');sys.exit(2)",
            &dir.path().join("unused"),
        ));
        let client = bus.connect();
        let p = proxy(&client).unwrap();
        let pipes: Pipes = p.call("BeginBackup", &(backup_request(),)).unwrap();
        let (_control, data, errors, status) = pipes;
        let (status, bytes, diagnostic) = read_result(data, errors, status);
        assert_eq!(status, "failed\n");
        assert_eq!(bytes, b"partial");
        assert!(diagnostic.contains("unsuccessfully"));
        service.close().unwrap();
    }
    #[test]
    fn cancel_control_eof_and_owner_disconnect_stop_retained_operations() {
        for stop_mode in ["bus", "cancel", "eof"] {
            let bus = Bus::new();
            let dir = tempfile::tempdir().unwrap();
            let marker = dir.path().join("cleaned");
            let service = bus.serve(host(
                r#"
import pathlib,sys
sys.stdin.readline(); print('ready',flush=True)
assert sys.stdin.readline().strip() == 'cancel'
pathlib.Path(sys.argv[1]).write_text('cleaned');sys.exit(2)
"#,
                &marker,
            ));
            let client = bus.connect();
            let p = proxy(&client).unwrap();
            let (control, data, errors, status): Pipes =
                p.call("BeginBackup", &(backup_request(),)).unwrap();
            let mut control = File::from(OwnedFd::from(control));
            let mut data = File::from(OwnedFd::from(data));
            let mut ready = [0; 6];
            data.read_exact(&mut ready).unwrap();
            assert_eq!(&ready, b"ready\n");
            let other = bus.connect();
            let q = proxy(&other).unwrap();
            assert!(
                q.call::<_, _, Pipes>("BeginBackup", &(backup_request(),))
                    .is_err()
            );
            assert!(q.call::<_, _, ()>("Cancel", &()).is_err()); // No guessable cross-caller cancellation API.
            assert!(!marker.exists());
            match stop_mode {
                "bus" => {
                    drop(p);
                    client.close().unwrap();
                }
                "cancel" => {
                    control.write_all(b"cancel\n").unwrap();
                }
                _ => {
                    drop(control);
                }
            }
            let result = read_result(descriptor(data), errors, status);
            assert_eq!(result.0, "failed\n");
            assert_eq!(std::fs::read(marker).unwrap(), b"cleaned");
            service.close().unwrap();
        }
    }
}
