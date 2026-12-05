#![cfg(target_os = "linux")]
//! Native helper entry points only; every target is a disposable regular file.
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn dedicated_helper_has_no_gui_or_arbitrary_command_entry() {
    let executable = env!("CARGO_BIN_EXE_nibos-card-helper");
    let output = Command::new(executable)
        .arg("--protocol-version")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"1\n");
    for args in [
        vec![],
        vec!["/bin/sh"],
        vec!["--inspect"],
        vec!["--protocol-version", "extra"],
    ] {
        let output = Command::new(executable).args(args).output().unwrap();
        assert!(!output.status.success());
    }
}

#[test]
fn dedicated_helper_rejects_preservation_and_oversized_requests_before_target_access() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("untouched");
    std::fs::write(&target, b"retained sentinel").unwrap();
    let request = serde_json::json!({"image_path":"missing","sums_path":"missing", "compressed_sha256":"", "raw_sha256":"", "mode":"Preserve", "target":{"stable_path":target,"device_path":target,"major_minor":"0:0","diskseq":1,"size":16_000_000_000u64,"model":"fixture","serial":"fixture"}});
    for (input, expected) in [
        (request.to_string(), "fresh installs only"),
        ("x".repeat(65537), "request too large"),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_nibos-card-helper"))
            .arg("--write-helper-stdin")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let output = child.wait_with_output().unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(expected));
        assert!(output.stdout.is_empty());
        assert_eq!(std::fs::read(&target).unwrap(), b"retained sentinel");
    }
}

#[test]
fn standard_frontend_build_does_not_enable_development_elevation() {
    let output = Command::new(env!("CARGO_BIN_EXE_nibos-card-installer"))
        .arg("--build-info")
        .output()
        .unwrap();
    assert!(output.status.success());
    let info: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(info["dev_self_helper"], cfg!(feature = "dev-self-helper"));
    assert_eq!(info["protocol"], "1");
}
