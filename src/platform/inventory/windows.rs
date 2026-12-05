//! MSFT_Disk observation decoding; the metadata query never requests elevation.
use super::Observation;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Disk {
    number: u32,
    path: String,
    unique_id: Option<String>,
    serial_number: Option<String>,
    size: u64,
    bus_type: Option<u16>,
    is_boot: Option<bool>,
    is_system: Option<bool>,
    boot_from_disk: Option<bool>,
    is_clustered: Option<bool>,
    is_offline: Option<bool>,
    is_read_only: Option<bool>,
}

fn parse(bytes: &[u8]) -> Result<Vec<Observation>> {
    ensure!(
        bytes.len() <= super::MAX_SNAPSHOT_BYTES,
        "native inventory exceeds 1 MiB"
    );
    let disks: Vec<Disk> =
        serde_json::from_slice(bytes).context("invalid MSFT_Disk query output")?;
    ensure!(disks.len() <= super::MAX_DEVICES, "too many native devices");
    let optional_identity = |value: Option<String>| value.filter(|v| !v.trim().is_empty());
    Ok(disks
        .into_iter()
        .map(|d| Observation::Windows {
            number: d.number,
            interface_path: d.path,
            unique_id: optional_identity(d.unique_id),
            serial: optional_identity(d.serial_number),
            size: d.size,
            bus_type: d.bus_type,
            is_boot: d.is_boot,
            is_system: d.is_system,
            boot_from_disk: d.boot_from_disk,
            is_clustered: d.is_clustered,
            is_offline: d.is_offline,
            is_read_only: d.is_read_only,
        })
        .collect())
}

#[cfg(windows)]
pub(super) fn collect(cancel: &crate::cancel::Token) -> Result<Vec<Observation>> {
    use std::{
        ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, process::Command,
        time::Duration,
    };
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut directory = vec![0_u16; 32768];
    // SAFETY: initialized writable buffer, with its length in UTF-16 code units.
    let count =
        unsafe { GetSystemDirectoryW(directory.as_mut_ptr(), directory.len() as u32) } as usize;
    ensure!(
        count > 0 && count < directory.len(),
        "cannot locate Windows system directory"
    );
    let executable = PathBuf::from(OsString::from_wide(&directory[..count]))
        .join(r"WindowsPowerShell\v1.0\powershell.exe");
    // Select only primitive documented fields. -InputObject preserves [] and single-element arrays.
    const QUERY: &str = "$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false); $disks=@(Get-CimInstance -Namespace root/Microsoft/Windows/Storage -ClassName MSFT_Disk -OperationTimeoutSec 15 -ErrorAction Stop | Select-Object Number,Path,UniqueId,SerialNumber,Size,BusType,IsBoot,IsSystem,BootFromDisk,IsClustered,IsOffline,IsReadOnly); ConvertTo-Json -InputObject $disks -Depth 3 -Compress";
    let bytes = super::process::capture(
        Command::new(executable).args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            QUERY,
        ]),
        cancel,
        Duration::from_secs(20),
    )?;
    parse(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cim_arrays_preserve_types_and_missing_information() {
        let input = serde_json::json!([{"Number":2,"Path":r"\\?\fixture#disk#interface", "UniqueId":"fixture-id", "SerialNumber":"   ","Size":63864569856u64,"BusType":7,"IsBoot":false,"IsSystem":false,"BootFromDisk":false,"IsClustered":false,"IsOffline":false,"IsReadOnly":false}]);
        let values = parse(&serde_json::to_vec(&input).unwrap()).unwrap();
        let report = super::super::from_observations(values).unwrap();
        assert!(matches!(
            &report.entries()[0].observation,
            Observation::Windows { serial: None, .. }
        ));
        assert!(parse(b"[]").unwrap().is_empty());
        assert!(parse(b"null").is_err());
        assert!(parse(b"{}").is_err());
        let mut bad = input;
        bad[0]["IsSystem"] = serde_json::json!("false");
        assert!(parse(&serde_json::to_vec(&bad).unwrap()).is_err());
    }
}
