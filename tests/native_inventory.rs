//! Portable entry-point checks: only synthetic regular files, never live inventory.
use std::{fs, process::Command};

#[test]
fn inspect_native_inventory_cli_is_read_only_and_rejects_bad_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("inventory fixture.json");
    let binary = env!("CARGO_BIN_EXE_nibos-card-installer");
    for fixture in [
        include_str!("fixtures/inventory/windows-usb.json"),
        include_str!("fixtures/inventory/macos-removable.json"),
    ] {
        fs::write(&path, fixture).unwrap();
        let output = Command::new(binary)
            .arg("--inspect-native-inventory")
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
        assert_eq!(report["entries"].as_array().unwrap().len(), 1);
        assert_eq!(fs::read_to_string(&path).unwrap(), fixture);
    }
    for bytes in [b"{invalid".to_vec(), vec![b' '; 1024 * 1024 + 1]] {
        fs::write(&path, bytes).unwrap();
        let output = Command::new(binary)
            .arg("--inspect-native-inventory")
            .arg(&path)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
    let output = Command::new(binary)
        .arg("--inspect-native-inventory")
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn native_inventory_does_not_fall_back_to_linux_device_discovery() {
    let output = Command::new(env!("CARGO_BIN_EXE_nibos-card-installer"))
        .arg("--native-inventory")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("only available on macOS and Windows")
    );
    assert!(output.stdout.is_empty());
}
