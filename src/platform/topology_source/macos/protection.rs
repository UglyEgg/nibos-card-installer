//! Running-system backing only. Never target eligibility or device authority.
use super::{Listing, Mount, Source, bsd, normalize};
use anyhow::{Context, Result, ensure};
use std::collections::{HashMap, HashSet};

pub(super) const CRITICAL_PATHS: [&str; 3] = ["/", "/System/Volumes/Data", "/private/var/vm"];

/// Constructible only by this module's native collector, never deserializable.
/// This excludes backing media; it cannot authorize any other medium.
pub struct SystemProtection {
    roots: HashSet<String>,
}
impl SystemProtection {
    pub fn protects(&self, bsd_name: &str) -> bool {
        self.roots.contains(bsd_name)
    }
    pub fn protected_disk_count(&self) -> usize {
        self.roots.len()
    }
}

fn whole(name: &str) -> Result<()> {
    bsd(name)?;
    ensure!(
        name.strip_prefix("disk")
            .is_some_and(|suffix| suffix.parse::<u32>().is_ok_and(|n| n.to_string() == suffix)),
        "physical listing contains a non-whole BSD identifier"
    );
    Ok(())
}

fn index(list: &Listing) -> Result<HashMap<&str, HashSet<&str>>> {
    ensure!(
        list.all_disks_and_partitions.len() <= 256,
        "oversized physical listing"
    );
    let mut result = HashMap::new();
    let mut identifiers = HashSet::new();
    for disk in &list.all_disks_and_partitions {
        whole(&disk.device_identifier)?;
        ensure!(
            identifiers.insert(disk.device_identifier.as_str()),
            "duplicate disk identifier"
        );
        ensure!(disk.partitions.len() <= 1024, "oversized partition listing");
        let mut partitions = HashSet::new();
        for partition in &disk.partitions {
            bsd(&partition.device_identifier)?;
            ensure!(
                partition
                    .device_identifier
                    .strip_prefix(&disk.device_identifier)
                    .is_some_and(|suffix| suffix.starts_with('s')),
                "partition identifier contradicts its whole disk"
            );
            ensure!(
                identifiers.insert(partition.device_identifier.as_str()),
                "duplicate partition identifier"
            );
            partitions.insert(partition.device_identifier.as_str());
        }
        result.insert(disk.device_identifier.as_str(), partitions);
    }
    Ok(result)
}

pub(super) fn resolve(
    mut source: Source,
    physical: Listing,
    critical: Vec<Mount>,
) -> Result<SystemProtection> {
    // Physical roots come from diskutil's separate physical-only query, not from
    // a BSD-name heuristic applied to synthetic APFS container identifiers.
    let all = index(&source.list)?;
    let physical = index(&physical)?;
    ensure!(
        !physical.is_empty(),
        "physical system backing is unavailable"
    );
    for (name, partitions) in &physical {
        ensure!(
            all.get(name) == Some(partitions),
            "physical and complete listings disagree"
        );
        ensure!(
            !source
                .apfs
                .containers
                .iter()
                .any(|container| container.container_reference == *name),
            "synthetic APFS container contradicts physical disk listing"
        );
    }
    let physical_names: HashSet<_> = physical.keys().map(|name| format!("mac:{name}")).collect();
    let roles: HashSet<_> = critical
        .iter()
        .map(|mount| mount.mount_point.as_str())
        .collect();
    ensure!(
        critical.len() == CRITICAL_PATHS.len()
            && roles.len() == CRITICAL_PATHS.len()
            && CRITICAL_PATHS.iter().all(|role| roles.contains(role)),
        "running-system path observations are incomplete or duplicated"
    );
    // Only direct native statfs observations of these fixed roles can seed
    // protection. User-supplied mount reports do not populate this API.
    source.mounts = critical;
    let graph = normalize(serde_json::to_value(source)?)?;
    // Reuse the graph validator for ambiguity, cycles, missing parents and bounds.
    super::super::super::topology::parse(&serde_json::to_vec(&graph)?)?;
    let nodes: HashMap<_, _> = graph
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let mut roots = HashSet::new();
    for origin in graph
        .nodes
        .iter()
        .filter(|node| node.critical == Some(true))
    {
        let mut pending = vec![origin.id.as_str()];
        let mut visited = HashSet::new();
        let mut resolved = false;
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            let node = nodes.get(id).context("missing critical backing node")?;
            if node.parents.is_empty() {
                ensure!(
                    physical_names.contains(id),
                    "critical backing has an unresolved or virtual root"
                );
                roots.insert(
                    id.strip_prefix("mac:")
                        .context("invalid physical root")?
                        .to_owned(),
                );
                resolved = true;
            } else {
                pending.extend(node.parents.iter().map(String::as_str));
            }
        }
        ensure!(resolved, "critical path has no physical backing");
    }
    ensure!(
        !roots.is_empty(),
        "no running-system backing was established"
    );
    Ok(SystemProtection { roots })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn source() -> Value {
        serde_json::from_str::<Value>(include_str!(
            "../../../../tests/fixtures/topology-source/macos.json"
        ))
        .unwrap()["data"]
            .clone()
    }
    fn physical() -> Value {
        let mut list = source()["List"].clone();
        list["AllDisksAndPartitions"]
            .as_array_mut()
            .unwrap()
            .truncate(2);
        list
    }
    fn paths() -> Vec<Mount> {
        CRITICAL_PATHS
            .iter()
            .map(|path| Mount {
                source: if *path == "/" {
                    "/dev/disk3s1s1"
                } else {
                    "/dev/disk3s2"
                }
                .into(),
                mount_point: (*path).into(),
                read_only: Some(*path == "/"),
            })
            .collect()
    }
    fn run(source: Value, physical: Value, paths: Vec<Mount>) -> Result<SystemProtection> {
        resolve(
            serde_json::from_value(source)?,
            serde_json::from_value(physical)?,
            paths,
        )
    }
    #[test]
    fn sealed_snapshot_protects_every_apfs_store_not_the_synthetic_container() {
        let result = run(source(), physical(), paths()).unwrap();
        assert_eq!(result.protected_disk_count(), 2);
        assert!(result.protects("disk0") && result.protects("disk1"));
        assert!(!result.protects("disk3") && !result.protects("disk9"));
    }
    #[test]
    fn unknown_backing_missing_store_and_conflicting_physical_listing_reject() {
        let mut unknown = paths();
        unknown[2].source = "unresolved-fixture".into();
        assert!(run(source(), physical(), unknown).is_err());
        let mut missing = source();
        missing["Apfs"]["Containers"][0]["PhysicalStores"][1]["DeviceIdentifier"] =
            json!("disk9s2");
        assert!(run(missing, physical(), paths()).is_err());
        let mut conflict = physical();
        conflict["AllDisksAndPartitions"][0]["Partitions"] = json!([]);
        assert!(run(source(), conflict, paths()).is_err());
        let mut virtual_only = physical();
        virtual_only["AllDisksAndPartitions"] = json!([]);
        assert!(run(source(), virtual_only, paths()).is_err());
    }
    #[test]
    fn duplicated_roles_foreign_partitions_and_physical_aliases_reject() {
        let mut roles = paths();
        roles[2].mount_point = "/".into();
        assert!(run(source(), physical(), roles).is_err());
        let mut roles = paths();
        roles.pop();
        assert!(run(source(), physical(), roles).is_err());
        let mut foreign = source();
        foreign["List"]["AllDisksAndPartitions"][0]["Partitions"][0]["DeviceIdentifier"] =
            json!("disk1s8");
        assert!(run(foreign, physical(), paths()).is_err());
        let mut alias = physical();
        alias["AllDisksAndPartitions"][0]["DeviceIdentifier"] = json!("disk0s2");
        assert!(run(source(), alias, paths()).is_err());
    }
    #[test]
    fn physical_synthetic_conflicts_and_cyclic_store_graphs_reject() {
        let mut conflicting = physical();
        conflicting["AllDisksAndPartitions"]
            .as_array_mut()
            .unwrap()
            .push(json!({"DeviceIdentifier":"disk3"}));
        assert!(run(source(), conflicting, paths()).is_err());
        let mut cycle = source();
        cycle["Apfs"]["Containers"][0]["PhysicalStores"] = json!([{ "DeviceIdentifier":"disk3" }]);
        assert!(run(cycle, physical(), paths()).is_err());
    }
}
