//! Test the actual diagnostic executable with synthetic regular files only.
use std::{fs, process::Command};
#[test]
fn topology_cli_protects_all_backing_media_and_rejects_invalid_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("topology fixture.json");
    let binary = env!("CARGO_BIN_EXE_nibos-card-installer");
    for fixture in [
        include_str!("fixtures/topology/macos-apfs.json"),
        include_str!("fixtures/topology/windows-virtual-spanned.json"),
    ] {
        fs::write(&path, fixture).unwrap();
        let output = Command::new(binary)
            .arg("--inspect-native-topology")
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["physical_operations_available"], false);
        for id in ["ssd-a", "ssd-b"] {
            let media = report["media"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["node"] == id)
                .unwrap();
            assert!(
                media["findings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|f| f["reason"] == "system_or_unknown")
            );
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), fixture);
    }
    for bytes in [b"{bad".to_vec(), vec![b' '; 1024 * 1024 + 1]] {
        fs::write(&path, bytes).unwrap();
        let output = Command::new(binary)
            .arg("--inspect-native-topology")
            .arg(&path)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
    let output = Command::new(binary)
        .arg("--inspect-native-topology")
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}
