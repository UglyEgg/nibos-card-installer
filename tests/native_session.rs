//! Native IPC with disposable regular files and unprivileged child processes only.
use nibos_card_installer::platform::{
    native_session::{self, Channel, Listener, Offer, Request, Response},
    regular_lease::{Busy, Review},
};
use std::{
    fs,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
const TIMEOUT: Duration = Duration::from_secs(10);
struct Worker(Child);
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[test]
#[ignore = "unprivileged IPC worker used by parent tests with disposable regular files"]
fn session_worker_fixture() {
    let root = std::env::var_os("NIBOS_SESSION_FIXTURE").unwrap();
    let root = Path::new(&root);
    let review = Review::open(&root.join("file")).unwrap();
    let listener = Listener::bind().unwrap();
    publish(root, "endpoint", listener.endpoint().as_bytes());
    let result = listener
        .accept(Duration::from_secs(
            std::env::var("NIBOS_SESSION_SECONDS")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(10),
        ))
        .and_then(|channel| native_session::serve_review(channel, review));
    publish(root, "result", format!("{result:?}").as_bytes());
}
fn publish(root: &Path, name: &str, bytes: &[u8]) {
    let pending = root.join(format!("{name}.pending"));
    fs::write(&pending, bytes).unwrap();
    fs::rename(pending, root.join(name)).unwrap();
}
fn spawn(root: &Path) -> Worker {
    Worker(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "session_worker_fixture",
                "--nocapture",
            ])
            .env("NIBOS_SESSION_FIXTURE", root)
            .env("NIBOS_SESSION_SECONDS", "3")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(fs::File::create(root.join("stderr")).unwrap())
            .spawn()
            .unwrap(),
    )
}
fn wait(worker: &mut Worker, path: &Path) {
    let until = Instant::now() + Duration::from_secs(20);
    while !path.exists() && Instant::now() < until {
        if worker.0.try_wait().unwrap().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        path.exists(),
        "fixture failed: {}",
        fs::read_to_string(path.parent().unwrap().join("stderr")).unwrap_or_default()
    );
}
fn fixture() -> (tempfile::TempDir, Worker, Channel, Offer) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("file"), b"fixture").unwrap();
    let mut worker = spawn(dir.path());
    wait(&mut worker, &dir.path().join("endpoint"));
    let endpoint = fs::read_to_string(dir.path().join("endpoint")).unwrap();
    let mut channel = Channel::connect(&endpoint, TIMEOUT).unwrap();
    let offer = channel.receive::<Offer>().unwrap().unwrap();
    assert_eq!(offer.version, 2);
    assert_eq!(offer.capacity, 7);
    (dir, worker, channel, offer)
}
fn result(dir: &Path, worker: &mut Worker) -> String {
    wait(worker, &dir.join("result"));
    fs::read_to_string(dir.join("result")).unwrap()
}
#[test]
fn authenticated_session_owns_file_until_release_acknowledgement() {
    let (dir, mut worker, mut channel, offer) = fixture();
    assert!(
        Review::open(&dir.path().join("file"))
            .unwrap()
            .try_lock()
            .unwrap_err()
            .is::<Busy>()
    );
    channel
        .send(&Request::Check {
            sequence: 1,
            lease: offer.lease,
        })
        .unwrap();
    assert_eq!(
        channel.receive::<Response>().unwrap(),
        Some(Response::Checked { sequence: 1 })
    );
    channel
        .send(&Request::Release {
            sequence: 2,
            lease: offer.lease,
        })
        .unwrap();
    assert_eq!(
        channel.receive::<Response>().unwrap(),
        Some(Response::Released { sequence: 2 })
    );
    Review::open(&dir.path().join("file"))
        .unwrap()
        .try_lock()
        .unwrap();
    assert!(result(dir.path(), &mut worker).contains("Released"));
    assert_eq!(fs::read(dir.path().join("file")).unwrap(), b"fixture");
}
#[test]
fn replay_foreign_lease_unknown_operation_and_cross_session_tokens_are_rejected() {
    let (_old, mut old_worker, old_channel, old_offer) = fixture();
    drop(old_channel);
    let _ = old_worker.0.wait();
    for case in [
        "replay",
        "foreign",
        "unknown",
        "extra_field",
        "cross_session",
    ] {
        let (dir, mut worker, mut channel, offer) = fixture();
        channel
            .send(&Request::Check {
                sequence: 1,
                lease: offer.lease,
            })
            .unwrap();
        assert_eq!(
            channel.receive::<Response>().unwrap(),
            Some(Response::Checked { sequence: 1 })
        );
        let request = match case {
            "replay" => serde_json::json!({"op":"check","sequence":1,"lease":offer.lease}),
            "foreign" => serde_json::json!({"op":"check","sequence":2,"lease":vec![0u8;32]}),
            "extra_field" => {
                serde_json::json!({"op":"check","sequence":2,"lease":offer.lease,"path":"forbidden"})
            }
            "unknown" => {
                serde_json::json!({"op":"write","sequence":2,"lease":offer.lease,"path":"forbidden"})
            }
            _ => serde_json::json!({"op":"check","sequence":2,"lease":old_offer.lease}),
        };
        channel.send(&request).unwrap();
        assert!(channel.receive::<Response>().unwrap().is_none());
        assert!(result(dir.path(), &mut worker).starts_with("Err("));
        Review::open(&dir.path().join("file"))
            .unwrap()
            .try_lock()
            .unwrap();
    }
}
#[test]
fn caller_disappearance_and_worker_death_release_claim_without_success() {
    for kill in [false, true] {
        let (dir, mut worker, channel, _offer) = fixture();
        if kill {
            worker.0.kill().unwrap();
            worker.0.wait().unwrap();
        }
        drop(channel);
        if !kill {
            assert!(result(dir.path(), &mut worker).contains("Abandoned"));
        }
        Review::open(&dir.path().join("file"))
            .unwrap()
            .try_lock()
            .unwrap();
        assert_eq!(fs::read(dir.path().join("file")).unwrap(), b"fixture");
    }
}
#[test]
fn quiet_accept_has_a_deadline_and_cleans_up_endpoint() {
    let listener = Listener::bind().unwrap();
    let endpoint = listener.endpoint().to_owned();
    let start = Instant::now();
    assert!(listener.accept(Duration::from_millis(150)).is_err());
    assert!(start.elapsed() < Duration::from_secs(3));
    assert!(Channel::connect(&endpoint, Duration::from_millis(100)).is_err());
}
#[cfg(unix)]
#[test]
fn partial_and_oversized_wire_frames_release_the_file() {
    // Use actual native socket framing; no input prevalidation in the harness.
    use std::{
        io::{Read, Write},
        os::unix::net::UnixStream,
    };
    for payload in [&[0u8][..], &[0, 0, 32, 0][..], &[0, 0, 0, 3, b'{'][..]] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("file"), b"fixture").unwrap();
        let mut worker = spawn(dir.path());
        wait(&mut worker, &dir.path().join("endpoint"));
        let endpoint = fs::read_to_string(dir.path().join("endpoint")).unwrap();
        let mut socket = UnixStream::connect(endpoint).unwrap();
        socket.write_all(b"NIS2").unwrap();
        let mut ack = [0; 4];
        socket.read_exact(&mut ack).unwrap();
        assert_eq!(&ack, b"NIA2");
        // Drain the offer so the worker is awaiting a request.
        let mut header = [0; 4];
        socket.read_exact(&mut header).unwrap();
        let mut offer = vec![0; u32::from_be_bytes(header) as usize];
        socket.read_exact(&mut offer).unwrap();
        socket.write_all(payload).unwrap();
        socket.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(result(dir.path(), &mut worker).starts_with("Err("));
        Review::open(&dir.path().join("file"))
            .unwrap()
            .try_lock()
            .unwrap();
    }
}

#[test]
fn idle_peer_cannot_hold_the_file_past_the_absolute_session_deadline() {
    let (dir, mut worker, mut channel, _offer) = fixture();
    assert!(channel.receive::<Response>().unwrap().is_none());
    assert!(result(dir.path(), &mut worker).starts_with("Err("));
    Review::open(&dir.path().join("file"))
        .unwrap()
        .try_lock()
        .unwrap();
}

#[test]
fn busy_file_never_receives_a_lease_offer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file");
    fs::write(&path, b"fixture").unwrap();
    let _held = Review::open(&path).unwrap().try_lock().unwrap();
    let mut worker = spawn(dir.path());
    wait(&mut worker, &dir.path().join("endpoint"));
    let endpoint = fs::read_to_string(dir.path().join("endpoint")).unwrap();
    let mut channel = Channel::connect(&endpoint, TIMEOUT).unwrap();
    assert!(channel.receive::<Offer>().unwrap().is_none());
    assert!(result(dir.path(), &mut worker).starts_with("Err("));
}
#[cfg(unix)]
#[test]
fn changed_file_is_rejected_through_the_session_without_a_checked_acknowledgement() {
    use std::io::Write;
    let (dir, mut worker, mut channel, offer) = fixture();
    fs::OpenOptions::new()
        .append(true)
        .open(dir.path().join("file"))
        .unwrap()
        .write_all(b"changed")
        .unwrap();
    channel
        .send(&Request::Check {
            sequence: 1,
            lease: offer.lease,
        })
        .unwrap();
    assert!(channel.receive::<Response>().unwrap().is_none());
    assert!(result(dir.path(), &mut worker).starts_with("Err("));
    Review::open(&dir.path().join("file"))
        .unwrap()
        .try_lock()
        .unwrap();
}

#[test]
#[ignore = "unrelated child kept alive by a parent IPC lifetime test"]
fn unrelated_child_fixture() {
    use std::io::Read;
    let root = std::env::var_os("NIBOS_SESSION_FIXTURE").unwrap();
    publish(Path::new(&root), "unrelated-ready", b"ready");
    let _ = std::io::stdin().read(&mut [0]);
}
#[test]
fn unrelated_exec_child_does_not_keep_a_closed_client_session_alive() {
    let (dir, mut owner, channel, _offer) = fixture();
    let mut unrelated = Worker(
        Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "unrelated_child_fixture"])
            .env("NIBOS_SESSION_FIXTURE", dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait(&mut unrelated, &dir.path().join("unrelated-ready"));
    drop(channel);
    let outcome = result(dir.path(), &mut owner);
    assert!(outcome.contains("Abandoned"), "{outcome}");
    assert!(unrelated.0.try_wait().unwrap().is_none());
    Review::open(&dir.path().join("file"))
        .unwrap()
        .try_lock()
        .unwrap();
}
