//! Shared native installation preparation. No device discovery, path opener or elevation.
use crate::{cancel, image, provision, write};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Seek, Write},
    sync::atomic::AtomicBool,
};

/// Read-only review information. No path or handle can be promoted to device authority.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageReview {
    pub edition: String,
    pub version: String,
    pub compressed_sha256: String,
    pub raw_sha256: String,
    pub raw_bytes: u64,
    pub minimum_capacity: u64,
}

/// Holds an independently checked anonymous source snapshot. Cannot be cloned,
/// deserialized, reopened by the sender or constructed from a reviewed JSON object.
pub struct PreparedInstall {
    image: image::CheckedImage,
    source: image::PreparedSource,
}
impl PreparedInstall {
    /// `input` is an authenticated, length-bounded image stream provided by the
    /// transport. Reading its final byte does not consume the following message.
    pub fn receive(
        name: &str,
        compressed_sha256: &str,
        compressed_bytes: u64,
        input: impl Read,
        cancel: &impl cancel::Check,
        progress: impl FnMut(image::InspectionProgress),
    ) -> Result<Self> {
        let (image, source) = image::PreparedSource::receive(
            name,
            compressed_sha256,
            compressed_bytes,
            input,
            cancel,
            progress,
        )?;
        Ok(Self { image, source })
    }
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn receive_using(
        source: &crate::native_stream::Source,
        input: impl Read,
        cancel: &impl cancel::Check,
        progress: impl FnMut(image::InspectionProgress),
        create_snapshot: impl FnOnce() -> Result<std::fs::File>,
    ) -> Result<Self> {
        let (image, source) = image::PreparedSource::receive_using(
            &source.name,
            &source.compressed_sha256,
            source.compressed_bytes,
            input,
            cancel,
            progress,
            create_snapshot,
        )?;
        Ok(Self { image, source })
    }
    pub fn review(&self) -> ImageReview {
        ImageReview {
            edition: self.image.edition.label().into(),
            version: self.image.version.clone(),
            compressed_sha256: self.image.compressed_sha256.clone(),
            raw_sha256: self.image.raw_sha256.clone(),
            raw_bytes: self.image.raw_bytes,
            minimum_capacity: self.image.data_start + 1024 * 1024,
        }
    }
    /// The caller must already own and revalidate a native device claim. This
    /// does not admit, open or select a target; those belong to the OS adapter.
    pub fn write_to<D: Read + Write + Seek>(
        self,
        device: &mut D,
        capacity: u64,
        setup: Option<&provision::Settings>,
        cancel: &AtomicBool,
        progress: impl FnMut(write::Progress),
        flush: impl FnMut(&mut D) -> Result<()>,
    ) -> Result<()> {
        ensure!(
            capacity >= self.review().minimum_capacity,
            "card is too small"
        );
        let text = setup.map(provision::Settings::render).transpose()?;
        write::write_prepared(
            device,
            capacity,
            write::PreparedImage {
                image: &self.image,
                source: self.source,
            },
            write::WriteOptions {
                data_mode: write::DataMode::Fresh,
                provision_text: text.as_deref(),
            },
            cancel,
            progress,
            flush,
        )
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{
        fs::File,
        io::{self, Cursor},
    };
    use xz2::write::XzEncoder;
    struct Unread;
    impl Read for Unread {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("invalid intent consumed source bytes")
        }
    }
    #[test]
    fn invalid_or_cancelled_intents_never_consume_the_source() {
        let hash = "a".repeat(64);
        for (name, digest, length) in [
            ("../dslot-test-rg-ds-plus.img.xz", hash.as_str(), 1),
            ("C:\\dslot-test-rg-ds-plus.img.xz", hash.as_str(), 1),
            ("other.img.xz", hash.as_str(), 1),
            ("dslot-test-rg-ds-plus.img.xz", "invalid", 1),
            ("dslot-test-rg-ds-plus.img.xz", hash.as_str(), 0),
            (
                "dslot-test-rg-ds-plus.img.xz",
                hash.as_str(),
                32 * 1024 * 1024 * 1024 + 1,
            ),
        ] {
            assert!(
                PreparedInstall::receive(
                    name,
                    digest,
                    length,
                    Unread,
                    &cancel::Token::default(),
                    |_| {}
                )
                .is_err()
            );
        }
        let token = cancel::Token::default();
        token.request();
        assert!(
            PreparedInstall::receive(
                "dslot-test-rg-ds-plus.img.xz",
                &hash,
                1,
                Unread,
                &token,
                |_| {}
            )
            .is_err()
        );
    }
    #[test]
    fn truncated_bad_digest_and_non_board_images_never_produce_a_prepared_install() {
        let mut encoded = XzEncoder::new(Vec::new(), 1);
        encoded.write_all(&[0_u8; 4096]).unwrap();
        let data = encoded.finish().unwrap();
        let digest = format!("{:x}", Sha256::digest(&data));
        for (bytes, hash, length) in [
            (data.as_slice(), digest.as_str(), data.len() as u64 + 1),
            (
                data.as_slice(),
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                data.len() as u64,
            ),
            (data.as_slice(), digest.as_str(), data.len() as u64),
        ] {
            assert!(
                PreparedInstall::receive(
                    "dslot-test-rg-ds-plus.img.xz",
                    hash,
                    length,
                    bytes,
                    &cancel::Token::default(),
                    |_| {}
                )
                .is_err()
            );
        }
    }
    pub(crate) fn source() -> (tempfile::TempDir, PreparedInstall, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dslot-test-rg-ds-plus.img.xz");
        let raw = vec![0x5a; 4096];
        let mut encoded = XzEncoder::new(File::create(&path).unwrap(), 1);
        encoded.write_all(&raw).unwrap();
        encoded.finish().unwrap();
        let image = image::CheckedImage {
            path,
            compressed_sha256: format!(
                "{:x}",
                Sha256::digest(
                    std::fs::read(dir.path().join("dslot-test-rg-ds-plus.img.xz")).unwrap()
                )
            ),
            raw_sha256: format!("{:x}", Sha256::digest(&raw)),
            raw_bytes: raw.len() as u64,
            data_start: 8192,
            system_partitions: [image::PartitionSpan {
                start_lba: 1,
                end_lba: 2,
            }; 5],
            edition: image::Edition::DSlot,
            version: "test".into(),
        };
        let source = image::PreparedSource::new(&image, &AtomicBool::new(false)).unwrap();
        // This private unit fixture models writer composition, not RG DS+ admission.
        // Production receive rejects this miniature non-board image above.
        (dir, PreparedInstall { image, source }, raw)
    }
    #[test]
    fn installation_uses_the_retained_source_and_requires_successful_flush() {
        let (dir, prepared, raw) = source();
        std::fs::write(dir.path().join("dslot-test-rg-ds-plus.img.xz"), b"replaced").unwrap();
        let mut device = Cursor::new(vec![0x33; 3 * 1024 * 1024]);
        let mut complete = false;
        prepared
            .write_to(
                &mut device,
                3 * 1024 * 1024,
                None,
                &AtomicBool::new(false),
                |p| complete |= p.phase == write::Phase::Complete,
                |_| Ok(()),
            )
            .unwrap();
        assert!(complete);
        assert_eq!(&device.get_ref()[..raw.len()], raw.as_slice());
        let (_dir, prepared, _raw) = source();
        let mut device = Cursor::new(vec![0x33; 3 * 1024 * 1024]);
        let mut complete = false;
        assert!(
            prepared
                .write_to(
                    &mut device,
                    3 * 1024 * 1024,
                    None,
                    &AtomicBool::new(false),
                    |p| { complete |= p.phase == write::Phase::Complete },
                    |_| anyhow::bail!("injected flush failure")
                )
                .is_err()
        );
        assert!(!complete);
    }
}
