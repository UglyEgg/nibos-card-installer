use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const LARGE_TARGET_BYTES: u64 = 64 * 1024 * 1024 * 1024;

const COLUMNS: &str = "PATH,TYPE,SIZE,RM,RO,TRAN,MOUNTPOINTS,MODEL,SERIAL,MAJ:MIN,FSTYPE";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub stable_path: PathBuf,
    pub device_path: PathBuf,
    pub major_minor: String,
    pub diskseq: u64,
    pub size: u64,
    pub model: String,
    pub serial: String,
}

impl Target {
    pub fn display(&self) -> String {
        format!(
            "{} — {:.1} GiB — {} — {}",
            self.model,
            self.size as f64 / 1024_f64.powi(3),
            self.serial,
            self.stable_path.display()
        )
    }

    pub fn identity_matches(&self, other: &Self) -> bool {
        self.stable_path == other.stable_path
            && self.device_path == other.device_path
            && self.major_minor == other.major_minor
            && self.diskseq == other.diskseq
            && self.size == other.size
            && self.serial == other.serial
    }
}

fn bool_field(node: &Value, key: &str) -> bool {
    node.get(key) == Some(&Value::Bool(true)) || node.get(key) == Some(&Value::Number(1.into()))
}

fn mounted(node: &Value) -> bool {
    match node.get("mountpoints") {
        Some(Value::Array(points)) => points
            .iter()
            .any(|v| v.as_str().is_some_and(|s| !s.is_empty())),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Null) | None => false,
        _ => true,
    }
}

fn occupied(node: &Value) -> bool {
    if mounted(node) || node.get("fstype").and_then(Value::as_str) == Some("swap") {
        return true;
    }
    node.get("children")
        .and_then(Value::as_array)
        .is_some_and(|children| children.iter().any(occupied))
}

fn device_has_holders(major_minor: &str) -> bool {
    let path = Path::new("/sys/dev/block")
        .join(major_minor)
        .join("holders");
    match fs::read_dir(path) {
        Ok(mut entries) => entries.next().is_some(),
        Err(_) => true, // Unknown occupancy is unsafe.
    }
}

fn all_nodes_free(node: &Value) -> bool {
    let Some(identity) = node.get("maj:min").and_then(Value::as_str) else {
        return false;
    };
    if device_has_holders(identity) {
        return false;
    }
    node.get("children")
        .and_then(Value::as_array)
        .is_none_or(|children| children.iter().all(all_nodes_free))
}

fn stable_paths() -> Result<HashMap<PathBuf, PathBuf>> {
    stable_paths_in(Path::new("/dev/disk/by-id"))
}

fn stable_paths_in(directory: &Path) -> Result<HashMap<PathBuf, PathBuf>> {
    let mut paths: HashMap<PathBuf, PathBuf> = HashMap::new();
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(paths),
        Err(error) => return Err(error).context("read stable device identifiers"),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.contains("-part") || !(name.starts_with("usb-") || name.starts_with("mmc-")) {
            continue;
        }
        let link = entry.path();
        if let Ok(device) = link.canonicalize() {
            paths
                .entry(device)
                .and_modify(|existing| {
                    if &link < existing {
                        *existing = link.clone();
                    }
                })
                .or_insert(link);
        }
    }
    Ok(paths)
}

fn parse(
    json: &str,
    paths: &HashMap<PathBuf, PathBuf>,
    check_holders: bool,
) -> Result<Vec<Target>> {
    let root: Value = serde_json::from_str(json).context("parse lsblk JSON")?;
    let devices = root
        .get("blockdevices")
        .and_then(Value::as_array)
        .context("lsblk omitted blockdevices")?;
    let mut result = Vec::new();
    for node in devices {
        if node.get("type").and_then(Value::as_str) != Some("disk")
            || !bool_field(node, "rm")
            || bool_field(node, "ro")
            || occupied(node)
            || node
                .get("children")
                .and_then(Value::as_array)
                .is_some_and(|children| {
                    children
                        .iter()
                        .any(|child| child.get("type").and_then(Value::as_str) != Some("part"))
                })
        {
            continue;
        }
        let transport = node.get("tran").and_then(Value::as_str).unwrap_or("");
        let path = PathBuf::from(node.get("path").and_then(Value::as_str).unwrap_or(""));
        if transport != "usb"
            && !(transport == "mmc" && path.to_string_lossy().starts_with("/dev/mmcblk"))
        {
            continue;
        }
        let Some(stable_path) = paths.get(&path) else {
            continue;
        };
        let Some(major_minor) = node.get("maj:min").and_then(Value::as_str) else {
            continue;
        };
        if check_holders && !all_nodes_free(node) {
            continue;
        }
        if check_holders && node.get("sys-removable") != Some(&Value::Bool(true)) {
            continue;
        }
        let Some(size) = node.get("size").and_then(Value::as_u64) else {
            continue;
        };
        let Some(diskseq) = node.get("diskseq").and_then(Value::as_u64) else {
            continue;
        };
        // A multi-terabyte external drive is not a plausible RG DS+ firmware card.
        if !(15_000_000_000..=2_000_000_000_000).contains(&size) || diskseq == 0 {
            continue;
        }
        let model = node
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("Unknown card")
            .trim()
            .to_owned();
        let serial = node
            .get("serial")
            .and_then(Value::as_str)
            .unwrap_or("Unknown serial")
            .trim()
            .to_owned();
        result.push(Target {
            stable_path: stable_path.clone(),
            device_path: path,
            major_minor: major_minor.to_owned(),
            diskseq,
            size,
            model,
            serial,
        });
    }
    result.sort_by(|a, b| a.stable_path.cmp(&b.stable_path));
    Ok(result)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InventoryEntry {
    pub device_path: PathBuf,
    pub size: u64,
    pub model: String,
    pub serial: String,
    pub target: Option<Target>,
    pub unavailable_reason: String,
}

impl InventoryEntry {
    pub fn display(&self) -> String {
        if let Some(target) = &self.target {
            return target.display();
        }
        format!(
            "{} — {:.1} GiB — {} — {} [Unavailable: {}]",
            self.model,
            self.size as f64 / 1024_f64.powi(3),
            self.serial,
            self.device_path.display(),
            self.unavailable_reason
        )
    }
}

fn parse_inventory(
    json: &str,
    paths: &HashMap<PathBuf, PathBuf>,
    check_holders: bool,
) -> Result<Vec<InventoryEntry>> {
    // The same strict parser governs both display eligibility and helper revalidation.
    let eligible: HashMap<_, _> = parse(json, paths, check_holders)?
        .into_iter()
        .map(|t| (t.device_path.clone(), t))
        .collect();
    let root: Value = serde_json::from_str(json)?;
    let devices = root
        .get("blockdevices")
        .and_then(Value::as_array)
        .context("lsblk omitted devices")?;
    let mut inventory = Vec::new();
    for node in devices {
        let path = PathBuf::from(node.get("path").and_then(Value::as_str).unwrap_or(""));
        let transport = node.get("tran").and_then(Value::as_str).unwrap_or("");
        if node.get("type").and_then(Value::as_str) != Some("disk")
            || !(transport == "usb"
                || (transport == "mmc" && path.to_string_lossy().starts_with("/dev/mmcblk")))
        {
            continue;
        }
        let target = eligible.get(&path).cloned();
        let mut reasons = Vec::new();
        let size = node.get("size").and_then(Value::as_u64).unwrap_or(0);
        if occupied(node) {
            reasons.push("mounted or in use");
        }
        if bool_field(node, "ro") {
            reasons.push("read-only");
        }
        if !paths.contains_key(&path) {
            reasons.push("stable /dev/disk/by-id identity unavailable");
        }
        if !bool_field(node, "rm") {
            reasons.push("not identified as removable firmware media");
        }
        if !(15_000_000_000..=2_000_000_000_000).contains(&size) {
            reasons.push("outside supported firmware-card capacity");
        }
        if target.is_none() && reasons.is_empty() {
            reasons.push("busy device or identity could not be validated");
        }
        inventory.push(InventoryEntry {
            device_path: path,
            size,
            model: node
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("Unknown device")
                .trim()
                .to_owned(),
            serial: node
                .get("serial")
                .and_then(Value::as_str)
                .unwrap_or("Unknown serial")
                .trim()
                .to_owned(),
            target,
            unavailable_reason: reasons.join("; "),
        });
    }
    inventory.sort_by(|a, b| a.device_path.cmp(&b.device_path));
    Ok(inventory)
}

pub fn inventory() -> Result<Vec<InventoryEntry>> {
    if !cfg!(target_os = "linux") {
        bail!("disk discovery is implemented for Linux only");
    }
    let paths = stable_paths()?;
    let output = Command::new("lsblk")
        .args(["--json", "--bytes", "--tree", "--output", COLUMNS])
        .output()
        .context("run lsblk inventory")?;
    ensure!(
        output.status.success(),
        "lsblk inventory failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let mut root: Value = serde_json::from_slice(&output.stdout).context("parse lsblk JSON")?;
    for node in root
        .get_mut("blockdevices")
        .and_then(Value::as_array_mut)
        .context("lsblk omitted devices")?
    {
        if let Some(name) = node
            .get("path")
            .and_then(Value::as_str)
            .and_then(|p| Path::new(p).file_name())
        {
            let sys = Path::new("/sys/class/block").join(name);
            node["sys-removable"] = Value::Bool(
                fs::read_to_string(sys.join("removable")).is_ok_and(|value| value.trim() == "1"),
            );
            if let Ok(value) = fs::read_to_string(sys.join("diskseq"))
                && let Ok(sequence) = value.trim().parse::<u64>()
            {
                node["diskseq"] = Value::from(sequence);
            }
        }
    }
    parse_inventory(&root.to_string(), &paths, true)
}

pub fn discover() -> Result<Vec<Target>> {
    Ok(inventory()?
        .into_iter()
        .filter_map(|entry| entry.target)
        .collect())
}

pub fn revalidate(expected: &Target) -> Result<Target> {
    let actual = discover()?
        .into_iter()
        .find(|target| target.stable_path == expected.stable_path)
        .context("selected card is gone, mounted, busy or no longer eligible")?;
    ensure!(
        expected.identity_matches(&actual),
        "selected card identity changed"
    );
    ensure!(
        actual.stable_path.canonicalize()? == actual.device_path,
        "device link changed"
    );
    Ok(actual)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(mount: &str, diskseq: u64) -> String {
        format!(
            r#"{{"blockdevices":[{{"path":"/dev/sdz","type":"disk","size":64000000000,"rm":true,"ro":false,"tran":"usb","mountpoints":[null],"model":"Card Reader","serial":"ABC","maj:min":"8:240","diskseq":{diskseq},"fstype":null,"children":[{{"path":"/dev/sdz1","type":"part","mountpoints":[{mount}],"fstype":"vfat","maj:min":"8:241"}}]}}]}}"#
        )
    }

    #[test]
    fn excludes_mounted_and_identity_change() {
        let paths = HashMap::from([(
            PathBuf::from("/dev/sdz"),
            PathBuf::from("/dev/disk/by-id/usb-card"),
        )]);
        assert!(
            parse(&fixture("\"/media/card\"", 2), &paths, false)
                .unwrap()
                .is_empty()
        );
        let a = parse(&fixture("null", 2), &paths, false).unwrap().remove(0);
        let b = parse(&fixture("null", 3), &paths, false).unwrap().remove(0);
        assert!(!a.identity_matches(&b));
    }

    #[test]
    fn refuses_unstable_path() {
        assert!(
            parse(&fixture("null", 2), &HashMap::new(), false)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn absent_identity_directory_is_empty_not_a_discovery_failure() {
        let directory = tempfile::tempdir().unwrap();
        assert!(
            stable_paths_in(&directory.path().join("missing-by-id"))
                .unwrap()
                .is_empty()
        );
        let inventory = parse_inventory(&fixture("null", 2), &HashMap::new(), false).unwrap();
        assert_eq!(inventory.len(), 1);
        assert!(inventory[0].target.is_none());
        assert!(inventory[0].unavailable_reason.contains("stable"));
    }

    #[test]
    fn mounted_non_removable_large_usb_disk_is_visible_but_not_writable() {
        let json = fixture("\"/media/critical-data\"", 2)
            .replace("64000000000", "6000000000000")
            .replace("\"rm\":true", "\"rm\":false");
        let inventory = parse_inventory(&json, &HashMap::new(), false).unwrap();
        assert_eq!(inventory.len(), 1);
        assert_eq!(inventory[0].size, 6_000_000_000_000);
        assert!(inventory[0].target.is_none());
        assert!(inventory[0].unavailable_reason.contains("mounted"));
        assert!(inventory[0].display().contains("Unavailable"));
        let internal = json.replace("\"tran\":\"usb\"", "\"tran\":\"nvme\"");
        assert!(
            parse_inventory(&internal, &HashMap::new(), false)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn excludes_large_external_disk_even_when_removable() {
        let paths = HashMap::from([(
            PathBuf::from("/dev/sdz"),
            PathBuf::from("/dev/disk/by-id/usb-card"),
        )]);
        let large = fixture("null", 2).replace("64000000000", "6000000000000");
        assert!(parse(&large, &paths, false).unwrap().is_empty());
    }

    #[test]
    fn excludes_read_only_internal_and_swap_targets() {
        let paths = HashMap::from([(
            PathBuf::from("/dev/sdz"),
            PathBuf::from("/dev/disk/by-id/usb-card"),
        )]);
        let base = fixture("null", 2);
        for rejected in [
            base.replace("\"ro\":false", "\"ro\":true"),
            base.replace("\"rm\":true", "\"rm\":false"),
            base.replace("\"fstype\":\"vfat\"", "\"fstype\":\"swap\""),
            base.replace("\"type\":\"part\"", "\"type\":\"lvm\""),
        ] {
            assert!(parse(&rejected, &paths, false).unwrap().is_empty());
        }
    }
}
