//! GUI-free card helper and bounded stdin protocol shared by development and host builds.
use crate::{
    image::{CheckedImage, checksum_for_cancellable},
    operation, provision, target, write,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufReader, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone, Serialize, Deserialize)]
pub struct WriteRequest {
    pub image_path: PathBuf,
    pub sums_path: PathBuf,
    pub compressed_sha256: String,
    pub raw_sha256: String,
    pub target: target::Target,
    pub mode: write::DataMode,
    #[serde(default)]
    pub provision: Option<provision::Settings>,
    #[serde(default)]
    pub large_target_ack: bool,
}

#[derive(Serialize, Deserialize)]
pub struct BackupRequest {
    pub target: target::Target,
}

fn checked_request(
    request: &str,
    cancel: &AtomicBool,
    progress: impl FnMut(crate::image::InspectionProgress),
) -> Result<(WriteRequest, CheckedImage, target::Target)> {
    let request: WriteRequest = serde_json::from_str(request).context("invalid write request")?;
    ensure!(
        request.mode == write::DataMode::Fresh,
        "v1 supports fresh installs only; data-preserving reinstall is not available"
    );
    ensure!(
        request.target.size <= target::LARGE_TARGET_BYTES || request.large_target_ack,
        "a target larger than 64 GiB requires additional confirmation"
    );
    let expected = checksum_for_cancellable(&request.image_path, &request.sums_path, cancel)?;
    let image =
        crate::image::inspect_cancellable(&request.image_path, &expected, cancel, progress)?;
    ensure!(
        image.compressed_sha256 == request.compressed_sha256,
        "image checksum changed after review"
    );
    ensure!(
        image.raw_sha256 == request.raw_sha256,
        "expanded image changed after review"
    );
    let actual = target::revalidate(&request.target)?;
    ensure!(
        actual.identity_matches(&request.target),
        "card changed after review"
    );
    Ok((request, image, actual))
}

pub fn write_request(request: &str, cancel: &AtomicBool) -> Result<()> {
    let stdout = std::io::stdout();
    let mut output = crate::cancel::Writer::new(stdout.lock(), cancel)?;
    let (request, image, actual) = checked_request(request, cancel, |event| {
        use crate::image::InspectionProgress::*;
        let (phase, done, total) = match event {
            Compressed { checked, total } => ("checking compressed image", checked, total.max(1)),
            Expanded { checked } => ("checking expanded image", checked, checked.max(1)),
            Layout => ("checking image layout", 0, 1),
        };
        let event = serde_json::json!({"phase":phase,"done":done,"total":total});
        if writeln!(output, "{event}").is_err() {
            cancel.store(true, Ordering::Relaxed);
        }
    })?;
    let provision_text = request.provision.as_ref().map(|p| p.render()).transpose()?;
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "write cancelled before opening card"
    );
    write::write_block(
        &actual,
        &image,
        request.mode,
        provision_text.as_deref(),
        cancel,
        |progress| {
            let event = serde_json::json!({"phase": progress.phase.as_str(), "done": progress.done, "total": progress.total});
            if writeln!(output, "{event}").is_err() {
                cancel.store(true, Ordering::Relaxed);
            }
        },
    )?;
    Ok(())
}

pub fn backup_request(request: &str, cancel: &AtomicBool) -> Result<()> {
    let request: BackupRequest = serde_json::from_str(request).context("invalid backup request")?;
    let stdout = std::io::stdout();
    let output = crate::cancel::Writer::new(stdout.lock(), cancel)?;
    write::stream_backup_block_cancellable(&request.target, output, cancel)
}

pub const PROTOCOL_VERSION: &str = "1";
pub fn run_stdin(write: bool) -> Result<()> {
    let mut input = BufReader::new(std::io::stdin());
    let (request, controlled) = operation::read_request(&mut input)?;
    let cancel = Arc::new(AtomicBool::new(false));
    if controlled {
        let flag = cancel.clone();
        std::thread::spawn(move || operation::watch_controller(input, &flag));
    }
    if write {
        write_request(&request, &cancel)
    } else {
        backup_request(&request, &cancel)
    }
}
