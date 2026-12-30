//! Desktop operation routing. A selected identity is an intent; only the helper
//! may turn it into an admitted media lease. No Linux wire identity conversion.
use crate::{
    backup, cancel, image::CheckedImage, operation, platform, protocol, provision, target, write,
};
use anyhow::{Context, Result, ensure};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

#[derive(Clone)]
pub enum Card {
    Linux(target::Target),
    #[cfg(target_os = "macos")]
    Macos(platform::macos_media::Choice),
    #[cfg(windows)]
    Windows(platform::windows_media::Choice),
}
impl Card {
    pub fn capacity(&self) -> u64 {
        match self {
            Self::Linux(card) => card.size,
            #[cfg(target_os = "macos")]
            Self::Macos(card) => card.capacity,
            #[cfg(windows)]
            Self::Windows(card) => card.capacity,
        }
    }
    pub fn display(&self) -> String {
        match self {
            Self::Linux(card) => card.display(),
            #[cfg(target_os = "macos")]
            Self::Macos(card) => format!(
                "{} — {:.1} GiB — IOMedia {}",
                card.bsd_name,
                card.capacity as f64 / 1024_f64.powi(3),
                card.registry_id
            ),
            #[cfg(windows)]
            Self::Windows(card) => format!(
                "Disk {} — {:.1} GiB — {} — {}",
                card.number,
                card.capacity as f64 / 1024_f64.powi(3),
                card.serial.as_deref().unwrap_or("Serial unavailable"),
                card.interface_path
            ),
        }
    }
    pub fn requires_unmount_consent(&self) -> bool {
        !matches!(self, Self::Linux(_))
    }
    pub fn supports_eject(&self) -> bool {
        match self {
            Self::Linux(_) => cfg!(target_os = "linux"),
            #[cfg(any(target_os = "macos", windows))]
            _ => platform::physical_cards_available(),
        }
    }
    fn ensure_enabled(&self) -> Result<()> {
        ensure!(
            platform::physical_cards_available(),
            "native card actions are not enabled yet"
        );
        Ok(())
    }
    pub fn eject(
        &self,
        large_ack: bool,
        allow_unmount: bool,
        cancel: &cancel::Token,
    ) -> Result<()> {
        cancel.check()?;
        self.ensure_enabled()?;
        match self {
            Self::Linux(card) => {
                let _ = (large_ack, allow_unmount);
                crate::backend::eject(card)
            }
            #[cfg(target_os = "macos")]
            Self::Macos(card) => {
                platform::macos_install::eject(card.clone(), large_ack, allow_unmount, cancel)
            }
            #[cfg(windows)]
            Self::Windows(card) => {
                platform::windows_install::eject(card.clone(), large_ack, allow_unmount, cancel)
            }
        }
    }
    pub fn stage_backup(
        &self,
        output: &Path,
        large_ack: bool,
        allow_unmount: bool,
        cancel: &cancel::Token,
        progress: impl FnMut(backup::Progress),
    ) -> Result<backup::StagedBackup> {
        cancel.check()?;
        self.ensure_enabled()?;
        crate::media_policy::validate_card_capacity(self.capacity())?;
        ensure!(
            !self.requires_unmount_consent() || allow_unmount,
            "explicit non-forced unmount consent is required"
        );
        // The Linux v1 read-only backup request remains unchanged.
        match self {
            Self::Linux(card) => {
                let _ = large_ack;
                operation::run_backup(
                    &mut crate::backend::command(crate::backend::Operation::Backup)?,
                    &serde_json::to_string(&protocol::BackupRequest {
                        target: card.clone(),
                    })?,
                    cancel,
                    |source| backup::stage_cancellable(source, card.size, output, cancel, progress),
                )
            }
            #[cfg(target_os = "macos")]
            Self::Macos(card) => platform::macos_install::stage_backup(
                card.clone(),
                output,
                large_ack,
                allow_unmount,
                cancel,
                progress,
            ),
            #[cfg(windows)]
            Self::Windows(card) => platform::windows_install::stage_backup(
                card.clone(),
                output,
                large_ack,
                allow_unmount,
                cancel,
                progress,
            ),
        }
    }
}

pub struct InventoryEntry {
    pub size: u64,
    pub target: Option<Card>,
    pub unavailable_reason: String,
    label: String,
}
impl InventoryEntry {
    pub fn display(&self) -> String {
        self.label.clone()
    }
}
impl From<target::InventoryEntry> for InventoryEntry {
    fn from(entry: target::InventoryEntry) -> Self {
        Self {
            label: entry.display(),
            size: entry.size,
            target: entry.target.map(Card::Linux),
            unavailable_reason: entry.unavailable_reason,
        }
    }
}
pub fn inventory() -> Result<Vec<InventoryEntry>> {
    // Qualification gates the native producer itself. Disabled previews must
    // not open candidate identity handles or silently turn replayed metadata
    // into selectable intents. Helper admission remains independent and fresh.
    #[cfg(target_os = "macos")]
    if platform::physical_cards_available() {
        return Ok(
            platform::macos_inventory::inventory(&cancel::Token::default())?
                .into_iter()
                .map(Into::into)
                .collect(),
        );
    }
    #[cfg(windows)]
    if platform::physical_cards_available() {
        return Ok(
            platform::windows_media::inventory(&cancel::Token::default())?
                .into_iter()
                .map(Into::into)
                .collect(),
        );
    }
    Ok(crate::backend::inventory()?
        .into_iter()
        .map(Into::into)
        .collect())
}
#[cfg(target_os = "macos")]
impl From<platform::macos_inventory::InventoryEntry> for InventoryEntry {
    fn from(entry: platform::macos_inventory::InventoryEntry) -> Self {
        Self {
            label: entry.display(),
            size: entry.size,
            target: entry.choice.map(Card::Macos),
            unavailable_reason: entry.unavailable_reason,
        }
    }
}
#[cfg(windows)]
impl From<platform::windows_media::InventoryEntry> for InventoryEntry {
    fn from(entry: platform::windows_media::InventoryEntry) -> Self {
        Self {
            label: entry.display(),
            size: entry.size,
            target: entry.choice.map(Card::Windows),
            unavailable_reason: entry.unavailable_reason,
        }
    }
}
pub struct Progress {
    pub phase: String,
    pub done: u64,
    pub total: Option<u64>,
}
pub struct Write {
    target: Card,
    pub provision: Option<provision::Settings>,
    image: CheckedImage,
    sums_path: PathBuf,
    mode: write::DataMode,
    large_ack: bool,
    allow_unmount: bool,
}
impl Write {
    pub fn target(&self) -> &Card {
        &self.target
    }
    pub fn prepare(
        image: &CheckedImage,
        sums_path: &Path,
        target: Card,
        mode: write::DataMode,
        large_ack: bool,
        allow_unmount: bool,
    ) -> Result<Self> {
        crate::media_policy::validate_card_capacity(target.capacity())?;
        ensure!(
            target.capacity()
                >= image
                    .data_start
                    .checked_add(1024 * 1024)
                    .context("image capacity overflow")?,
            "card is too small"
        );
        ensure!(
            target.capacity() <= target::LARGE_TARGET_BYTES || large_ack,
            "large card confirmation is required"
        );
        ensure!(
            !target.requires_unmount_consent() || allow_unmount,
            "explicit non-forced unmount consent is required"
        );
        ensure!(
            !target.requires_unmount_consent() || mode == write::DataMode::Fresh,
            "native installs support fresh installation only"
        );
        Ok(Self {
            target,
            provision: None,
            image: image.clone(),
            sums_path: sums_path.to_owned(),
            mode,
            large_ack,
            allow_unmount,
        })
    }
    fn linux_request(&self, card: &target::Target) -> protocol::WriteRequest {
        protocol::WriteRequest {
            target: card.clone(),
            image_path: self.image.path.clone(),
            sums_path: self.sums_path.clone(),
            compressed_sha256: self.image.compressed_sha256.clone(),
            raw_sha256: self.image.raw_sha256.clone(),
            mode: self.mode,
            provision: self.provision.clone(),
            large_target_ack: self.large_ack,
        }
    }
    pub fn run(&self, cancel: Arc<AtomicBool>, mut progress: impl FnMut(Progress)) -> Result<()> {
        cancel::Check::check(cancel.as_ref())?;
        self.target.ensure_enabled()?;
        ensure!(
            !self.target.requires_unmount_consent() || self.allow_unmount,
            "explicit non-forced unmount consent is required"
        );
        match &self.target {
            Card::Linux(card) => operation::run_writer(
                &mut crate::backend::command(crate::backend::Operation::Write)?,
                &serde_json::to_string(&self.linux_request(card))?,
                cancel,
                |event| {
                    progress(Progress {
                        phase: event.phase,
                        done: event.done,
                        total: Some(event.total),
                    })
                },
            ),
            #[cfg(any(target_os = "macos", windows))]
            _ => {
                let report = |phase: &str, done, total| {
                    progress(Progress {
                        phase: phase.into(),
                        done,
                        total: (total > 0).then_some(total),
                    })
                };
                #[cfg(target_os = "macos")]
                let receipt = match &self.target {
                    Card::Macos(card) => platform::macos_install::install(
                        &self.image,
                        card.clone(),
                        self.provision.clone(),
                        self.large_ack,
                        self.allow_unmount,
                        cancel,
                        report,
                    )?,
                    _ => unreachable!(),
                };
                #[cfg(windows)]
                let receipt = match &self.target {
                    Card::Windows(card) => platform::windows_install::install(
                        &self.image,
                        card.clone(),
                        self.provision.clone(),
                        self.large_ack,
                        self.allow_unmount,
                        cancel,
                        report,
                    )?,
                    _ => unreachable!(),
                };
                match receipt.outcome {
                    crate::native_transaction::Outcome::Complete => {
                        ensure!(
                            receipt.cleanup_completed
                                && !receipt.card_may_be_incomplete
                                && receipt.error.is_none(),
                            "native write completion is contradictory"
                        );
                        Ok(())
                    }
                    crate::native_transaction::Outcome::Cancelled if receipt.cleanup_completed => {
                        Err(cancel::Cancelled.into())
                    }
                    _ => anyhow::bail!(
                        "native write failed: {}",
                        receipt
                            .error
                            .as_deref()
                            .unwrap_or("completion not confirmed")
                    ),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn image() -> CheckedImage {
        CheckedImage {
            path: "/fixture/dslot-test-rg-ds-plus.img.xz".into(),
            compressed_sha256: "a".repeat(64),
            raw_sha256: "b".repeat(64),
            raw_bytes: 4096,
            data_start: 8192,
            system_partitions: [crate::image::PartitionSpan {
                start_lba: 1,
                end_lba: 2,
            }; 5],
            edition: crate::image::Edition::DSlot,
            version: "test".into(),
        }
    }
    fn linux() -> target::Target {
        target::Target {
            stable_path: "/fixture/by-id/card".into(),
            device_path: "/fixture/card".into(),
            major_minor: "0:0".into(),
            diskseq: 7,
            size: 16_000_000_000,
            model: "fixture".into(),
            serial: "fixture".into(),
        }
    }
    #[test]
    fn linux_request_retains_the_v1_contract_and_all_insertion_identity_fields() {
        let card = linux();
        let request = Write::prepare(
            &image(),
            Path::new("/fixture/SHA256SUMS"),
            Card::Linux(card.clone()),
            write::DataMode::Fresh,
            false,
            false,
        )
        .unwrap();
        let wire = serde_json::to_value(request.linux_request(&card)).unwrap();
        let expected = serde_json::json!({
            "image_path":"/fixture/dslot-test-rg-ds-plus.img.xz", "sums_path":"/fixture/SHA256SUMS",
            "compressed_sha256":"a".repeat(64), "raw_sha256":"b".repeat(64),
            "target":{"stable_path":"/fixture/by-id/card","device_path":"/fixture/card","major_minor":"0:0",
                "diskseq":7,"size":16_000_000_000u64,"model":"fixture","serial":"fixture"},
            "mode":"Fresh","provision":null,"large_target_ack":false
        });
        assert_eq!(wire, expected);
        assert_eq!(request.target().display(), card.display());
        assert!(!request.target().requires_unmount_consent());
    }
    #[test]
    fn capacity_overflow_and_large_destination_cannot_bypass_review() {
        let mut too_small = linux();
        too_small.size = 512;
        assert!(
            Write::prepare(
                &image(),
                Path::new("unused"),
                Card::Linux(too_small),
                write::DataMode::Fresh,
                false,
                false
            )
            .is_err()
        );
        let mut oversized = linux();
        oversized.size = target::LARGE_TARGET_BYTES + 512;
        assert!(
            Write::prepare(
                &image(),
                Path::new("unused"),
                Card::Linux(oversized.clone()),
                write::DataMode::Fresh,
                false,
                false
            )
            .is_err()
        );
        assert!(
            Write::prepare(
                &image(),
                Path::new("unused"),
                Card::Linux(oversized),
                write::DataMode::Fresh,
                true,
                false
            )
            .is_ok()
        );
        let mut overflow = image();
        overflow.data_start = u64::MAX;
        assert!(
            Write::prepare(
                &overflow,
                Path::new("unused"),
                Card::Linux(linux()),
                write::DataMode::Fresh,
                false,
                false
            )
            .is_err()
        );
    }
    #[test]
    fn precancelled_desktop_operations_do_not_construct_commands_or_open_inputs() {
        let request = Write::prepare(
            &image(),
            Path::new("unused"),
            Card::Linux(linux()),
            write::DataMode::Fresh,
            false,
            false,
        )
        .unwrap();
        let cancelled = Arc::new(AtomicBool::new(true));
        assert!(cancel::is_cancelled(
            &request
                .run(cancelled, |_| panic!("cancelled write produced progress"))
                .unwrap_err()
        ));
        let token = cancel::Token::default();
        token.request();
        let error = match request.target().stage_backup(
            Path::new("/does/not/exist.img.xz"),
            false,
            false,
            &token,
            |_| panic!("cancelled backup produced progress"),
        ) {
            Err(error) => error,
            Ok(_) => panic!("cancelled backup returned a staging file"),
        };
        assert!(cancel::is_cancelled(&error));
    }
    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn native_identity_is_retained_and_disabled_gate_precedes_any_authority_or_io() {
        assert!(
            !platform::physical_cards_available(),
            "update the qualification control before enabling native operations"
        );
        #[cfg(target_os = "macos")]
        let card = Card::Macos(platform::macos_media::Choice {
            bsd_name: "disk4294967295".into(),
            registry_id: 1,
            capacity: 32_000_000_000,
        });
        #[cfg(windows)]
        let card = Card::Windows(platform::windows_media::Choice {
            number: u32::MAX,
            interface_path: "not an interface".into(),
            unique_id: Some("fixture".into()),
            serial: None,
            capacity: 32_000_000_000,
            media_counter: 9,
        });
        assert!(card.requires_unmount_consent());
        assert!(!card.supports_eject());
        assert!(
            card.eject(false, true, &cancel::Token::default())
                .unwrap_err()
                .to_string()
                .contains("not enabled")
        );
        assert!(
            Write::prepare(
                &image(),
                Path::new("unused"),
                card.clone(),
                write::DataMode::Fresh,
                false,
                false
            )
            .is_err()
        );
        assert!(
            Write::prepare(
                &image(),
                Path::new("unused"),
                card.clone(),
                write::DataMode::Preserve,
                false,
                true
            )
            .is_err()
        );
        let request = Write::prepare(
            &image(),
            Path::new("unused"),
            card,
            write::DataMode::Fresh,
            false,
            true,
        )
        .unwrap();
        let error = request
            .run(Arc::new(AtomicBool::new(false)), |_| {
                panic!("disabled operation produced progress")
            })
            .unwrap_err();
        assert!(error.to_string().contains("not enabled"));
    }
}
