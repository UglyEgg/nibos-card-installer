//! The operation transport and native card factory. The caller supplies only an
//! intent; the retained device is established by fresh OS checks in the helper.
use super::{
    windows_control::Endpoint,
    windows_media::{Choice, Lease},
};
use crate::{
    native_client::Upload,
    native_install::PreparedInstall,
    native_stream::{self, Channel},
};
use anyhow::{Context, Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::sync::{Arc, atomic::AtomicBool};

impl Channel for Endpoint {
    fn send<T: Serialize>(&mut self, message: &T) -> Result<()> {
        Endpoint::send(self, message)
    }
    fn receive<T: DeserializeOwned>(&mut self) -> Result<T> {
        Endpoint::receive(self)
    }
    fn reader(&self, stop: Arc<AtomicBool>) -> Result<Self> {
        self.operation_reader(stop)
    }
    fn await_controller_close(&self) -> Result<()> {
        self.await_controller_close()
    }
}

pub fn serve(nonce: &str, controller_pid: u32, controller_created: u64) -> Result<()> {
    ensure!(
        super::windows_helper_entry::is_elevated()?,
        "native installation requires the elevated helper"
    );
    let channel = Endpoint::connect_operation(nonce, controller_pid, controller_created)?;
    native_stream::serve_all_operations_using(
        channel,
        |choice: &Choice, minimum, large_ack, unmount, cancel| {
            Lease::prepare(choice, minimum, large_ack, unmount, cancel)
        },
        |choice, large_ack, unmount, cancel| {
            crate::native_backup::NativeSource::prepare(choice, large_ack, unmount, cancel)
        },
        |choice, large_ack, unmount, cancel| {
            cancel.check()?;
            Lease::prepare_read_only(choice, choice.capacity, large_ack, unmount, cancel)
        },
        |source, input, cancel, progress| {
            PreparedInstall::receive_using(source, input, cancel, progress, || {
                private_snapshot(source.compressed_bytes)
            })
        },
    )
}

fn private_snapshot(bytes: u64) -> Result<std::fs::File> {
    use std::os::windows::io::BorrowedHandle;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // Do not inherit TEMP/TMP into elevated staging. The same protected helper
    // directory validated by the launcher supplies this anonymous source file.
    let mut installed = super::windows_helper_trust::InstalledHelper::open()?;
    installed.verify_process_image(unsafe { BorrowedHandle::borrow_raw(GetCurrentProcess()) })?;
    let parent = installed
        .checked_path()?
        .parent()
        .context("helper directory is missing")?
        .to_owned();
    ensure!(
        crate::platform::available_space(&parent)?
            >= bytes
                .checked_add(1024 * 1024 * 1024)
                .context("source space overflow")?,
        "insufficient free space for the private source snapshot"
    );
    let file =
        tempfile::tempfile_in(&parent).context("create protected private source snapshot")?;
    installed.revalidate()?;
    Ok(file)
}

/// The isolated helper owns operation dispatch; desktop/bootstrap entry points
/// do not accept a source or target on their command line.
pub fn run() -> std::io::Result<()> {
    use super::windows_helper_entry::{self, Mode};
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match windows_helper_entry::mode(&args)? {
        Mode::Version => {
            windows_helper_entry::version(cfg!(target_feature = "crt-static"));
            Ok(())
        }
        Mode::Install(nonce, pid, created) => {
            windows_helper_entry::require_elevated_build()?;
            serve(&nonce, pid, created).map_err(|e| std::io::Error::other(format!("{e:#}")))
        }
        _ => windows_helper_entry::run(),
    }
}

impl crate::native_client::SelectionIntent for Choice {
    fn capacity(&self) -> u64 {
        self.capacity
    }
}
impl crate::native_client::OperationOwner for super::windows_launcher::Installation {
    type Connection = Endpoint;
    fn channel(&mut self) -> Result<Endpoint> {
        Self::channel(self)
    }
    fn finish(self) -> Result<()> {
        Self::finish(self)
    }
}

/// Runs on an operation worker after the UI's explicit erase confirmation.
/// A helper review is confirmed only when every source field and the held
/// capacity still match that approved intent. No changed review is auto-accepted.
pub fn install(
    image: &crate::image::CheckedImage,
    card: Choice,
    settings: Option<crate::provision::Settings>,
    large_target_acknowledged: bool,
    allow_unmount: bool,
    cancel: Arc<AtomicBool>,
    progress: impl FnMut(&str, u64, u64),
) -> Result<crate::native_transaction::Receipt> {
    super::ensure_unprivileged_gui()?;
    crate::cancel::Check::check(cancel.as_ref())?;
    crate::media_policy::validate_card_capacity(card.capacity)?;
    if let Some(settings) = &settings {
        settings.render()?;
    }
    ensure!(
        card.capacity
            >= image
                .data_start
                .checked_add(1024 * 1024)
                .context("reviewed image capacity overflow")?,
        "card is too small"
    );
    ensure!(
        card.capacity <= crate::media_policy::LARGE_TARGET_BYTES || large_target_acknowledged,
        "large card confirmation is required"
    );
    let upload = Upload::open(image)?;
    let intent = upload.intent(
        image,
        card,
        settings,
        large_target_acknowledged,
        allow_unmount,
    );
    let owner = super::windows_launcher::installation(cancel.as_ref())?;
    transfer(image, intent, cancel, progress, upload, owner)
}

fn transfer(
    image: &crate::image::CheckedImage,
    intent: crate::native_stream::Intent<Choice>,
    cancel: Arc<AtomicBool>,
    progress: impl FnMut(&str, u64, u64),
    upload: Upload,
    owner: super::windows_launcher::Installation,
) -> Result<crate::native_transaction::Receipt> {
    crate::native_client::transfer(image, intent, cancel, progress, upload, owner)
}

/// Desktop-worker backup entry. No archive path crosses the helper boundary;
/// the caller still owns cooperative publication after this stage returns.
pub fn stage_backup(
    card: Choice,
    output: &std::path::Path,
    large_target_acknowledged: bool,
    allow_unmount: bool,
    cancel: &crate::cancel::Token,
    progress: impl FnMut(crate::backup::Progress),
) -> Result<crate::backup::StagedBackup> {
    super::ensure_unprivileged_gui()?;
    cancel.check()?;
    crate::media_policy::validate_card_capacity(card.capacity)?;
    ensure!(
        card.capacity <= crate::media_policy::LARGE_TARGET_BYTES || large_target_acknowledged,
        "large card confirmation is required"
    );
    crate::backup::check_destination(output, card.capacity)?;
    let intent = crate::native_backup_stream::Intent {
        expected_bytes: card.capacity,
        card,
        large_target_acknowledged,
        allow_unmount,
    };
    let owner = super::windows_launcher::installation(cancel)?;
    crate::native_backup_client::stage(intent, output, cancel, progress, owner)
}

/// Staged fresh eject operation. It does not reuse a completed writer owner or
/// promote a disk number to authority; the helper independently admits the card.
pub fn eject(
    card: Choice,
    large_target_acknowledged: bool,
    allow_unmount: bool,
    cancel: &crate::cancel::Token,
) -> Result<()> {
    cancel.check()?;
    super::ensure_unprivileged_gui()?;
    crate::media_policy::validate_card_capacity(card.capacity)?;
    ensure!(
        allow_unmount,
        "explicit non-forced unmount consent is required"
    );
    ensure!(
        card.capacity <= crate::media_policy::LARGE_TARGET_BYTES || large_target_acknowledged,
        "large card confirmation is required"
    );
    let intent = crate::native_eject_stream::Intent {
        card,
        large_target_acknowledged,
        allow_unmount,
    };
    let owner = super::windows_launcher::installation(cancel)?;
    crate::native_eject_client::eject(intent, cancel, owner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        image::{CheckedImage, Edition, PartitionSpan},
        native_transaction::Outcome,
    };
    use sha2::{Digest, Sha256};
    use std::{collections::BTreeSet, path::Path, sync::atomic::Ordering};

    fn entries(path: &Path) -> Result<BTreeSet<std::ffi::OsString>> {
        std::fs::read_dir(path)?
            .map(|entry| Ok(entry?.file_name()))
            .collect()
    }

    /// Deliberately inadmissible source and nonexistent target. No real disk
    /// identifier is accepted by this test, even on the owned runner.
    #[test]
    #[ignore = "requires separately approved temporary helper installation on a disposable Windows runner"]
    fn installed_controller_rejects_source_and_cancels_upload() -> Result<()> {
        ensure!(
            std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
                && std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted"),
            "the installed operation proof requires an owned hosted runner"
        );
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("dslot-ci-invalid-rg-ds-plus.img.xz");
        let bytes = vec![0x5a; 4 * native_stream::SOURCE_CHUNK];
        std::fs::write(&path, &bytes)?;
        // This represents a compromised/stale frontend review. The real elevated
        // helper must independently reject it before it can admit any card.
        let mut image = CheckedImage {
            path,
            compressed_sha256: format!("{:x}", Sha256::digest(&bytes)),
            raw_sha256: "0".repeat(64),
            raw_bytes: 1,
            data_start: 1,
            system_partitions: [PartitionSpan {
                start_lba: 0,
                end_lba: 0,
            }; 5],
            edition: Edition::DSlot,
            version: "ci-invalid".into(),
        };
        let mut installed = super::super::windows_helper_trust::InstalledHelper::open()?;
        let parent = installed
            .checked_path()?
            .parent()
            .context("missing helper directory")?
            .to_owned();
        let before = entries(&parent)?;
        let correct_hash = image.compressed_sha256.clone();
        let early = super::super::windows_launcher::installation_for_test(&AtomicBool::new(true))
            .err()
            .context("pre-cancelled operation unexpectedly launched")?;
        ensure!(
            crate::cancel::is_cancelled(&early),
            "pre-cancelled startup: {early:#}"
        );
        for case in [
            "wrong_digest",
            "invalid_xz",
            "cancel_upload",
            "cancel_validation",
        ] {
            if case == "cancel_validation" {
                use std::io::Read;
                // The owned harness generates this with optimized Python lzma,
                // not the debug build's slow bundled C encoder. Only compressed
                // regular-file bytes (at most 8 MiB) enter this test process.
                let fixture = std::env::var_os("NIBOS_VALIDATION_FIXTURE")
                    .context("the owned harness must prepare its validation fixture")?;
                let input = crate::platform::open_regular(std::path::Path::new(&fixture))?;
                let mut packed = Vec::new();
                input.take(8 * 1024 * 1024 + 1).read_to_end(&mut packed)?;
                ensure!(
                    packed.len() <= 8 * 1024 * 1024,
                    "validation fixture exceeds bound"
                );
                std::fs::write(&image.path, &packed)?;
                image.compressed_sha256 = format!("{:x}", Sha256::digest(&packed));
            } else {
                image.compressed_sha256 = if case == "wrong_digest" {
                    "0".repeat(64)
                } else {
                    correct_hash.clone()
                };
            }
            let card = Choice {
                number: u32::MAX,
                interface_path: "nibos-ci-nonexistent-card".into(),
                unique_id: None,
                serial: None,
                capacity: 32 * 1024 * 1024 * 1024,
                media_counter: 0,
            };
            let cancel = Arc::new(AtomicBool::new(false));
            let upload = Upload::open(&image)?;
            let intent = upload.intent(&image, card, None, false, false);
            let owner = super::super::windows_launcher::installation_for_test(cancel.as_ref())?;
            let contender = super::super::windows_launcher::installation_for_test(cancel.as_ref())
                .err()
                .context("a concurrent operation was admitted")?;
            ensure!(
                contender
                    .to_string()
                    .contains("another native installation"),
                "wrong concurrent-operation rejection: {contender:#}"
            );
            let mut sent = 0;
            let mut saw_validation = false;
            let receipt = transfer(
                &image,
                intent,
                cancel.clone(),
                |phase, done, _| {
                    if phase == "Sending verified image" {
                        sent = done;
                        if case == "cancel_upload" {
                            cancel.store(true, Ordering::SeqCst);
                        }
                    }
                    if case == "cancel_validation" && phase == "checking expanded image" {
                        saw_validation = true;
                        cancel.store(true, Ordering::SeqCst);
                    }
                },
                upload,
                owner,
            )?;
            let expected = if case.starts_with("cancel_") {
                Outcome::Cancelled
            } else {
                Outcome::Failed
            };
            ensure!(
                receipt.outcome == expected,
                "{case}: unexpected receipt {receipt:?}"
            );
            ensure!(
                receipt.cleanup_completed && !receipt.card_may_be_incomplete,
                "{case}: incomplete cleanup {receipt:?}"
            );
            let error = receipt
                .error
                .as_deref()
                .context("missing rejection cause")?;
            let cause = match case {
                "wrong_digest" => "SHA-256 does not match",
                "invalid_xz" => "decompress image",
                _ => "operation cancelled",
            };
            ensure!(
                error.contains(cause),
                "{case}: wrong rejection cause: {error}"
            );
            if case == "cancel_upload" {
                ensure!(
                    sent > 0 && sent < bytes.len() as u64,
                    "cancellation did not interrupt an upload"
                );
            }
            if case == "cancel_validation" {
                ensure!(
                    saw_validation,
                    "expanded-image validation was not observed before cancellation"
                );
            }
            ensure!(
                entries(&parent)? == before,
                "{case}: private source snapshot remained after child exit"
            );
        }
        installed.revalidate()?;
        println!(
            "NIBOS_OPERATION_RESULT={}",
            serde_json::json!({
                "source_rejections": 2, "upload_cancellation": true,
                "validation_cancellation": true,
                "terminal_receipts_and_child_exits_verified": true,
                "private_snapshot_cleanup_verified": true,
            "concurrent_operation_rejected": true,
            "precancelled_startup_rejected": true,
                "successive_sessions": 4, "physical_device_opened": false,
                "standard_user_consent_ui_qualified": false,
                "full_image_installation_qualified": false
            })
        );
        Ok(())
    }
}
