//! Native media ownership. Metadata is an intent until these independent OS checks
//! establish a retained whole-device handle and all relevant volume locks.
use super::{
    native_io::NativeFile,
    sector_io::{Geometry, SectorDevice, SectorIo},
    windows_storage::{Disk, Snapshot},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        FILE_FLAG_NO_BUFFERING, FILE_FLAG_WRITE_THROUGH, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FindFirstVolumeW, FindNextVolumeW, FindVolumeClose,
        GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
        IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
    },
    System::{
        IO::DeviceIoControl,
        Ioctl::{
            FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME, FSCTL_UNLOCK_VOLUME, IOCTL_DISK_IS_WRITABLE,
            IOCTL_STORAGE_CHECK_VERIFY2, IOCTL_STORAGE_GET_DEVICE_NUMBER,
            IOCTL_STORAGE_QUERY_PROPERTY,
        },
        SystemInformation::GetSystemWindowsDirectoryW,
    },
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub number: u32,
    pub interface_path: String,
    pub unique_id: Option<String>,
    pub serial: Option<String>,
    pub capacity: u64,
    pub media_counter: u32,
}
impl Choice {
    pub fn observed(disk: &Disk, media_counter: u32) -> Self {
        Self {
            number: disk.number,
            interface_path: disk.path.clone(),
            unique_id: disk.unique_id.clone(),
            serial: disk.serial.clone(),
            capacity: disk.size,
            media_counter,
        }
    }
    fn matches(&self, disk: &Disk) -> bool {
        self == &Self::observed(disk, self.media_counter)
    }
}

#[derive(Clone)]
pub struct InventoryEntry {
    pub choice: Option<Choice>,
    pub size: u64,
    pub label: String,
    pub unavailable_reason: String,
}
impl InventoryEntry {
    pub fn display(&self) -> String {
        if self.choice.is_some() {
            self.label.clone()
        } else {
            format!("{} [Unavailable: {}]", self.label, self.unavailable_reason)
        }
    }
}
/// Unprivileged selection evidence. Candidate disk handles request zero data
/// access and are immediately closed. No raw reads, writes, locks or dismounts.
pub fn inventory(cancel: &crate::cancel::Token) -> Result<Vec<InventoryEntry>> {
    let snapshot = super::windows_storage::collect(cancel)?;
    let protection =
        (|| -> Result<HashSet<u32>> { protected(&snapshot, &volumes()?, &system_volume()?) })();
    snapshot
        .disks()
        .iter()
        .map(|disk| {
            cancel.check()?;
            let observed = (|| -> Result<Choice> {
                crate::media_policy::validate_card_capacity(disk.size)?;
                ensure!(
                    matches!(disk.bus_type, Some(7 | 12 | 13)),
                    "only USB/SD/MMC cards are supported"
                );
                ensure!(
                    [
                        disk.is_boot,
                        disk.is_system,
                        disk.boot_from_disk,
                        disk.is_clustered,
                        disk.is_offline,
                        disk.is_read_only
                    ]
                    .iter()
                    .all(|v| *v == Some(false)),
                    "critical, offline, read-only, clustered or unknown disk"
                );
                let protected = protection
                    .as_ref()
                    .map_err(|_| anyhow::anyhow!("running-system backing cannot be established"))?;
                ensure!(!protected.contains(&disk.number), "running-system disk");
                let file = OpenOptions::new()
                    .access_mode(0)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                    .open(&disk.path)
                    .context("reader does not permit unprivileged card identity checks")?;
                let (kind, number, partition) = number(&file)?;
                ensure!(
                    kind == 7 && number == disk.number && matches!(partition, 0 | u32::MAX),
                    "whole-card identity changed"
                );
                ensure!(
                    Some(removable_bus(&file)? as u16) == disk.bus_type,
                    "reader is not supported removable media"
                );
                Ok(Choice::observed(disk, counter(&file)?))
            })();
            let label = format!(
                "Disk {} — {:.1} GiB — {}",
                disk.number,
                disk.size as f64 / 1024_f64.powi(3),
                disk.serial.as_deref().unwrap_or("no serial reported")
            );
            let (choice, unavailable_reason) = match observed {
                Ok(choice) => (Some(choice), String::new()),
                Err(error) => (None, format!("{error:#}")),
            };
            Ok(InventoryEntry {
                choice,
                size: disk.size,
                label,
                unavailable_reason,
            })
        })
        .collect()
}
fn u32_at(bytes: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        bytes
            .get(offset..offset + 4)
            .context("short native response")?
            .try_into()?,
    ))
}
fn control(file: &File, code: u32, input: &[u8], output: &mut [u8]) -> Result<usize> {
    let mut returned = 0;
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            code,
            if input.is_empty() {
                ptr::null()
            } else {
                input.as_ptr().cast()
            },
            input.len() as u32,
            if output.is_empty() {
                ptr::null_mut()
            } else {
                output.as_mut_ptr().cast()
            },
            output.len() as u32,
            &mut returned,
            ptr::null_mut(),
        )
    };
    ensure!(
        ok != 0,
        "native media control {code:#x} failed: {}",
        io::Error::last_os_error()
    );
    ensure!(
        returned as usize <= output.len(),
        "native media returned an invalid length"
    );
    Ok(returned as usize)
}
fn counter(file: &File) -> Result<u32> {
    let mut out = [0u8; 4];
    ensure!(
        control(file, IOCTL_STORAGE_CHECK_VERIFY2, &[], &mut out)? == 4,
        "media change counter unavailable"
    );
    u32_at(&out, 0)
}
fn number(file: &File) -> Result<(u32, u32, u32)> {
    let mut out = [0u8; 12];
    ensure!(
        control(file, IOCTL_STORAGE_GET_DEVICE_NUMBER, &[], &mut out)? == 12,
        "disk number response is incomplete"
    );
    Ok((u32_at(&out, 0)?, u32_at(&out, 4)?, u32_at(&out, 8)?))
}
fn storage_descriptor(file: &File) -> Result<(bool, u32)> {
    let query = [0u8; 12];
    let mut header = [0u8; 8];
    ensure!(
        control(file, IOCTL_STORAGE_QUERY_PROPERTY, &query, &mut header)? == 8,
        "storage descriptor header is incomplete"
    );
    let size = u32_at(&header, 4)? as usize;
    ensure!(
        (36..=65536).contains(&size),
        "unsupported storage descriptor size"
    );
    let mut bytes = vec![0u8; size];
    let used = control(file, IOCTL_STORAGE_QUERY_PROPERTY, &query, &mut bytes)?;
    ensure!(
        used >= 36 && u32_at(&bytes, 4)? as usize <= used,
        "storage descriptor is incomplete"
    );
    ensure!(bytes[10] <= 1, "invalid removable-media descriptor");
    Ok((bytes[10] == 1, u32_at(&bytes, 28)?))
}
fn removable_bus(file: &File) -> Result<u32> {
    let (removable, bus) = storage_descriptor(file)?;
    ensure!(
        removable,
        "only removable media are supported by this adapter"
    );
    ensure!(
        matches!(bus, 7 | 12 | 13),
        "unsupported native media transport"
    );
    Ok(bus)
}
fn text(buffer: &[u16]) -> Result<String> {
    let n = buffer
        .iter()
        .position(|c| *c == 0)
        .context("unterminated native volume name")?;
    OsString::from_wide(&buffer[..n])
        .into_string()
        .map_err(|_| anyhow::anyhow!("invalid native volume Unicode"))
}
fn volume_path(name: &str) -> Result<String> {
    ensure!(
        name.starts_with(r"\\?\Volume{") && name.ends_with("}\\") && name.len() <= 128,
        "invalid volume GUID name"
    );
    Ok(name[..name.len() - 1].to_owned())
}
fn extents(file: &File) -> Result<Vec<u32>> {
    let mut out = vec![0u8; 8 + 256 * 24];
    let used = control(file, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &[], &mut out)?;
    let count = u32_at(&out[..used], 0)? as usize;
    ensure!(
        (1..=256).contains(&count) && used >= 8 + count * 24,
        "unsupported volume extent response"
    );
    let mut disks = Vec::new();
    for i in 0..count {
        let at = 8 + i * 24;
        let start = i64::from_le_bytes(out[at + 8..at + 16].try_into()?);
        let length = i64::from_le_bytes(out[at + 16..at + 24].try_into()?);
        ensure!(start >= 0 && length > 0, "invalid volume extent");
        disks.push(u32_at(&out, at)?);
    }
    Ok(disks)
}
struct Volume {
    name: String,
    disks: Vec<u32>,
}
fn volumes() -> Result<Vec<Volume>> {
    volumes_with_locks(&[])
}
fn volumes_with_locks(locks: &[VolumeLock]) -> Result<Vec<Volume>> {
    struct Search(windows_sys::Win32::Foundation::HANDLE);
    impl Drop for Search {
        fn drop(&mut self) {
            unsafe {
                FindVolumeClose(self.0);
            }
        }
    }
    let mut buffer = vec![0u16; 32768];
    let raw = unsafe { FindFirstVolumeW(buffer.as_mut_ptr(), buffer.len() as u32) };
    ensure!(
        raw != INVALID_HANDLE_VALUE,
        "cannot enumerate native volumes: {}",
        io::Error::last_os_error()
    );
    let search = Search(raw);
    let mut result = Vec::new();
    let mut names = HashSet::new();
    loop {
        ensure!(result.len() < 4096, "too many native volumes");
        let name = text(&buffer)?;
        ensure!(
            names.insert(name.to_ascii_lowercase()),
            "duplicate native volume"
        );
        // A locked volume can reject a second open, including metadata-only
        // opens. Re-query its retained lock handle instead of reopening it.
        let opened;
        let file = if let Some(lock) = locks
            .iter()
            .find(|lock| lock.name.eq_ignore_ascii_case(&name))
        {
            lock.file.as_ref().context("volume lock was released")?
        } else {
            opened = OpenOptions::new()
                .access_mode(0)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                .open(volume_path(&name)?)?;
            &opened
        };
        let disks = match extents(file) {
            Ok(disks) => disks,
            Err(error) => {
                // Optical volumes cannot be a removable whole-disk candidate. Any
                // unclassified disk-backed extent failure prevents admission.
                if number(file).is_ok_and(|(kind, _, _)| kind == 2) {
                    Vec::new()
                } else {
                    return Err(error).context("volume backing is unresolved");
                }
            }
        };
        result.push(Volume { name, disks });
        buffer.fill(0);
        if unsafe { FindNextVolumeW(search.0, buffer.as_mut_ptr(), buffer.len() as u32) } == 0 {
            let error = io::Error::last_os_error();
            ensure!(
                error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32),
                "native volume enumeration failed: {error}"
            );
            break;
        }
    }
    Ok(result)
}
fn system_volume() -> Result<String> {
    let mut system = vec![0u16; 32768];
    let length =
        unsafe { GetSystemWindowsDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
    ensure!(
        length > 0 && length < system.len(),
        "cannot locate native system directory"
    );
    let mut root = vec![0u16; 32768];
    ensure!(
        unsafe { GetVolumePathNameW(system.as_ptr(), root.as_mut_ptr(), root.len() as u32) } != 0,
        "cannot locate system volume mount"
    );
    let mut name = vec![0u16; 32768];
    ensure!(
        unsafe {
            GetVolumeNameForVolumeMountPointW(root.as_ptr(), name.as_mut_ptr(), name.len() as u32)
        } != 0,
        "cannot locate system volume GUID"
    );
    text(&name)
}
fn protected(snapshot: &Snapshot, volumes: &[Volume], system: &str) -> Result<HashSet<u32>> {
    let known: HashSet<_> = snapshot.disks().iter().map(|d| d.number).collect();
    let mut result = HashSet::new();
    let mut boot = false;
    let mut sys = false;
    for disk in snapshot.disks() {
        boot |= disk.is_boot == Some(true);
        sys |= disk.is_system == Some(true);
        let critical = [disk.is_boot, disk.is_system, disk.boot_from_disk]
            .iter()
            .any(|f| *f != Some(false));
        if critical {
            ensure!(
                disk.bus_type.is_some_and(|b| matches!(
                    b,
                    1 | 2 | 3 | 4 | 5 | 6 | 7 | 9 | 10 | 11 | 12 | 13 | 17
                )),
                "critical disk backing is unresolved"
            );
            result.insert(disk.number);
        }
    }
    for part in snapshot.partitions() {
        ensure!(
            known.contains(&part.disk_number),
            "partition references an unknown disk"
        );
        boot |= part.is_boot == Some(true);
        sys |= part.is_system == Some(true);
        if part.is_boot != Some(false) || part.is_system != Some(false) {
            result.insert(part.disk_number);
        }
    }
    ensure!(boot && sys, "boot/system ancestry is incomplete");
    let volume = volumes
        .iter()
        .find(|v| v.name.eq_ignore_ascii_case(system))
        .context("system volume backing was not enumerated")?;
    ensure!(
        !volume.disks.is_empty(),
        "system volume has no disk backing"
    );
    for disk in &volume.disks {
        ensure!(known.contains(disk), "system backing disk is unresolved");
        result.insert(*disk);
    }
    Ok(result)
}
struct VolumeLock {
    name: String,
    file: Option<File>,
    locked: bool,
}
impl VolumeLock {
    fn acquire(volume: &Volume, disk: u32) -> Result<Self> {
        ensure!(
            volume.disks.iter().all(|d| *d == disk),
            "volume spans another disk"
        );
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(volume_path(&volume.name)?)?;
        ensure!(
            extents(&file)?.iter().all(|d| *d == disk),
            "volume backing changed before lock"
        );
        control(&file, FSCTL_LOCK_VOLUME, &[], &mut [])
            .context("card volume is busy; close applications using it")?;
        let lease = Self {
            name: volume.name.clone(),
            file: Some(file),
            locked: true,
        };
        control(
            lease.file.as_ref().unwrap(),
            FSCTL_DISMOUNT_VOLUME,
            &[],
            &mut [],
        )
        .context("cannot dismount the locked card volume")?;
        Ok(lease)
    }
    fn release(mut self) -> Result<()> {
        let result = if self.locked {
            control(
                self.file.as_ref().unwrap(),
                FSCTL_UNLOCK_VOLUME,
                &[],
                &mut [],
            )
            .map(|_| ())
        } else {
            Ok(())
        };
        self.locked = false;
        drop(self.file.take());
        result
    }
}
impl Drop for VolumeLock {
    fn drop(&mut self) {
        if self.locked
            && let Some(file) = &self.file
        {
            let _ = control(file, FSCTL_UNLOCK_VOLUME, &[], &mut []);
        }
    }
}
struct ClaimedDevice {
    native: NativeFile,
    identity: File,
    counter: u32,
}
impl ClaimedDevice {
    fn check(&self) -> io::Result<()> {
        let current = counter(&self.identity).map_err(io::Error::other)?;
        if current != self.counter {
            return Err(io::Error::other("card media changed during the operation"));
        }
        Ok(())
    }
}
impl SectorDevice for ClaimedDevice {
    fn geometry(&mut self) -> io::Result<Geometry> {
        self.check()?;
        self.native.geometry()
    }
    fn read_aligned(&mut self, offset: u64, bytes: &mut [u8]) -> io::Result<()> {
        self.check()?;
        self.native.read_aligned(offset, bytes)
    }
    fn write_aligned(&mut self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        self.check()?;
        self.native.write_aligned(offset, bytes)
    }
    fn synchronize(&mut self) -> io::Result<()> {
        self.check()?;
        self.native.synchronize()
    }
}
impl super::sector_io::EjectDevice for ClaimedDevice {
    fn eject(self) -> io::Result<()> {
        // Keep the identity descriptor alive through the control request and
        // check the insertion counter immediately before touching the medium.
        self.check()?;
        super::sector_io::EjectDevice::eject(self.native)
    }
}
/// Owns the exact opened device and child-volume locks. Cannot be reconstructed
/// from a client JSON review, cloned or reopened through a path during writing.
pub struct Lease {
    io: Option<SectorIo<ClaimedDevice>>,
    locks: Vec<VolumeLock>,
    capacity: u64,
    media_counter: u32,
}
impl Lease {
    /// The UI consents to dismounting the selected card when requesting prepare.
    /// Busy locks fail; no forced dismount or fallback target is attempted.
    pub fn prepare(
        choice: &Choice,
        minimum_capacity: u64,
        large_ack: bool,
        allow_dismount: bool,
        cancel: &crate::cancel::Token,
    ) -> Result<Self> {
        Self::prepare_access(
            choice,
            minimum_capacity,
            large_ack,
            allow_dismount,
            cancel,
            true,
        )
    }
    /// The raw disk capability requests read access only. Volume locks still
    /// require their existing native control handles; eligibility is unchanged.
    pub fn prepare_read_only(
        choice: &Choice,
        minimum_capacity: u64,
        large_ack: bool,
        allow_dismount: bool,
        cancel: &crate::cancel::Token,
    ) -> Result<Self> {
        Self::prepare_access(
            choice,
            minimum_capacity,
            large_ack,
            allow_dismount,
            cancel,
            false,
        )
    }
    fn prepare_access(
        choice: &Choice,
        minimum_capacity: u64,
        large_ack: bool,
        allow_dismount: bool,
        cancel: &crate::cancel::Token,
        writable: bool,
    ) -> Result<Self> {
        crate::media_policy::validate_card_capacity(choice.capacity)?;
        ensure!(
            super::windows_helper_entry::is_elevated()?,
            "native card preparation requires the helper"
        );
        ensure!(
            choice.capacity <= crate::media_policy::LARGE_TARGET_BYTES || large_ack,
            "large target confirmation is required"
        );
        cancel.check()?;
        let snapshot = super::windows_storage::collect(cancel)?;
        let selected = snapshot
            .disks()
            .iter()
            .find(|d| choice.matches(d))
            .context("selected card changed; refresh and review it")?;
        ensure!(
            matches!(selected.bus_type, Some(7 | 12 | 13)),
            "only USB/SD/MMC media are supported"
        );
        ensure!(
            [
                selected.is_boot,
                selected.is_system,
                selected.boot_from_disk,
                selected.is_clustered,
                selected.is_offline,
                selected.is_read_only
            ]
            .iter()
            .all(|f| *f == Some(false)),
            "card is critical, offline, read-only, clustered or unknown"
        );
        ensure!(selected.size >= minimum_capacity, "card is too small");
        let before = volumes()?;
        let system = system_volume()?;
        ensure!(
            !protected(&snapshot, &before, &system)?.contains(&selected.number),
            "selected disk is protected by the running system"
        );
        ensure!(
            allow_dismount || !before.iter().any(|v| v.disks.contains(&selected.number)),
            "card volumes require explicit dismount consent"
        );
        cancel.check()?;
        let file = OpenOptions::new()
            .read(true)
            .write(writable)
            .share_mode(0)
            .custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH)
            .open(&selected.path)
            .context("cannot exclusively open the selected whole card")?;
        let (kind, number, partition) = number(&file)?;
        ensure!(
            kind == 7 && number == selected.number && matches!(partition, 0 | u32::MAX),
            "opened object is not the selected whole disk"
        );
        ensure!(
            Some(removable_bus(&file)? as u16) == selected.bus_type,
            "opened media transport changed"
        );
        if writable {
            control(&file, IOCTL_DISK_IS_WRITABLE, &[], &mut []).context("card is not writable")?;
        }
        let media_counter = counter(&file)?;
        ensure!(
            media_counter == choice.media_counter,
            "card media changed after selection; refresh and review it"
        );
        let identity = file.try_clone()?;
        let native = NativeFile::from_owned(file, selected.size)?;
        let io = SectorIo::new(ClaimedDevice {
            native,
            identity,
            counter: media_counter,
        })?;
        ensure!(
            io.capacity() == selected.size,
            "card capacity changed during preparation"
        );
        let mut lease = Self {
            io: Some(io),
            locks: Vec::new(),
            capacity: selected.size,
            media_counter,
        };
        for volume in &before {
            if volume.disks.contains(&selected.number) {
                cancel.check()?;
                lease
                    .locks
                    .push(VolumeLock::acquire(volume, selected.number)?);
            }
        }
        let after = volumes_with_locks(&lease.locks)?;
        ensure!(
            !protected(&snapshot, &after, &system)?.contains(&selected.number),
            "system backing changed during card preparation"
        );
        ensure!(
            after
                .iter()
                .filter(|v| v.disks.contains(&selected.number))
                .all(|v| before
                    .iter()
                    .any(|b| b.name.eq_ignore_ascii_case(&v.name) && b.disks == v.disks)),
            "new card volumes appeared during preparation"
        );
        cancel.check()?;
        lease.io.as_mut().unwrap().revalidate()?;
        Ok(lease)
    }
    pub fn revalidate(&mut self) -> Result<()> {
        self.io
            .as_mut()
            .context("card lease released")?
            .revalidate()?;
        Ok(())
    }
    pub fn capacity(&self) -> u64 {
        self.capacity
    }
    pub fn media_counter(&self) -> u32 {
        self.media_counter
    }
    pub fn synchronize_incomplete(&mut self) -> Result<()> {
        self.io
            .as_mut()
            .context("card lease released")?
            .synchronize_incomplete()?;
        Ok(())
    }
    pub fn release(mut self) -> Result<()> {
        drop(self.io.take());
        let mut failure = None;
        for lock in self.locks.drain(..) {
            if let Err(error) = lock.release()
                && failure.is_none()
            {
                failure = Some(error);
            }
        }
        if let Some(error) = failure {
            return Err(error).context("card volume cleanup failed");
        }
        Ok(())
    }
    /// Eject only through the retained whole-disk capability. Volume-lock
    /// cleanup still runs after driver refusal and cannot turn into success.
    pub fn eject(mut self) -> Result<()> {
        let operation = self.revalidate().and_then(|()| {
            self.io
                .take()
                .context("card lease released")?
                .eject()
                .map_err(Into::into)
        });
        let cleanup = self.release();
        match (operation, cleanup) {
            (Ok(()), result) => result,
            (Err(primary), Ok(())) => Err(primary),
            (Err(primary), Err(cleanup)) => {
                Err(primary.context(format!("eject volume cleanup also failed: {cleanup}")))
            }
        }
    }
}
impl Read for Lease {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.io
            .as_mut()
            .ok_or_else(|| io::Error::other("card lease released"))?
            .read(b)
    }
}
impl Write for Lease {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.io
            .as_mut()
            .ok_or_else(|| io::Error::other("card lease released"))?
            .write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.io
            .as_mut()
            .ok_or_else(|| io::Error::other("card lease released"))?
            .flush()
    }
}
impl Seek for Lease {
    fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
        self.io
            .as_mut()
            .ok_or_else(|| io::Error::other("card lease released"))?
            .seek(p)
    }
}

/// Read-only integration observation. Volume metadata handles request zero data
/// access; this does not open a raw disk, claim a card or issue a write/unmount.
pub fn metadata_smoke() -> Result<(usize, usize)> {
    let found = volumes()?;
    let system = system_volume()?;
    let backing = found
        .iter()
        .find(|v| v.name.eq_ignore_ascii_case(&system))
        .context("running system volume is not enumerated")?;
    ensure!(
        !backing.disks.is_empty(),
        "running system has no known volume extents"
    );
    Ok((found.len(), backing.disks.len()))
}

#[cfg(test)]
mod tests {
    use super::super::windows_storage::{Partition, snapshot_for_test};
    use super::*;
    #[test]
    #[ignore = "requires an already-opened, newly created hosted-runner 64 MiB virtual disk"]
    fn owned_volume_claim_proof() {
        use std::{
            os::windows::io::AsHandle,
            time::{Duration, Instant},
        };
        assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
        assert_eq!(
            std::env::var("RUNNER_ENVIRONMENT").as_deref(),
            Ok("github-hosted")
        );
        let file = File::from(std::io::stdin().as_handle().try_clone_to_owned().unwrap());
        let mut native =
            NativeFile::from_owned(file.try_clone().unwrap(), 64 * 1024 * 1024).unwrap();
        assert_eq!(native.geometry().unwrap().capacity, 64 * 1024 * 1024);
        let (_, bus) = storage_descriptor(&file).unwrap();
        assert!(
            matches!(bus, 14 | 15),
            "owned claim proof accepts virtual media only"
        );
        let (kind, disk, partition) = number(&file).unwrap();
        assert_eq!(kind, 7);
        assert!(matches!(partition, 0 | u32::MAX));
        let snapshot =
            super::super::windows_storage::collect(&crate::cancel::Token::default()).unwrap();
        let observed = snapshot.disks().iter().find(|d| d.number == disk).unwrap();
        assert_eq!(observed.size, 64 * 1024 * 1024);
        assert_eq!(observed.is_boot, Some(false));
        assert_eq!(observed.is_system, Some(false));
        assert_eq!(observed.boot_from_disk, Some(false));
        assert!(matches!(observed.bus_type, Some(14 | 15)));
        // The only derived raw path is independently tied to the supervisor's
        // retained virtual-disk capability. No target argument is accepted.
        assert!(
            OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .open(format!(r"\\.\PhysicalDrive{disk}"))
                .is_err(),
            "whole-disk exclusivity was not retained"
        );
        let found = volumes().unwrap();
        let owned: Vec<_> = found
            .into_iter()
            .filter(|v| v.disks.contains(&disk))
            .collect();
        assert_eq!(
            owned.len(),
            1,
            "supervisor must create exactly one owned FAT volume"
        );
        assert_eq!(owned[0].disks, vec![disk]);
        assert!(
            VolumeLock::acquire(&owned[0], disk).is_err(),
            "supervisor's open file did not prevent locking"
        );
        println!("NIBOS_CLAIM_BUSY_REJECTED");
        std::io::stdout().flush().unwrap();
        // The supervisor closes its busy-file fixture only after observing that
        // rejection. Retry solely this owned virtual volume, with a hard bound.
        let until = Instant::now() + Duration::from_secs(10);
        let lock = loop {
            match VolumeLock::acquire(&owned[0], disk) {
                Ok(lock) => break lock,
                Err(error) => {
                    assert!(
                        Instant::now() < until,
                        "owned volume remained busy: {error:#}"
                    );
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        };
        let locks = vec![lock];
        let retained = volumes_with_locks(&locks).unwrap();
        assert!(
            retained
                .iter()
                .any(|v| v.name.eq_ignore_ascii_case(&owned[0].name) && v.disks == vec![disk])
        );
        let competing = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(volume_path(&owned[0].name).unwrap());
        if let Ok(competing) = competing {
            assert!(control(&competing, FSCTL_LOCK_VOLUME, &[], &mut []).is_err());
        }
        for lock in locks {
            lock.release().unwrap();
        }
        println!(
            "NIBOS_CLAIM_RESULT:{}",
            serde_json::json!({"owned_virtual_bytes":64*1024*1024,"busy_rejected":true,"exclusive_disk_contender_rejected":true,"volume_lock_contender_rejected":true,"locked_extents_revalidated":true,"released":true,"rust_raw_bytes_written":0})
        );
        std::io::stdout().flush().unwrap();
    }
    fn disk(number: u32, bus: u16, boot: bool) -> Disk {
        Disk {
            number,
            path: format!(r"\\?\disk#{number}"),
            unique_id: Some(format!("id-{number}")),
            serial: Some(format!("serial-{number}")),
            size: 64 * 1024 * 1024,
            bus_type: Some(bus),
            is_boot: Some(boot),
            is_system: Some(boot),
            boot_from_disk: Some(boot),
            is_clustered: Some(false),
            is_offline: Some(false),
            is_read_only: Some(false),
        }
    }
    #[test]
    fn system_volume_all_backing_disks_and_critical_partitions_are_protected() {
        let snapshot = snapshot_for_test(
            vec![disk(0, 17, true), disk(1, 7, false), disk(2, 7, false)],
            vec![Partition {
                disk_number: 2,
                is_boot: Some(false),
                is_system: Some(true),
            }],
        );
        let volumes = vec![Volume {
            name: "system".into(),
            disks: vec![0, 1],
        }];
        let protected = protected(&snapshot, &volumes, "system").unwrap();
        assert_eq!(protected, HashSet::from([0, 1, 2]));
    }
    #[test]
    fn missing_or_composite_critical_backing_never_approves_a_card() {
        for bus in [0, 8, 14, 15, 16, 99] {
            let snapshot = snapshot_for_test(vec![disk(0, bus, true)], vec![]);
            assert!(
                protected(
                    &snapshot,
                    &[Volume {
                        name: "system".into(),
                        disks: vec![0]
                    }],
                    "system"
                )
                .is_err()
            );
        }
        let snapshot = snapshot_for_test(vec![disk(0, 17, true)], vec![]);
        assert!(protected(&snapshot, &[], "system").is_err());
        assert!(
            protected(
                &snapshot,
                &[Volume {
                    name: "system".into(),
                    disks: vec![99]
                }],
                "system"
            )
            .is_err()
        );
        let snapshot = snapshot_for_test(vec![disk(0, 17, false)], vec![]);
        assert!(
            protected(
                &snapshot,
                &[Volume {
                    name: "system".into(),
                    disks: vec![0]
                }],
                "system"
            )
            .is_err()
        );
    }
    #[test]
    fn selection_identity_cannot_be_replaced_by_just_a_disk_number() {
        let original = disk(2, 7, false);
        let choice = Choice::observed(&original, 7);
        assert!(choice.matches(&original));
        for field in [0, 1, 2, 3] {
            let mut changed = original.clone();
            match field {
                0 => changed.path.push('x'),
                1 => changed.size *= 2,
                2 => changed.unique_id = Some("other".into()),
                _ => changed.serial = Some("other".into()),
            }
            assert!(!choice.matches(&changed));
        }
    }
}
