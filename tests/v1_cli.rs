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
