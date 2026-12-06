use std::{fs, process::Command};
#[test]
fn source_normalization_cli_replays_native_data_without_live_queries() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("source.json");
    let graph = dir.path().join("topology.json");
    let binary = env!("CARGO_BIN_EXE_nibos-card-installer");
    for fixture in [
        include_str!("fixtures/topology-source/macos.json"),
        include_str!("fixtures/topology-source/windows.json"),
    ] {
        fs::write(&input, fixture).unwrap();
        let output = Command::new(binary)
            .arg("--normalize-native-topology")
            .arg(&input)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        fs::write(&graph, &output.stdout).unwrap();
        let output = Command::new(binary)
            .arg("--inspect-native-topology")
            .arg(&graph)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["physical_operations_available"], false);
        assert_eq!(result["schema_version"], 2);
    }
    fs::write(&input, b"invalid").unwrap();
    let output = Command::new(binary)
        .arg("--normalize-native-topology")
        .arg(&input)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}
#[cfg(target_os = "linux")]
#[test]
fn live_source_collection_rejects_linux_without_falling_back_to_inventory() {
    let output = Command::new(env!("CARGO_BIN_EXE_nibos-card-installer"))
        .arg("--native-topology-source")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("only available on macOS and Windows")
    );
}
