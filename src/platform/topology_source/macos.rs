use super::{Kind, Node, Platform, Snapshot, node, snapshot};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
#[cfg(any(target_os = "macos", test))]
mod protection;
#[cfg(target_os = "macos")]
pub use protection::SystemProtection;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
struct Partition {
    device_identifier: String,
    content: Option<String>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
struct Disk {
    device_identifier: String,
    content: Option<String>,
    #[serde(default)]
    partitions: Vec<Partition>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
struct Listing {
    all_disks_and_partitions: Vec<Disk>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
struct Container {
    container_reference: String,
    physical_stores: Vec<Partition>,
    volumes: Vec<Partition>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
struct Apfs {
    containers: Vec<Container>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Mount {
    source: String,
    mount_point: String,
    read_only: Option<bool>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Source {
    list: Listing,
    apfs: Apfs,
    mounts: Vec<Mount>,
}

fn bsd(name: &str) -> Result<String> {
    let suffix = name
        .strip_prefix("disk")
        .context("invalid BSD device identifier")?;
    ensure!(name.len() <= 32, "BSD identifier too long");
    let parts: Vec<_> = suffix.split('s').collect();
    ensure!(
        parts.len() <= 4
            && parts
                .iter()
                .all(|p| p.parse::<u32>().is_ok_and(|n| n.to_string() == *p)),
        "invalid BSD device identifier"
    );
    Ok(format!("mac:{name}"))
}
fn add(
    nodes: &mut Vec<Node>,
    index: &mut HashMap<String, String>,
    name: &str,
    kind: Kind,
    parents: Vec<String>,
) -> Result<String> {
    let id = bsd(name)?;
    ensure!(
        index.insert(name.to_owned(), id.clone()).is_none(),
        "ambiguous BSD device identifier"
    );
    nodes.push(node(id.clone(), kind, parents));
    Ok(id)
}
pub(super) fn normalize(data: Value) -> Result<Snapshot> {
    let source: Source = serde_json::from_value(data).context("invalid macOS topology source")?;
    ensure!(
        source.mounts.len() <= 1024
            && source.list.all_disks_and_partitions.len() <= 256
            && source.apfs.containers.len() <= 256,
        "too many macOS source objects"
    );
    let mut refs = HashSet::new();
    for c in &source.apfs.containers {
        bsd(&c.container_reference)?;
        ensure!(
            refs.insert(c.container_reference.as_str()),
            "duplicate APFS container"
        );
    }
    let mut nodes = Vec::new();
    let mut index = HashMap::new();
    let mut listed = HashSet::new();
    let mut volume_names = HashSet::new();
    for disk in &source.list.all_disks_and_partitions {
        let id = bsd(&disk.device_identifier)?;
        ensure!(
            listed.insert(disk.device_identifier.as_str()),
            "duplicate listed device"
        );
        if !refs.contains(disk.device_identifier.as_str()) {
            add(
                &mut nodes,
                &mut index,
                &disk.device_identifier,
                Kind::UnresolvedMedia,
                vec![],
            )?;
        }
        ensure!(disk.partitions.len() <= 1024, "too many listed partitions");
        for part in &disk.partitions {
            ensure!(
                listed.insert(part.device_identifier.as_str()),
                "ambiguous listed partition"
            );
            add(
                &mut nodes,
                &mut index,
                &part.device_identifier,
                Kind::Partition,
                vec![id.clone()],
            )?;
        }
    }
    for container in &source.apfs.containers {
        ensure!(
            container.physical_stores.len() <= 256 && container.volumes.len() <= 1024,
            "oversized APFS container"
        );
        ensure!(
            !container.physical_stores.is_empty(),
            "APFS container has no backing observation"
        );
        let mut parents = Vec::new();
        let mut stores = HashSet::new();
        for store in &container.physical_stores {
            ensure!(
                stores.insert(store.device_identifier.as_str()),
                "duplicate APFS store"
            );
            let id = if let Some(id) = index.get(&store.device_identifier) {
                id.clone()
            } else if refs.contains(store.device_identifier.as_str()) {
                bsd(&store.device_identifier)?
            } else {
                add(
                    &mut nodes,
                    &mut index,
                    &store.device_identifier,
                    Kind::UnresolvedMedia,
                    vec![],
                )?
            };
            parents.push(id);
        }
        let id = add(
            &mut nodes,
            &mut index,
            &container.container_reference,
            Kind::Container,
            parents,
        )?;
        for volume in &container.volumes {
            volume_names.insert(volume.device_identifier.as_str());
            add(
                &mut nodes,
                &mut index,
                &volume.device_identifier,
                Kind::Volume,
                vec![id.clone()],
            )?;
        }
    }
    for (i, mount) in source.mounts.iter().enumerate() {
        super::opaque(&mount.source)?;
        super::opaque(&mount.mount_point)?;
        let device = mount.source.strip_prefix("/dev/");
        let direct = device.and_then(|d| index.get(d)).cloned();
        let mut parent = direct;
        if parent.is_none()
            && let Some(device) = device
        {
            // A booted APFS snapshot may append a canonical sN component to a listed volume.
            let matches: Vec<_> = index
                .iter()
                .filter(|(name, _)| {
                    volume_names.contains(name.as_str())
                        && device
                            .strip_prefix(name.as_str())
                            .and_then(|s| s.strip_prefix('s'))
                            .is_some_and(|s| s.parse::<u32>().is_ok_and(|n| n.to_string() == s))
                })
                .collect();
            ensure!(matches.len() <= 1, "ambiguous mounted snapshot backing");
            parent = matches.first().map(|(_, id)| (*id).clone());
        }
        let parent = parent.unwrap_or_else(|| {
            let id = format!("mac-unmapped-mount-{i}");
            nodes.push(node(id.clone(), Kind::UnresolvedMedia, vec![]));
            id
        });
        let mut n = node(format!("mac-mount-{i}"), Kind::Volume, vec![parent]);
        n.mounted = Some(true);
        n.read_only = mount.read_only;
        if [
            "/",
            "/System/Volumes/Data",
            "/private/var/vm",
            "/System/Volumes/VM",
        ]
        .contains(&mount.mount_point.as_str())
        {
            n.critical = Some(true);
        }
        nodes.push(n);
    }
    snapshot(Platform::Macos, nodes)
}

#[cfg(target_os = "macos")]
mod native;
#[cfg(target_os = "macos")]
pub(super) fn collect(cancel: &crate::cancel::Token) -> Result<Value> {
    native::collect(cancel)
}

#[cfg(target_os = "macos")]
pub(super) fn collect_system_protection(cancel: &crate::cancel::Token) -> Result<SystemProtection> {
    native::collect_system_protection(cancel)
}
