//! Disposable regular-file ownership/lifecycle proof. Not a privileged or device helper.
use nibos_card_installer::platform::regular_lease::{Busy, Review};
use std::{
    fs,
    io::Read,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

#[test]
#[ignore = "subprocess fixture invoked by parent tests with owned temporary files"]
fn lease_child_fixture() {
    let path = std::env::var_os("NIBOS_LEASE_FILE").expect("fixture file");
    let ready = std::env::var_os("NIBOS_LEASE_READY").expect("fixture marker");
    let mode = std::env::var("NIBOS_LEASE_MODE").expect("fixture mode");
    let review = Review::open(Path::new(&path)).unwrap();
    if mode == "try" {
        let result = match review.try_lock() {
            Ok(_lease) => "acquired",
            Err(error) if error.is::<Busy>() => "busy",
            Err(error) => panic!("{error:#}"),
        };
        fs::write(ready, result).unwrap();
    } else {
        let mut lease = review.try_lock().unwrap();
        lease.verify().unwrap();
        fs::write(ready, b"held").unwrap();
        let mut stop = [0];
        let _ = std::io::stdin().read(&mut stop);
        lease.verify().unwrap();
    }
}

fn child(path: &Path, marker: &Path, mode: &str) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "lease_child_fixture", "--nocapture"])
        .env("NIBOS_LEASE_FILE", path)
        .env("NIBOS_LEASE_READY", marker)
        .env("NIBOS_LEASE_MODE", mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(fs::File::create(marker.with_extension("stderr")).unwrap())
        .spawn()
        .unwrap()
}
fn ready(child: &mut Child, marker: &Path) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !marker.exists() && Instant::now() < deadline {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if !marker.exists() {
        let _ = child.kill();
        let _ = child.wait();
        let diagnostics = fs::read_to_string(marker.with_extension("stderr")).unwrap_or_default();
        panic!("lease fixture did not become ready: {diagnostics}");
    }
}
fn finished(child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "fixture failed: {status}");
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    panic!("lease fixture did not exit after caller EOF");
}

#[test]
fn independent_process_cannot_lock_until_current_owner_drops() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file");
    let marker = dir.path().join("ready");
    fs::write(&path, b"fixture").unwrap();
    let lease = Review::open(&path).unwrap().try_lock().unwrap();
    let mut contender = child(&path, &marker, "try");
    ready(&mut contender, &marker);
    finished(&mut contender);
    assert_eq!(fs::read(&marker).unwrap(), b"busy");
    drop(lease);
    fs::remove_file(&marker).unwrap();
    let mut contender = child(&path, &marker, "try");
    ready(&mut contender, &marker);
    finished(&mut contender);
    assert_eq!(fs::read(&marker).unwrap(), b"acquired");
}

#[test]
fn caller_eof_and_owner_process_death_release_file_locks() {
    for abrupt in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        let marker = dir.path().join("ready");
        fs::write(&path, b"fixture").unwrap();
        let mut owner = child(&path, &marker, "hold");
        ready(&mut owner, &marker);
        assert!(
            Review::open(&path)
                .unwrap()
                .try_lock()
                .unwrap_err()
                .is::<Busy>()
        );
        if abrupt {
            owner.kill().unwrap();
            owner.wait().unwrap();
        } else {
            drop(owner.stdin.take());
            finished(&mut owner);
        }
        Review::open(&path).unwrap().try_lock().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"fixture");
    }
}
