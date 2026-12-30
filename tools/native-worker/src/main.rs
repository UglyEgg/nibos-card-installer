//! CI-only worker. Receives one already-opened scratch-device capability on stdin.
//! Not an installer helper or packaged application. Explicit CI helper-startup mode
//! exercises only a fixed installed no-op helper; ordinary checks never invoke it.
#[path = "../../../src/cancel.rs"]
pub mod cancel;
#[cfg(target_os = "macos")]
#[path = "../../../src/platform/macos_authorization.rs"]
pub mod macos_authorization;
#[cfg(target_os = "macos")]
#[path = "../../../src/platform/macos_claim.rs"]
pub mod macos_claim;
#[cfg(target_os = "macos")]
#[path = "../../../src/platform/macos_claimed_io.rs"]
pub mod macos_claimed_io;
#[cfg(target_os = "macos")]
#[path = "../../../src/platform/macos_lease.rs"]
pub mod macos_lease;
#[cfg(target_os = "macos")]
#[path = "../../../src/platform/macos_media.rs"]
pub mod macos_media;
#[cfg(target_os = "macos")]
#[path = "../../../src/platform/macos_namespace.rs"]
pub mod macos_namespace;
#[path = "../../../src/platform/native_io.rs"]
pub mod native_io;
#[cfg(unix)]
#[path = "../../../src/native_unix.rs"]
pub mod native_unix;
#[cfg(windows)]
pub mod platform;
#[cfg(unix)]
#[path = "platform_unix.rs"]
pub mod platform;
#[path = "../../../src/platform/sector_io.rs"]
pub mod sector_io;
#[cfg(windows)]
mod windows_gui;
#[cfg(windows)]
#[path = "../../../src/platform/windows_helper_entry.rs"]
pub mod windows_helper_entry;
#[cfg(windows)]
#[path = "../../../src/platform/windows_helper_trust.rs"]
pub mod windows_helper_trust;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
};
const SIZE: u64 = 64 * 1024 * 1024;
const BLOCK: usize = 1024 * 1024;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--build-info" {
        println!(
            "{}",
            serde_json::json!({"kind":"ci-only-opened-capability-worker","platform":std::env::consts::OS,
                "production_helper":false,"crt_static":cfg!(target_feature="crt-static")})
        );
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    if args.len() == 1 && args[0] == "--system-protection-smoke" {
        let report = platform::topology_source::system_protection_report(&cancel::Token::default())
            .map_err(|_| {
                io::Error::other(
                    "system backing could not be established; provider diagnostics withheld",
                )
            })?;
        println!("{report}");
        return Ok(());
    }
    #[cfg(windows)]
    if args.len() == 1 && args[0] == "--ci-gui-host-preflight-file" {
        if !windows_gui::record_preflight()? {
            return Err(io::Error::other(
                "owned standard-user preflight failed; consult bounded receipt",
            )
            .into());
        }
        return Ok(());
    }
    #[cfg(windows)]
    if args.len() == 1
        && (args[0] == "--ci-installed-gui-window" || args[0] == "--ci-gui-host-preflight")
    {
        let report = windows_gui::run(args[0] == "--ci-gui-host-preflight");
        println!("{}", serde_json::to_string(&report)?);
        if !report.success {
            return Err(
                io::Error::other("owned GUI observation failed; consult bounded report").into(),
            );
        }
        return Ok(());
    }
    #[cfg(windows)]
    if args.len() == 1 && args[0] == "--volume-metadata-smoke" {
        let (volumes, system_extents) = platform::windows_media::metadata_smoke()?;
        println!(
            "{}",
            serde_json::json!({"volumes":volumes,"system_extents":system_extents,"raw_device_opened":false,"volume_metadata_only":true,"physical_operations_available":false})
        );
        return Ok(());
    }
    #[cfg(windows)]
    if args.len() == 1 && args[0] == "--storage-metadata-smoke" {
        let snapshot = platform::windows_storage::collect(&cancel::Token::default())?;
        println!(
            "{}",
            serde_json::json!({"disks":snapshot.disks().len(),"partitions":snapshot.partitions().len(),"critical_disks":snapshot.disks().iter().filter(|d|d.is_boot==Some(true)||d.is_system==Some(true)||d.boot_from_disk==Some(true)).count(),"physical_operations_available":false})
        );
        return Ok(());
    }
    #[cfg(windows)]
    if args.len() == 1 && args[0] == "--installed-helper-trust" {
        let mut helper = platform::windows_helper_trust::InstalledHelper::open()?;
        helper.revalidate()?;
        println!(
            "{}",
            serde_json::json!({"installed_helper_identity_verified":true,"helper_launched":false,"physical_operations_available":false})
        );
        return Ok(());
    }
    #[cfg(windows)]
    if args.len() == 1
        && (args[0] == "--ci-helper-elevation-proof" || args[0] == "--ci-helper-control-proof")
    {
        if std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true")
            || std::env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted")
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "helper startup proof requires a separately authorized hosted job",
            )
            .into());
        }
        let result = if args[0] == "--ci-helper-control-proof" {
            platform::windows_launcher::installed_control_probe(&cancel::Token::default())?
        } else {
            platform::windows_launcher::installed_probe(&cancel::Token::default())?
        };
        println!("{}", serde_json::to_string(&result)?);
        return Ok(());
    }
    if args.len() != 1
        || (args[0] != "--owned-stdin-capability"
            && !(cfg!(any(target_os = "macos", windows)) && args[0] == "--owned-eject-capability")
            && !(cfg!(target_os = "macos")
                && (args[0] == "--owned-mount-state"
                    || args[0] == "--owned-partition-mount-state")))
        || std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true")
        || std::env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted")
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "CI-only worker requires an owned stdin capability on a disposable hosted runner",
        )
        .into());
    }
    #[cfg(any(target_os = "macos", windows))]
    if args[0] == "--owned-eject-capability" {
        println!("{}", owned_eject::run()?);
        return Ok(());
    }
    #[cfg(unix)]
    let file = {
        use std::os::fd::AsFd;
        File::from(io::stdin().as_fd().try_clone_to_owned().map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("duplicate owned stdin descriptor: {error}"),
            )
        })?)
    };
    #[cfg(windows)]
    let file = {
        use std::os::windows::io::AsHandle;
        File::from(io::stdin().as_handle().try_clone_to_owned()?)
    };
    #[cfg(target_os = "macos")]
    if args[0] == "--owned-mount-state" || args[0] == "--owned-partition-mount-state" {
        println!(
            "{}",
            owned_mount_state(&file, args[0] == "--owned-partition-mount-state")?
        );
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    let mut device = {
        let (_, identity) = native_io::macos_binding::identity(&file, SIZE, None)?;
        macos_claimed_io::ClaimedIo::from_admitted(file, SIZE, identity, cancel::Token::default())?
    };
    #[cfg(not(target_os = "macos"))]
    let mut device = native_io::NativeFile::from_opened(file, SIZE)?;
    let geometry = device.geometry();
    if geometry.capacity != SIZE {
        return Err(io::Error::other("unexpected scratch-device capacity").into());
    }
    let mut result = exercise(&mut device, geometry);
    if let Err(primary) = &result
        && let Err(cleanup) = device.synchronize_incomplete()
    {
        result = Err(io::Error::other(format!(
            "{primary}; incomplete-device synchronization also failed: {cleanup}"
        )));
    }
    #[cfg(target_os = "macos")]
    let release = device.release();
    #[cfg(not(target_os = "macos"))]
    let release = {
        drop(device);
        Ok::<(), io::Error>(())
    };
    let mut observation = match (result, release) {
        (Ok(observation), Ok(())) => observation,
        (Err(primary), Ok(())) | (Ok(_), Err(primary)) => return Err(primary.into()),
        (Err(primary), Err(cleanup)) => {
            return Err(io::Error::other(format!(
                "{primary}; native claim release also failed: {cleanup}"
            ))
            .into());
        }
    };
    observation["claimed_io_released"] = serde_json::json!(cfg!(target_os = "macos"));
    println!("{observation}");
    Ok(())
}
#[cfg(any(target_os = "macos", windows))]
mod owned_eject;
#[cfg(target_os = "macos")]
fn owned_mount_state(file: &File, partitioned: bool) -> io::Result<serde_json::Value> {
    let (name, registry_id) =
        native_io::macos_binding::identity(file, SIZE, None).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("bind owned descriptor for mount observation: {error}"),
            )
        })?;
    let device = format!("/dev/{name}");
    // The owning fixture separately requires exactly this whole disk and its
    // sole s1 child in both attachment projections. No arbitrary child input.
    let filesystem = if partitioned {
        format!("{device}s1")
    } else {
        device.clone()
    };
    // Cached kernel mount metadata only. No mount, unmount, device reopen or data I/O.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    if !(0..=1024).contains(&count) {
        return Err(io::Error::other("cannot bound mount snapshot"));
    }
    let capacity = (count as usize + 16).min(1024);
    // SAFETY: statfs is a plain C output structure. Buffer byte count agrees
    // with its allocation; a full/truncated snapshot is rejected, never retried.
    let mut records: Vec<libc::statfs> = (0..capacity)
        .map(|_| unsafe { std::mem::zeroed() })
        .collect();
    let received = unsafe {
        libc::getfsstat(
            records.as_mut_ptr(),
            (capacity * std::mem::size_of::<libc::statfs>())
                .try_into()
                .map_err(io::Error::other)?,
            libc::MNT_NOWAIT,
        )
    };
    if received < 0 || received as usize >= capacity {
        return Err(io::Error::other("incomplete kernel mount snapshot"));
    }
    let text = |bytes: &[libc::c_char]| -> io::Result<String> {
        let end = bytes
            .iter()
            .position(|b| *b == 0)
            .ok_or_else(|| io::Error::other("unterminated mount field"))?;
        String::from_utf8(bytes[..end].iter().map(|b| *b as u8).collect()).map_err(io::Error::other)
    };
    let mut points = Vec::new();
    for entry in &records[..received as usize] {
        let source = text(&entry.f_mntfromname)?;
        if partitioned && source == device {
            return Err(io::Error::other(
                "partitioned fixture has an unexpected whole-device mount",
            ));
        }
        if source == filesystem {
            points.push(text(&entry.f_mntonname)?);
        }
    }
    if points.len() > 1 {
        return Err(io::Error::other("ambiguous owned-device mounts"));
    }
    // Never export the host mount table, only records for this held capability.
    Ok(
        serde_json::json!({"device":device,"filesystem_device":filesystem,"registry_id":registry_id,"capacity":SIZE,"mount_points":points,"snapshot_complete":true}),
    )
}
fn exercise(
    device: &mut (impl Read + Write + Seek),
    g: sector_io::Geometry,
) -> io::Result<serde_json::Value> {
    for index in 0..(SIZE / BLOCK as u64) as u32 {
        let mut hash = Sha256::new();
        hash.update(b"nibos-owned-media-v1");
        hash.update(index.to_be_bytes());
        let seed = hash.finalize();
        let mut bytes = vec![0; BLOCK];
        for chunk in bytes.chunks_exact_mut(seed.len()) {
            chunk.copy_from_slice(&seed);
        }
        device.write_all(&bytes)?;
    }
    for (offset, text) in [
        (1_u64, b"nibos-byte-io".as_slice()),
        (511, b"cross-sector-write".as_slice()),
        (4093, b"provision-byte-write".as_slice()),
        (SIZE - 37, b"last-sector-marker".as_slice()),
    ] {
        device.seek(SeekFrom::Start(offset))?;
        device.write_all(text)?;
    }
    device.flush()?;
    device.rewind()?;
    let mut hash = Sha256::new();
    let mut bytes = vec![0; BLOCK];
    for _ in 0..SIZE / BLOCK as u64 {
        device.read_exact(&mut bytes)?;
        hash.update(&bytes);
    }
    Ok(
        serde_json::json!({"backend":"rust-sector-io","bytes":SIZE,"sha256":format!("{:x}",hash.finalize()),"sector":g.sector,"alignment":g.alignment,"unaligned_edits":4,"physical_usb_qualified":false}),
    )
}

#[cfg(windows)]
#[path = "../../../src/platform/windows_bootstrap_gate.rs"]
pub mod windows_bootstrap_gate;

#[cfg(windows)]
pub use platform::windows_control;

#[path = "../../../src/media_policy.rs"]
pub mod media_policy;
