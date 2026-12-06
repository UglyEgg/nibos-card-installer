use super::{Kind, Node, Platform, Snapshot, node, opaque, snapshot};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Disk {
    object_id: String,
    number: u32,
    is_boot: Option<bool>,
    is_system: Option<bool>,
    boot_from_disk: Option<bool>,
    is_read_only: Option<bool>,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Partition {
    object_id: String,
    disk_number: u32,
    is_boot: Option<bool>,
    is_system: Option<bool>,
    is_read_only: Option<bool>,
    access_paths: Option<Vec<String>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Volume {
    object_id: String,
    drive_letter_code: Option<u16>,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Link {
    partition: String,
    volume: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Source {
    disks: Vec<Disk>,
    partitions: Vec<Partition>,
    volumes: Vec<Volume>,
    links: Vec<Link>,
    system_drive: String,
}

fn critical(flags: &[Option<bool>]) -> Option<bool> {
    flags.contains(&Some(true)).then_some(true)
}
pub(super) fn normalize(data: Value) -> Result<Snapshot> {
    let source: Source = serde_json::from_value(data).context("invalid Windows topology source")?;
    ensure!(
        source.disks.len() + source.partitions.len() + source.volumes.len()
            <= super::topology::MAX_NODES,
        "too many Windows source objects"
    );
    ensure!(source.links.len() <= 4096, "too many Windows associations");
    let system = source.system_drive.as_bytes();
    ensure!(
        system.len() == 2 && system[0].is_ascii_alphabetic() && system[1] == b':',
        "invalid system drive observation"
    );
    let mut ids = HashSet::new();
    let mut disk_nodes = HashMap::new();
    let mut partitions = HashMap::new();
    let mut volumes = HashMap::new();
    let mut nodes = Vec::<Node>::new();
    for (i, disk) in source.disks.iter().enumerate() {
        opaque(&disk.object_id)?;
        ensure!(
            ids.insert(disk.object_id.as_str()),
            "duplicate native object identifier"
        );
        let id = format!("win-disk-{i}");
        ensure!(
            disk_nodes.insert(disk.number, id.clone()).is_none(),
            "ambiguous Windows disk number"
        );
        // An OS disk object is not independent proof of physical backing (VHD/Spaces/VMs).
        let mut n = node(id, Kind::UnresolvedMedia, vec![]);
        n.critical = critical(&[disk.is_boot, disk.is_system, disk.boot_from_disk]);
        n.read_only = disk.is_read_only;
        nodes.push(n);
    }
    for (i, part) in source.partitions.iter().enumerate() {
        opaque(&part.object_id)?;
        ensure!(
            ids.insert(part.object_id.as_str()),
            "duplicate native object identifier"
        );
        let parent = if let Some(id) = disk_nodes.get(&part.disk_number) {
            id.clone()
        } else {
            let id = format!("win-missing-disk-{}", part.disk_number);
            nodes.push(node(id.clone(), Kind::UnresolvedMedia, vec![]));
            disk_nodes.insert(part.disk_number, id.clone());
            id
        };
        let id = format!("win-part-{i}");
        partitions.insert(part.object_id.as_str(), id.clone());
        let mut n = node(id, Kind::Partition, vec![parent]);
        n.critical = critical(&[part.is_boot, part.is_system]);
        n.read_only = part.is_read_only;
        if let Some(paths) = &part.access_paths {
            ensure!(paths.len() <= 256, "too many partition access paths");
            for path in paths {
                opaque(path)?;
            }
            // A volume GUID alone is not a mounted filesystem. Absence is not proof of freedom.
            if paths.iter().any(|p| {
                let b = p.as_bytes();
                b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\'
            }) {
                n.mounted = Some(true);
            }
        }
        nodes.push(n);
    }
    for (i, volume) in source.volumes.iter().enumerate() {
        opaque(&volume.object_id)?;
        ensure!(
            ids.insert(volume.object_id.as_str()),
            "duplicate native object identifier"
        );
        volumes.insert(volume.object_id.as_str(), i);
    }
    let mut parents = vec![Vec::new(); source.volumes.len()];
    let mut links = HashSet::new();
    for link in &source.links {
        let parent = partitions
            .get(link.partition.as_str())
            .context("association references missing partition")?;
        let volume = *volumes
            .get(link.volume.as_str())
            .context("association references missing volume")?;
        ensure!(
            links.insert((link.partition.as_str(), link.volume.as_str())),
            "duplicate partition-volume association"
        );
        parents[volume].push(parent.clone());
    }
    for (i, volume) in source.volumes.iter().enumerate() {
        if parents[i].is_empty() {
            let id = format!("win-unmapped-volume-{i}");
            nodes.push(node(id.clone(), Kind::UnresolvedMedia, vec![]));
            parents[i].push(id);
        }
        let mut n = node(
            format!("win-volume-{i}"),
            Kind::Volume,
            std::mem::take(&mut parents[i]),
        );
        if let Some(letter) = volume.drive_letter_code.filter(|c| *c != 0) {
            ensure!(
                letter <= 127 && (letter as u8).is_ascii_alphabetic(),
                "invalid volume drive letter"
            );
            n.mounted = Some(true);
            if (letter as u8).eq_ignore_ascii_case(&system[0]) {
                n.critical = Some(true);
            }
        }
        nodes.push(n);
    }
    snapshot(Platform::Windows, nodes)
}

#[cfg(windows)]
pub(super) fn collect(cancel: &crate::cancel::Token) -> Result<Value> {
    use std::{
        ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, process::Command,
        time::Duration,
    };
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut directory = vec![0_u16; 32768];
    // SAFETY: writable UTF-16 buffer with an explicit code-unit capacity.
    let count =
        unsafe { GetSystemDirectoryW(directory.as_mut_ptr(), directory.len() as u32) } as usize;
    ensure!(
        count > 0 && count < directory.len(),
        "cannot locate Windows system directory"
    );
    let executable = PathBuf::from(OsString::from_wide(&directory[..count]))
        .join(r"WindowsPowerShell\v1.0\powershell.exe");
    const QUERY: &str = include_str!("windows-query.ps1");
    let bytes = crate::platform::metadata_process::capture(
        Command::new(executable).args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            QUERY,
        ]),
        cancel,
        Duration::from_secs(45),
    )?;
    serde_json::from_slice(&bytes).context("invalid Windows topology query output")
}
