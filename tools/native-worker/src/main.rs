//! CI-only worker. Receives one already-opened scratch-device capability on stdin.
//! Not an installer helper or packaged application. Explicit CI helper-startup mode
//! exercises only a fixed installed no-op helper; ordinary checks never invoke it.
#[cfg(windows)]
#[path = "../../../src/cancel.rs"]
pub mod cancel;
#[cfg(target_os = "macos")]
#[path = "../../../src/platform/macos_claim.rs"]
pub mod macos_claim;
#[path = "../../../src/platform/native_io.rs"]
pub mod native_io;
#[cfg(windows)]
pub mod platform;
#[path = "../../../src/platform/sector_io.rs"]
pub mod sector_io;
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
            serde_json::json!({"kind":"ci-only-opened-capability-worker","platform":std::env::consts::OS,"production_helper":false})
        );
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
        || args[0] != "--owned-stdin-capability"
        || std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true")
        || std::env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted")
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "CI-only worker requires an owned stdin capability on a disposable hosted runner",
        )
        .into());
    }
    #[cfg(unix)]
    let file = {
        use std::os::fd::AsFd;
        File::from(io::stdin().as_fd().try_clone_to_owned()?)
    };
    #[cfg(windows)]
    let file = {
        use std::os::windows::io::AsHandle;
        File::from(io::stdin().as_handle().try_clone_to_owned()?)
    };
    let mut device = native_io::NativeFile::from_opened(file, SIZE)?;
    if device.capacity() != SIZE {
        return Err(io::Error::other("unexpected scratch-device capacity").into());
    }
    let result = exercise(&mut device);
    match result {
        Ok(observation) => println!("{}", observation),
        Err(primary) => {
            if let Err(cleanup) = device.synchronize_incomplete() {
                return Err(io::Error::other(format!(
                    "{primary}; incomplete-device synchronization also failed: {cleanup}"
                ))
                .into());
            }
            return Err(primary.into());
        }
    }
    Ok(())
}
fn exercise(
    device: &mut sector_io::SectorIo<native_io::NativeFile>,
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
    let g = device.geometry();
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
