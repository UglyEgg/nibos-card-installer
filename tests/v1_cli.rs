#![cfg(target_os = "linux")]
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn privileged_entry_rejects_preservation_before_accessing_image_or_target() {
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("untouched-card");
    std::fs::write(&destination, b"retained bytes").unwrap();
    let request = serde_json::json!({
        "image_path": dir.path().join("missing.img.xz"),
        "sums_path": dir.path().join("missing-SHA256SUMS"),
        "compressed_sha256": "", "raw_sha256": "", "mode": "Preserve",
        "target": {
            "stable_path": destination, "device_path": destination,
            "major_minor": "0:0", "diskseq": 1, "size": 14,
            "model": "fixture", "serial": "fixture"
        }
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_nibos-card-installer"))
        .arg("--write-helper-stdin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("fresh installs only"));
    assert!(output.stdout.is_empty());
    assert_eq!(std::fs::read(destination).unwrap(), b"retained bytes");
}

#[test]
fn experimental_preservation_probe_is_not_a_v1_command() {
    let output = Command::new(env!("CARGO_BIN_EXE_nibos-card-installer"))
        .arg("--probe-helper")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown option"));
}

#[test]
fn helper_rejects_oversized_request_without_echoing_its_contents() {
    for option in ["--write-helper-stdin", "--backup-helper-stdin"] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_nibos-card-installer"))
            .arg(option)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(&vec![b'x'; 65537]);
        let output = child.wait_with_output().unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("request too large"));
        assert!(output.stderr.len() < 512);
    }
}

#[test]
fn large_target_confirmation_is_enforced_before_image_or_target_access() {
    let limit = nibos_card_installer::target::LARGE_TARGET_BYTES;
    for (size, ack, needs_confirmation) in [
        (limit, false, false),
        (limit + 1, false, true),
        (limit + 1, true, false),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("untouched-target");
        std::fs::write(&destination, b"retained").unwrap();
        let request = serde_json::json!({
            "image_path":directory.path().join("missing.img.xz"), "sums_path":directory.path().join("missing-SHA256SUMS"),
            "compressed_sha256":"", "raw_sha256":"", "mode":"Fresh", "large_target_ack":ack,
            "target":{"stable_path":destination,"device_path":destination,"major_minor":"0:0", "diskseq":1,
                "size":size,"model":"fixture","serial":"fixture"}
        });
        let mut child = Command::new(env!("CARGO_BIN_EXE_nibos-card-installer"))
            .arg("--write-helper-stdin")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(request.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(!output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr).contains("additional confirmation"),
            needs_confirmation
        );
        assert_eq!(std::fs::read(destination).unwrap(), b"retained");
    }
}

#[test]
fn local_cli_rejects_special_and_oversized_checksum_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("dslot-test-rg-ds-plus.img.xz");
    std::fs::write(&image, b"deliberately invalid XZ").unwrap();
    let sums = dir.path().join("SHA256SUMS");
    std::fs::File::create(&sums)
        .unwrap()
        .set_len(nibos_card_installer::image::MAX_CHECKSUM_BYTES + 1)
        .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_nibos-card-installer"))
        .arg("--inspect")
        .arg(&image)
        .arg(&sums)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("4 MiB"));
    std::fs::remove_file(&sums).unwrap();
    let path = std::ffi::CString::new(sums.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: valid disposable FIFO path; no device access.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let mut child = Command::new(env!("CARGO_BIN_EXE_nibos-card-installer"))
        .arg("--inspect")
        .arg(&image)
        .arg(&sums)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let started = std::time::Instant::now();
    while child.try_wait().unwrap().is_none() {
        if started.elapsed() > std::time::Duration::from_secs(3) {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("checksum FIFO blocked the real CLI");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("regular"));
}

#[test]
fn helper_cancel_and_controller_eof_interrupt_image_preflight_before_target_access() {
    use std::io::BufRead;
    use std::time::{Duration, Instant};
    for disconnect in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("dslot-test-rg-ds-plus.img.xz");
        // Sparse regular input keeps preflight observable without storing an image.
        std::fs::File::create(&image)
            .unwrap()
            .set_len(512 * 1024 * 1024)
            .unwrap();
        let sums = dir.path().join("SHA256SUMS");
        std::fs::write(
            &sums,
            format!("{}  dslot-test-rg-ds-plus.img.xz\n", "0".repeat(64)),
        )
        .unwrap();
        let destination = dir.path().join("untouched-target");
        std::fs::write(&destination, b"retained sentinel").unwrap();
        let request = serde_json::json!({"image_path":image,"sums_path":sums,
            "compressed_sha256":"0".repeat(64),"raw_sha256":"0".repeat(64),"mode":"Fresh",
            "target":{"stable_path":destination,"device_path":destination,"major_minor":"0:0",
                "diskseq":1,"size":16_000_000_000u64,"model":"fixture","serial":"fixture"}});
        let mut child = Command::new(env!("CARGO_BIN_EXE_nibos-card-installer"))
            .arg("--write-helper-stdin")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        writeln!(input, "{request}").unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            for line in std::io::BufReader::new(stdout).lines() {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let first = rx.recv_timeout(Duration::from_secs(3));
        if first.is_err() {
            child.kill().unwrap();
            child.wait().unwrap();
            reader.join().unwrap();
            panic!("helper emitted no preflight phase");
        }
        let event: serde_json::Value = serde_json::from_str(&first.unwrap().unwrap()).unwrap();
        assert_eq!(event["phase"], "checking compressed image");
        if !disconnect {
            input.write_all(b"cancel\n").unwrap();
        }
        drop(input);
        let started = Instant::now();
        while child.try_wait().unwrap().is_none() {
            if started.elapsed() > Duration::from_secs(3) {
                child.kill().unwrap();
                child.wait().unwrap();
                reader.join().unwrap();
                panic!("helper ignored preflight stop");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
        reader.join().unwrap();
        assert!(!output.status.success());
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        assert!(diagnostic.contains("operation cancelled"), "{diagnostic}");
        assert!(!diagnostic.contains("SHA-256 does not match"));
        assert_eq!(std::fs::read(destination).unwrap(), b"retained sentinel");
    }
}
