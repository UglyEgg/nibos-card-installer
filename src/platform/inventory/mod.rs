//! Read-only native observations. These types are deliberately not writable `Target`s.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, io::Read, path::Path};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
use crate::platform::metadata_process as process;
#[cfg(any(windows, test))]
mod windows;

pub const MAX_SNAPSHOT_BYTES: usize = 1024 * 1024;
pub const MAX_DEVICES: usize = 256;
const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "platform", rename_all = "snake_case", deny_unknown_fields)]
pub enum Observation {
    Macos {
        bsd_name: String,
        registry_entry_id: u64,
        size: u64,
        removable: Option<bool>,
        writable: Option<bool>,
        open: Option<bool>,
    },
    Windows {
        number: u32,
        interface_path: String,
        unique_id: Option<String>,
        serial: Option<String>,
        size: u64,
        bus_type: Option<u16>,
        is_boot: Option<bool>,
        is_system: Option<bool>,
        boot_from_disk: Option<bool>,
        is_clustered: Option<bool>,
        is_offline: Option<bool>,
        is_read_only: Option<bool>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    schema_version: u32,
    devices: Vec<Observation>,
}

/// Informational findings, never approval to open, unmount or write a device.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Finding {
    NativeOperationsUnavailable,
    ExclusiveInsertionBindingMissing,
    OccupancyUnverified,
    SystemAncestryUnverified,
    SystemOrUnknown,
    UnsupportedOrUnknownTransport,
    NotRemovableOrUnknown,
    ReadOnlyOrUnknown,
    OfflineOrUnknown,
    ClusteredOrUnknown,
    OpenOrUnknown,
    MediaIdentityMissing,
}

#[derive(Debug, Serialize)]
pub struct Entry {
    pub observation: Observation,
    pub findings: Vec<Finding>,
}

/// Output is not deserializable as a validated report. File input always goes through validation.
#[derive(Debug, Serialize)]
pub struct Report {
    schema_version: u32,
    physical_operations_available: bool,
    entries: Vec<Entry>,
}

fn valid_text(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control)
}

fn valid_bsd_name(value: &str) -> bool {
    value
        .strip_prefix("disk")
        .is_some_and(|n| n.parse::<u32>().is_ok_and(|number| number.to_string() == n))
}

impl Observation {
    fn validate(&self) -> Result<()> {
        let size = match self {
            Self::Macos {
                bsd_name,
                registry_entry_id,
                size,
                ..
            } => {
                ensure!(valid_bsd_name(bsd_name), "invalid whole-media BSD name");
                ensure!(*registry_entry_id != 0, "missing IOMedia registry identity");
                *size
            }
            Self::Windows {
                interface_path,
                unique_id,
                serial,
                size,
                ..
            } => {
                // MSFT_Disk.Path is an opaque device-interface name, never a constructed disk number.
                ensure!(
                    valid_text(interface_path)
                        && interface_path.to_ascii_lowercase().starts_with(r"\\?\")
                        && interface_path[4..].contains('#')
                        && !interface_path[4..].contains(['\\', '/']),
                    "invalid disk interface path"
                );
                for value in [unique_id, serial].into_iter().flatten() {
                    ensure!(valid_text(value), "invalid media identity text");
                }
                *size
            }
        };
        ensure!(
            size > 0 && size.is_multiple_of(512),
            "invalid media capacity"
        );
        Ok(())
    }

    fn findings(&self) -> Vec<Finding> {
        let mut findings = vec![
            Finding::NativeOperationsUnavailable,
            Finding::ExclusiveInsertionBindingMissing,
            Finding::OccupancyUnverified,
            Finding::SystemAncestryUnverified,
        ];
        match self {
            Self::Macos {
                removable,
                writable,
                open,
                ..
            } => {
                // IOMedia.Removable describes the medium, not its parent transport.
                findings.push(Finding::UnsupportedOrUnknownTransport);
                if *removable != Some(true) {
                    findings.push(Finding::NotRemovableOrUnknown);
                }
                if *writable != Some(true) {
                    findings.push(Finding::ReadOnlyOrUnknown);
                }
                if *open != Some(false) {
                    findings.push(Finding::OpenOrUnknown);
                }
            }
            Self::Windows {
                bus_type,
                unique_id,
                is_boot,
                is_system,
                boot_from_disk,
                is_clustered,
                is_offline,
                is_read_only,
                ..
            } => {
                if [is_boot, is_system, boot_from_disk]
                    .into_iter()
                    .any(|v| *v != Some(false))
                {
                    findings.push(Finding::SystemOrUnknown);
                }
                if !matches!(bus_type, Some(7 | 12 | 13)) {
                    findings.push(Finding::UnsupportedOrUnknownTransport);
                }
                if *is_clustered != Some(false) {
                    findings.push(Finding::ClusteredOrUnknown);
                }
                if *is_offline != Some(false) {
                    findings.push(Finding::OfflineOrUnknown);
                }
                if *is_read_only != Some(false) {
                    findings.push(Finding::ReadOnlyOrUnknown);
                }
                if unique_id.is_none() {
                    findings.push(Finding::MediaIdentityMissing);
                }
            }
        }
        findings
    }

    /// Detect changed observations, not an insertion lease or proof of device ownership.
    pub fn observations_unchanged(&self, newer: &Self) -> bool {
        self == newer
    }
}

pub fn from_observations(devices: Vec<Observation>) -> Result<Report> {
    ensure!(devices.len() <= MAX_DEVICES, "too many native devices");
    let mut locators = HashSet::new();
    let mut identities = HashSet::new();
    let mut platform = None;
    let mut entries = Vec::with_capacity(devices.len());
    for observation in devices {
        observation.validate()?;
        let (kind, locator, identity) = match &observation {
            Observation::Macos {
                bsd_name,
                registry_entry_id,
                ..
            } => ("macos", bsd_name.clone(), registry_entry_id.to_string()),
            Observation::Windows {
                number,
                interface_path,
                ..
            } => (
                "windows",
                number.to_string(),
                interface_path.to_ascii_lowercase(),
            ),
        };
        ensure!(platform.is_none_or(|p| p == kind), "mixed native platforms");
        platform = Some(kind);
        ensure!(
            locators.insert(locator) && identities.insert(identity),
            "ambiguous native device inventory"
        );
        entries.push(Entry {
            findings: observation.findings(),
            observation,
        });
    }
    Ok(Report {
        schema_version: SCHEMA_VERSION,
        physical_operations_available: false,
        entries,
    })
}

impl Report {
    /// Read-only presentation for the desktop. An observation is never a `Target`:
    /// admission and an insertion-bound lease belong to the native helper.
    pub fn desktop_inventory(&self) -> Vec<crate::target::InventoryEntry> {
        self.entries.iter().filter_map(|entry| {
            let (device_path, size, model, serial) = match &entry.observation {
                Observation::Macos { bsd_name, registry_entry_id, size, removable: Some(true), .. } => (
                    std::path::PathBuf::from("/dev").join(bsd_name), *size,
                    "Removable media (macOS)".to_owned(), format!("IOMedia {registry_entry_id}"),
                ),
                Observation::Windows { number, size, bus_type: Some(7 | 12 | 13), serial,
                    is_boot, is_system, boot_from_disk, .. }
                    if [is_boot, is_system, boot_from_disk].into_iter().all(|flag| *flag == Some(false)) => (
                        std::path::PathBuf::from(format!(r"\\.\PhysicalDrive{number}")), *size,
                        "External media (Windows)".to_owned(),
                        serial.clone().unwrap_or_else(|| "Serial unavailable".into()),
                    ),
                // Internal/unknown transport and system ancestry are not desktop choices.
                // Full helper-side topology checks are still required before admission.
                _ => return None,
            };
            Some(crate::target::InventoryEntry {
                device_path, size, model, serial, target: None,
                unavailable_reason: "Native card actions are not enabled yet; this is a read-only observation, not an approved write destination.".into(),
            })
        }).collect()
    }
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Export observations, not derived findings, so another run recomputes the assessment.
    pub fn snapshot_json(&self) -> Result<String> {
        let snapshot = serde_json::to_string(&Input {
            schema_version: SCHEMA_VERSION,
            devices: self
                .entries
                .iter()
                .map(|entry| entry.observation.clone())
                .collect(),
        })?;
        ensure!(
            snapshot.len() <= MAX_SNAPSHOT_BYTES,
            "native inventory exceeds 1 MiB"
        );
        Ok(snapshot)
    }
}

pub fn parse(bytes: &[u8]) -> Result<Report> {
    ensure!(
        bytes.len() <= MAX_SNAPSHOT_BYTES,
        "native inventory exceeds 1 MiB"
    );
    let input: Input =
        serde_json::from_slice(bytes).context("invalid native inventory snapshot")?;
    ensure!(
        input.schema_version == SCHEMA_VERSION,
        "unsupported native inventory schema"
    );
    from_observations(input.devices)
}

pub fn inspect_file(path: &Path) -> Result<Report> {
    let file = crate::platform::open_regular(path).context("open regular inventory snapshot")?;
    let mut bytes = Vec::new();
    file.take((MAX_SNAPSHOT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    parse(&bytes)
}

/// Read-only metadata collection for desktop discovery and explicit diagnostics.
/// Never called by a privileged helper; never opens a raw device.
pub fn collect(cancel: &crate::cancel::Token) -> Result<Report> {
    cancel.check()?;
    #[cfg(target_os = "macos")]
    return from_observations(macos::collect(cancel)?);
    #[cfg(windows)]
    return from_observations(windows::collect(cancel)?);
    #[cfg(not(any(target_os = "macos", windows)))]
    anyhow::bail!("native inventory diagnostic is only available on macOS and Windows")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn windows() -> Value {
        serde_json::from_str(include_str!(
            "../../../tests/fixtures/inventory/windows-usb.json"
        ))
        .unwrap()
    }
    fn macos() -> Value {
        serde_json::from_str(include_str!(
            "../../../tests/fixtures/inventory/macos-removable.json"
        ))
        .unwrap()
    }
    fn report(value: &Value) -> Report {
        parse(&serde_json::to_vec(value).unwrap()).unwrap()
    }

    #[test]
    fn desktop_external_observations_are_visible_but_never_selectable_targets() {
        for input in [windows(), macos()] {
            let entries = report(&input).desktop_inventory();
            assert_eq!(entries.len(), 1);
            let entry = &entries[0];
            assert!(entry.target.is_none());
            assert_eq!(entry.size, 63_864_569_856);
            assert!(entry.display().contains("Unavailable"));
            assert!(entry.unavailable_reason.contains("read-only"));
        }
        assert_eq!(
            report(&windows()).desktop_inventory()[0].device_path,
            std::path::PathBuf::from(r"\\.\PhysicalDrive42")
        );
        assert_eq!(
            report(&macos()).desktop_inventory()[0].device_path,
            std::path::PathBuf::from("/dev/disk42")
        );
    }

    #[test]
    fn desktop_hides_system_internal_and_unclassified_media() {
        for field in ["is_boot", "is_system", "boot_from_disk"] {
            for value in [json!(true), json!(null)] {
                let mut input = windows();
                input["devices"][0][field] = value;
                assert!(report(&input).desktop_inventory().is_empty());
            }
        }
        for value in [json!(3), json!(11), json!(null)] {
            let mut input = windows();
            input["devices"][0]["bus_type"] = value;
            assert!(report(&input).desktop_inventory().is_empty());
        }
        for value in [json!(false), json!(null)] {
            let mut input = macos();
            input["devices"][0]["removable"] = value;
            assert!(report(&input).desktop_inventory().is_empty());
        }
    }

    #[test]
    fn native_observations_never_become_write_authority_or_linux_wire_targets() {
        for input in [windows(), macos()] {
            let report = report(&input);
            assert!(!report.physical_operations_available);
            let replay = parse(report.snapshot_json().unwrap().as_bytes()).unwrap();
            assert_eq!(replay.entries[0].observation, report.entries[0].observation);
            let findings = &report.entries[0].findings;
            for expected in [
                Finding::NativeOperationsUnavailable,
                Finding::ExclusiveInsertionBindingMissing,
                Finding::OccupancyUnverified,
            ] {
                assert!(findings.contains(&expected));
            }
            assert!(
                serde_json::from_value::<crate::target::Target>(input["devices"][0].clone())
                    .is_err()
            );
        }
    }
    #[test]
    fn protected_unknown_read_only_and_unsupported_media_remain_flagged() {
        for key in ["is_boot", "is_system", "boot_from_disk"] {
            for state in [json!(true), Value::Null] {
                let mut value = windows();
                value["devices"][0][key] = state;
                assert!(
                    report(&value).entries[0]
                        .findings
                        .contains(&Finding::SystemOrUnknown)
                );
            }
        }
        for (key, state, expected) in [
            (
                "bus_type",
                json!(17),
                Finding::UnsupportedOrUnknownTransport,
            ),
            (
                "bus_type",
                Value::Null,
                Finding::UnsupportedOrUnknownTransport,
            ),
            ("is_read_only", json!(true), Finding::ReadOnlyOrUnknown),
            ("is_read_only", Value::Null, Finding::ReadOnlyOrUnknown),
            ("is_offline", json!(true), Finding::OfflineOrUnknown),
            ("is_clustered", Value::Null, Finding::ClusteredOrUnknown),
            ("unique_id", Value::Null, Finding::MediaIdentityMissing),
        ] {
            let mut value = windows();
            value["devices"][0][key] = state;
            assert!(report(&value).entries[0].findings.contains(&expected));
        }
        for (key, expected) in [
            ("removable", Finding::NotRemovableOrUnknown),
            ("writable", Finding::ReadOnlyOrUnknown),
            ("open", Finding::OpenOrUnknown),
        ] {
            let mut value = macos();
            value["devices"][0][key] = Value::Null;
            assert!(report(&value).entries[0].findings.contains(&expected));
        }
        assert!(
            report(&macos()).entries[0]
                .findings
                .contains(&Finding::SystemAncestryUnverified)
        );
    }
    #[test]
    fn version_types_limits_and_ambiguous_records_are_rejected_without_partial_output() {
        for (key, value) in [
            ("number", json!(-1)),
            ("number", json!(u64::MAX)),
            ("size", json!(0)),
            ("size", json!(513)),
            ("size", json!("63864569856")),
            ("is_boot", json!("false")),
            ("interface_path", json!(r"\\.\PhysicalDrive42")),
            ("interface_path", json!(r"\\?\GLOBALROOT\bad")),
            ("serial", json!("bad\ntext")),
        ] {
            let mut input = windows();
            input["devices"][0][key] = value;
            assert!(
                parse(&serde_json::to_vec(&input).unwrap()).is_err(),
                "{key}"
            );
        }
        for (key, value) in [
            ("registry_entry_id", json!(0)),
            ("bsd_name", json!("disk42s1")),
            ("bsd_name", json!("disk042")),
            ("bsd_name", json!("../disk42")),
        ] {
            let mut input = macos();
            input["devices"][0][key] = value;
            assert!(parse(&serde_json::to_vec(&input).unwrap()).is_err());
        }
        let mut wrong_version = windows();
        wrong_version["schema_version"] = json!(2);
        assert!(parse(&serde_json::to_vec(&wrong_version).unwrap()).is_err());
        let mut unknown = windows();
        unknown["physical_operations_available"] = json!(true);
        assert!(parse(&serde_json::to_vec(&unknown).unwrap()).is_err());
        let mut mixed = windows();
        mixed["devices"]
            .as_array_mut()
            .unwrap()
            .push(macos()["devices"][0].clone());
        assert!(parse(&serde_json::to_vec(&mixed).unwrap()).is_err());
        let mut duplicates = windows();
        let second = duplicates["devices"][0].clone();
        duplicates["devices"].as_array_mut().unwrap().push(second);
        assert!(parse(&serde_json::to_vec(&duplicates).unwrap()).is_err());
        duplicates["devices"][1]["number"] = json!(43);
        assert!(
            parse(&serde_json::to_vec(&duplicates).unwrap()).is_err(),
            "duplicate interface is ambiguous"
        );
        assert!(parse(&vec![b' '; MAX_SNAPSHOT_BYTES + 1]).is_err());
        let device = macos()["devices"][0].clone();
        assert!(
            parse(
                &serde_json::to_vec(
                    &json!({"schema_version":1,"devices":vec![device;MAX_DEVICES+1]})
                )
                .unwrap()
            )
            .is_err()
        );
        let devices = (0..200)
            .map(|number| Observation::Windows {
                number,
                interface_path: format!(r"\\?\fixture#{number}#interface"),
                unique_id: Some("x".repeat(4096)),
                serial: Some("y".repeat(4096)),
                size: 16_000_000_000,
                bus_type: None,
                is_boot: None,
                is_system: None,
                boot_from_disk: None,
                is_clustered: None,
                is_offline: None,
                is_read_only: None,
            })
            .collect();
        assert!(
            from_observations(devices).unwrap().snapshot_json().is_err(),
            "native exports must fit the same bound as replay input"
        );
    }
    #[test]
    fn changed_media_and_reused_locators_change_observations_without_claiming_a_lease() {
        for (original, changed_fields) in [
            (
                macos(),
                vec![
                    ("registry_entry_id", json!(42002)),
                    ("size", json!(64 * 1024 * 1024 * 1024u64)),
                ],
            ),
            (
                windows(),
                vec![
                    ("unique_id", json!("replacement")),
                    ("number", json!(43)),
                    ("interface_path", json!(r"\\?\fixture#other#disk-interface")),
                ],
            ),
        ] {
            let before = report(&original);
            assert!(
                before.entries[0]
                    .observation
                    .observations_unchanged(&report(&original).entries[0].observation)
            );
            for (key, value) in changed_fields {
                let mut newer = original.clone();
                newer["devices"][0][key] = value;
                assert!(
                    !before.entries[0]
                        .observation
                        .observations_unchanged(&report(&newer).entries[0].observation)
                );
            }
            // Even identical data cannot detect every replacement or authorize opening a disk.
            assert!(!before.physical_operations_available);
        }
    }
}
