//! Linux exclusive device binding and verification-cache handling.
use crate::compat::{PreserveProof, probe};
use crate::image::{CheckedImage, PreparedSource};
use crate::target::{Target, revalidate};
use crate::write::{
    DataMode, Phase, PreparedImage, Progress, WriteOptions, cancelled, finish_with_cleanup,
    write_prepared,
};
use anyhow::{Context, Result, ensure};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::sync::atomic::AtomicBool;

const BLKGETSIZE64: libc::c_ulong = 0x8008_1272;
const BLKFLSBUF: libc::c_ulong = 0x1261;

fn block_size(file: &File) -> Result<u64> {
    let mut bytes = 0_u64;
    // SAFETY: BLKGETSIZE64 writes one u64 to the supplied valid pointer.
    let rc = unsafe { libc::ioctl(file.as_raw_fd(), BLKGETSIZE64, &mut bytes) };
    ensure!(rc == 0 && bytes > 0, "cannot read block-device capacity");
    Ok(bytes)
}

fn open_bound_target(expected: &Target, writable: bool) -> Result<(Target, File)> {
    ensure!(cfg!(target_os = "linux"), "physical writing is Linux-only");
    // SAFETY: geteuid has no arguments and reads process credentials.
    ensure!(
        unsafe { libc::geteuid() } == 0,
        "card access requires administrator authorization"
    );
    let target = revalidate(expected)?;
    ensure!(
        target.size >= 15_000_000_000,
        "a 16 GB or larger microSD card is required"
    );
    let device = OpenOptions::new()
        .read(true)
        .write(writable)
        .custom_flags(libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&target.device_path)
        .context("open selected card exclusively")?;
    let meta = device.metadata()?;
    ensure!(
        meta.file_type().is_block_device(),
        "target is not a block device"
    );
    let (major, minor) = target
        .major_minor
        .split_once(':')
        .context("invalid disk major:minor")?;
    let major: u32 = major.parse().context("invalid disk major")?;
    let minor: u32 = minor.parse().context("invalid disk minor")?;
    ensure!(
        libc::major(meta.rdev()) == major && libc::minor(meta.rdev()) == minor,
        "opened card changed identity"
    );
    ensure!(
        block_size(&device)? == target.size,
        "opened card changed capacity"
    );
    revalidate(&target)?;
    Ok((target, device))
}

pub fn probe_block(expected: &Target, image: &CheckedImage) -> Result<PreserveProof> {
    let (target, mut device) = open_bound_target(expected, false)?;
    probe(&mut device, target.size, image)
}

pub fn stream_backup_block_cancellable(
    expected: &Target,
    mut output: impl Write,
    cancel: &AtomicBool,
) -> Result<()> {
    cancelled(cancel)?;
    let (target, mut device) = open_bound_target(expected, false)?;
    let mut buffer = vec![0; 1024 * 1024];
    let mut copied = 0;
    while copied < target.size {
        cancelled(cancel)?;
        let take = (target.size - copied).min(buffer.len() as u64) as usize;
        let n = device
            .read(&mut buffer[..take])
            .context("read whole-card backup")?;
        ensure!(n > 0, "card ended during backup");
        output
            .write_all(&buffer[..n])
            .context("stream whole-card backup")?;
        copied += n as u64;
    }
    cancelled(cancel)?;
    output.flush().context("flush backup stream")?;
    revalidate(&target).context("card changed during backup")?;
    Ok(())
}

pub fn write_block(
    expected: &Target,
    image: &CheckedImage,
    mode: DataMode,
    provision_text: Option<&str>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(Progress),
) -> Result<()> {
    cancelled(cancel)?;
    progress(Progress {
        phase: Phase::StagingImage,
        done: 0,
        total: 1,
    });
    // Prepare before even opening the destination. Missing/changed input and
    // temporary-space failures must not invalidate an otherwise usable card.
    let prepared = PreparedImage {
        image,
        source: PreparedSource::new(image, cancel)?,
    };
    cancelled(cancel)?;
    let (target, mut device) = open_bound_target(expected, true)?;
    let result = write_prepared(
        &mut device,
        target.size,
        prepared,
        WriteOptions {
            data_mode: mode,
            provision_text,
        },
        cancel,
        progress,
        |device| {
            device.sync_all().context("sync card")?;
            // SAFETY: BLKFLSBUF takes no pointer argument; it flushes and invalidates this block device.
            let rc = unsafe { libc::ioctl(device.as_raw_fd(), BLKFLSBUF) };
            ensure!(
                rc == 0,
                "could not invalidate card cache before verification"
            );
            Ok(())
        },
    );
    finish_with_cleanup(result, || device.sync_all().context("sync incomplete card"))
}
