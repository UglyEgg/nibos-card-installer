//! Native metadata source bundles and conservative normalization; never write authority.
use super::topology::{self, Kind, Node, Platform, Snapshot};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{io::Read, path::Path};
mod macos;
mod windows;
#[cfg(target_os = "macos")]
pub fn macos_system_protection(cancel: &crate::cancel::Token) -> Result<SystemProtection> {
    macos::collect_system_protection(cancel)
}
#[cfg(target_os = "macos")]
pub use macos::SystemProtection;

pub fn system_protection_report(cancel: &crate::cancel::Token) -> Result<String> {
    cancel.check()?;
    #[cfg(target_os = "macos")]
    {
        let protection = macos_system_protection(cancel)?;
        Ok(
            serde_json::json!({"report_schema":1,"critical_paths_observed":3,
            "protected_whole_disks":protection.protected_disk_count(),
            "physical_operations_available":false,"raw_device_opened":false,
            "host_identifiers_published":false})
            .to_string(),
        )
    }
    #[cfg(not(target_os = "macos"))]
    anyhow::bail!("running-system backing diagnostic is implemented only on macOS")
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bundle {
    source_schema: u32,
    platform: Platform,
    data: Value,
}

fn bytes(path: &Path) -> Result<Vec<u8>> {
    let file = super::open_regular(path).context("open regular native source bundle")?;
    let mut data = Vec::new();
    file.take((topology::MAX_BYTES + 1) as u64)
        .read_to_end(&mut data)?;
    ensure!(
        data.len() <= topology::MAX_BYTES,
        "native source bundle exceeds 1 MiB"
    );
    Ok(data)
}

pub fn normalize_file(path: &Path) -> Result<String> {
    normalize(&bytes(path)?)
}
pub fn normalize(data: &[u8]) -> Result<String> {
    ensure!(
        data.len() <= topology::MAX_BYTES,
        "native source bundle exceeds 1 MiB"
    );
    let bundle: Bundle = serde_json::from_slice(data).context("invalid native source bundle")?;
    ensure!(
        bundle.source_schema == 1,
        "unsupported native source schema"
    );
    let snapshot = match bundle.platform {
        Platform::Macos => macos::normalize(bundle.data)?,
        Platform::Windows => windows::normalize(bundle.data)?,
    };
    let output = serde_json::to_string(&snapshot)?;
    ensure!(
        output.len() <= topology::MAX_BYTES,
        "normalized topology exceeds 1 MiB"
    );
    topology::parse(output.as_bytes())?;
    Ok(output)
}

pub fn collect(cancel: &crate::cancel::Token) -> Result<String> {
    cancel.check()?;
    #[cfg(target_os = "macos")]
    let bundle = Bundle {
        source_schema: 1,
        platform: Platform::Macos,
        data: macos::collect(cancel)?,
    };
    #[cfg(windows)]
    let bundle = Bundle {
        source_schema: 1,
        platform: Platform::Windows,
        data: windows::collect(cancel)?,
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        anyhow::bail!("native topology collection is only available on macOS and Windows");
    }
    #[cfg(any(target_os = "macos", windows))]
    {
        let output = serde_json::to_string(&bundle)?;
        // Validate the complete bundle before publishing anything; no partial export.
        normalize(output.as_bytes())?;
        Ok(output)
    }
}

fn node(id: String, kind: Kind, parents: Vec<String>) -> Node {
    Node {
        id,
        kind,
        parents,
        backing_complete: None,
        critical: None,
        mounted: None,
        busy: None,
        read_only: None,
    }
}
fn snapshot(platform: Platform, nodes: Vec<Node>) -> Result<Snapshot> {
    ensure!(
        nodes.len() <= topology::MAX_NODES,
        "too many normalized topology nodes"
    );
    Ok(Snapshot {
        schema_version: 2,
        platform,
        collection_complete: Some(false),
        nodes,
    })
}
fn opaque(value: &str) -> Result<()> {
    ensure!(
        !value.trim().is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control),
        "invalid native object identifier"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn source(platform: &str) -> Value {
        serde_json::from_str(if platform == "macos" {
            include_str!("../../../tests/fixtures/topology-source/macos.json")
        } else {
            include_str!("../../../tests/fixtures/topology-source/windows.json")
        })
        .unwrap()
    }
    fn normalized(input: &Value) -> Value {
        serde_json::from_str(&normalize(&serde_json::to_vec(input).unwrap()).unwrap()).unwrap()
    }
    #[test]
    fn native_relationships_preserve_all_backings_and_unknown_roots() {
        for platform in ["macos", "windows"] {
            let graph = normalized(&source(platform));
            assert_eq!(graph["schema_version"], 2);
            assert_eq!(graph["collection_complete"], false);
            let encoded = serde_json::to_vec(&graph).unwrap();
            let report = topology::parse(&encoded).unwrap();
            let report = serde_json::to_value(report).unwrap();
            assert_eq!(report["physical_operations_available"], false);
            assert!(report["media"].as_array().unwrap().iter().all(|m| {
                m["root_kind"] == "unresolved_media"
                    && m["findings"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|f| f["reason"] == "topology_incomplete")
            }));
            let id = if platform == "macos" {
                "mac:disk3"
            } else {
                "win-volume-1"
            };
            let n = graph["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["id"] == id)
                .unwrap();
            assert_eq!(n["parents"].as_array().unwrap().len(), 2);
            if platform == "macos" {
                let mount = graph["nodes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|n| n["id"] == "mac-mount-0")
                    .unwrap();
                assert_eq!(mount["parents"], json!(["mac:disk3s1"]));
                assert_eq!(mount["critical"], true);
            } else {
                let volume = graph["nodes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|n| n["id"] == "win-volume-0")
                    .unwrap();
                assert_eq!(volume["critical"], true);
            }
        }
    }
    #[test]
    fn malformed_and_ambiguous_source_data_never_publish_a_graph() {
        let mut cases = Vec::new();
        let mut s = source("windows");
        s["source_schema"] = json!(2);
        cases.push(s);
        let mut s = source("windows");
        s["data"]["Disks"][1]["Number"] = json!(4);
        cases.push(s);
        let mut s = source("windows");
        s["data"]["Links"][0]["Partition"] = json!("missing");
        cases.push(s);
        let mut s = source("windows");
        s["data"]["Disks"][0]["IsBoot"] = json!("false");
        cases.push(s);
        let mut s = source("macos");
        s["data"]["List"]["AllDisksAndPartitions"][0]["DeviceIdentifier"] = json!("../disk0");
        cases.push(s);
        let mut s = source("macos");
        s["data"]["Apfs"]["Containers"][0]["PhysicalStores"] = json!([]);
        cases.push(s);
        for s in cases {
            assert!(normalize(&serde_json::to_vec(&s).unwrap()).is_err(), "{s}");
        }
        assert!(normalize(&vec![b' '; topology::MAX_BYTES + 1]).is_err());
    }
    #[test]
    fn snapshot_suffix_inference_requires_an_observed_apfs_volume() {
        let mut input = source("macos");
        input["data"]["Mounts"][0]["Source"] = json!("/dev/disk0s99");
        let graph = normalized(&input);
        let mount = graph["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == "mac-mount-0")
            .unwrap();
        assert_eq!(mount["parents"], json!(["mac-unmapped-mount-0"]));
    }
    #[test]
    fn old_schema_cannot_smuggle_unresolved_roots_as_physical_proof() {
        let mut graph = normalized(&source("windows"));
        graph["schema_version"] = json!(1);
        assert!(topology::parse(&serde_json::to_vec(&graph).unwrap()).is_err());
        graph["schema_version"] = json!(2);
        graph["collection_complete"] = json!(true);
        let r = topology::parse(&serde_json::to_vec(&graph).unwrap()).unwrap();
        assert!(r.media().iter().all(|m| {
            m.findings
                .iter()
                .any(|f| f.reason == topology::Reason::TopologyIncomplete)
        }));
    }
}
