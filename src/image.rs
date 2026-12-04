use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use xz2::read::XzDecoder;

const SECTOR: u64 = 512;
const PREFIX: usize = 1024 * 1024;
const MAX_IMAGE: u64 = 32 * 1024 * 1024 * 1024;
const EXPECTED_LABELS: [&str; 5] = [
    "falcon",
    "nibos-boot",
    "nibos-root-a",
    "nibos-root-b",
    "nibos-state",
];
const EXPECTED_SIZES: [u64; 5] = [64, 128, 3072, 3072, 512]; // MiB

#[derive(Clone, Debug)]
pub struct CheckedImage {
    pub path: PathBuf,
    pub compressed_sha256: String,
    pub raw_sha256: String,
    pub raw_bytes: u64,
    pub data_start: u64,
    pub system_partitions: [PartitionSpan; 5],
    pub edition: Edition,
    pub version: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartitionSpan {
    pub start_lba: u64,
    pub end_lba: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edition {
    DSlot,
    Plain,
}

impl Edition {
    pub fn label(self) -> &'static str {
        match self {
            Self::DSlot => "nibOS + DSlot",
            Self::Plain => "plain nibOS",
        }
    }
}

pub fn filename_identity(path: &Path) -> Result<(Edition, String)> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .context("image filename is not UTF-8")?;
    let (edition, rest) = if let Some(s) = name.strip_prefix("dslot-") {
        (Edition::DSlot, s)
    } else if let Some(s) = name.strip_prefix("nibos-") {
        (Edition::Plain, s)
    } else {
        bail!("image filename must start with dslot- or nibos-")
    };
    let version = rest
        .strip_suffix("-rg-ds-plus.img.xz")
        .context("image must be a current RG DS+ .img.xz release asset")?;
    ensure!(
        !version.is_empty()
            && version
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
        "invalid version in image filename"
    );
    Ok((edition, version.to_owned()))
}

pub fn checksum_for(path: &Path, sums: &Path) -> Result<String> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .context("image filename is not UTF-8")?;
    let contents = std::fs::read_to_string(sums).context("read SHA256SUMS")?;
    let mut match_hash = None;
    for line in contents.lines() {
        let Some((digest, filename)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let filename = filename.trim_start().trim_start_matches('*');
        if filename != name {
            continue;
        }
        ensure!(match_hash.is_none(), "duplicate checksum entry for {name}");
        ensure!(is_hash(digest), "invalid checksum for {name}");
        match_hash = Some(digest.to_ascii_lowercase());
    }
    match_hash.with_context(|| format!("SHA256SUMS has no entry for {name}"))
}

pub fn is_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit())
}

pub fn inspect(path: &Path, expected_compressed_hash: &str) -> Result<CheckedImage> {
    inspect_with_progress(path, expected_compressed_hash, |_| {})
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectionProgress {
    Compressed { checked: u64, total: u64 },
    Expanded { checked: u64 },
    Layout,
}

pub fn inspect_with_progress(
    path: &Path,
    expected_compressed_hash: &str,
    progress: impl FnMut(InspectionProgress),
) -> Result<CheckedImage> {
    inspect_cancellable(
        path,
        expected_compressed_hash,
        &crate::cancel::Token::default(),
        progress,
    )
}

pub fn inspect_cancellable(
    path: &Path,
    expected_compressed_hash: &str,
    cancel: &crate::cancel::Token,
    mut progress: impl FnMut(InspectionProgress),
) -> Result<CheckedImage> {
    cancel.check()?;
    ensure!(
        is_hash(expected_compressed_hash),
        "expected SHA-256 is invalid"
    );
    let (edition, version) = filename_identity(path)?;
    let canonical = path.canonicalize().context("image does not exist")?;
    ensure!(canonical.is_file(), "image is not a regular file");
    let mut compressed = File::open(&canonical).context("open image")?;
    let total = compressed.metadata()?.len();
    let mut compressed_hash = Sha256::new();
    let mut buffer = [0_u8; 1024 * 1024];
    let mut checked = 0;
    let mut reported = Instant::now();
    progress(InspectionProgress::Compressed { checked, total });
    loop {
        cancel.check()?;
        let count = compressed
            .read(&mut buffer)
            .context("hash compressed image")?;
        if count == 0 {
            break;
        }
        compressed_hash.update(&buffer[..count]);
        checked += count as u64;
        if reported.elapsed() >= Duration::from_millis(100) {
            progress(InspectionProgress::Compressed { checked, total });
            reported = Instant::now();
        }
    }
    progress(InspectionProgress::Compressed { checked, total });
    cancel.check()?;
    let actual_compressed = format!("{:x}", compressed_hash.finalize());
    ensure!(
        actual_compressed.eq_ignore_ascii_case(expected_compressed_hash),
        "image SHA-256 does not match SHA256SUMS"
    );

    compressed.seek(SeekFrom::Start(0))?;
    let mut decoder = XzDecoder::new(compressed);
    let mut raw_hash = Sha256::new();
    let mut prefix = Vec::with_capacity(PREFIX);
    let mut raw_bytes = 0_u64;
    reported = Instant::now();
    progress(InspectionProgress::Expanded { checked: 0 });
    loop {
        cancel.check()?;
        let n = decoder.read(&mut buffer).context("decompress image")?;
        if n == 0 {
            break;
        }
        raw_bytes = raw_bytes
            .checked_add(n as u64)
            .context("image size overflow")?;
        ensure!(raw_bytes <= MAX_IMAGE, "expanded image is too large");
        raw_hash.update(&buffer[..n]);
        if reported.elapsed() >= Duration::from_millis(100) {
            progress(InspectionProgress::Expanded { checked: raw_bytes });
            reported = Instant::now();
        }
        if prefix.len() < PREFIX {
            let take = n.min(PREFIX - prefix.len());
            prefix.extend_from_slice(&buffer[..take]);
        }
    }
    progress(InspectionProgress::Expanded { checked: raw_bytes });
    ensure!(
        raw_bytes.is_multiple_of(SECTOR),
        "image length is not sector aligned"
    );
    progress(InspectionProgress::Layout);
    cancel.check()?;
    let (data_start, system_partitions) = parse_gpt_layout(&prefix, raw_bytes)?;
    cancel.check()?;
    Ok(CheckedImage {
        path: canonical,
        compressed_sha256: actual_compressed,
        raw_sha256: format!("{:x}", raw_hash.finalize()),
        raw_bytes,
        data_start,
        system_partitions,
        edition,
        version,
    })
}

fn le_u32(bytes: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        bytes
            .get(offset..offset + 4)
            .context("short GPT")?
            .try_into()?,
    ))
}

fn le_u64(bytes: &[u8], offset: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(
        bytes
            .get(offset..offset + 8)
            .context("short GPT")?
            .try_into()?,
    ))
}

pub(crate) fn gpt_entries(prefix: &[u8], backup_lba: u64) -> Result<&[u8]> {
    ensure!(prefix.len() >= 34 * SECTOR as usize, "short GPT prefix");
    ensure!(
        prefix.get(510..512) == Some(&[0x55, 0xaa][..]),
        "missing MBR signature"
    );
    let header = &prefix[SECTOR as usize..2 * SECTOR as usize];
    ensure!(&header[..8] == b"EFI PART", "missing GPT header");
    let header_size = le_u32(header, 12)? as usize;
    ensure!((92..=512).contains(&header_size), "invalid GPT header size");
    let mut header_copy = header[..header_size].to_vec();
    header_copy[16..20].fill(0);
    ensure!(
        crc32fast::hash(&header_copy) == le_u32(header, 16)?,
        "GPT header checksum mismatch"
    );
    ensure!(le_u64(header, 24)? == 1, "GPT is not at sector 1");
    ensure!(
        le_u64(header, 32)? == backup_lba,
        "GPT backup is not at expected end"
    );
    let entry_lba = le_u64(header, 72)?;
    let entry_count = le_u32(header, 80)? as usize;
    let entry_size = le_u32(header, 84)? as usize;
    ensure!(
        entry_size == 128 && entry_count >= 6,
        "unsupported GPT entry table"
    );
    let table_start: usize = entry_lba
        .checked_mul(SECTOR)
        .and_then(|offset| offset.try_into().ok())
        .context("GPT entry offset overflow")?;
    let table_len = entry_count
        .checked_mul(entry_size)
        .context("GPT table too large")?;
    let table = prefix
        .get(
            table_start
                ..table_start
                    .checked_add(table_len)
                    .context("GPT table offset overflow")?,
        )
        .context("GPT entries exceed image prefix")?;
    ensure!(
        crc32fast::hash(table) == le_u32(header, 88)?,
        "GPT entry checksum mismatch"
    );
    Ok(table)
}

pub fn parse_gpt(prefix: &[u8], raw_bytes: u64) -> Result<u64> {
    Ok(parse_gpt_layout(prefix, raw_bytes)?.0)
}

fn parse_gpt_layout(prefix: &[u8], raw_bytes: u64) -> Result<(u64, [PartitionSpan; 5])> {
    ensure!(raw_bytes >= 8 * 1024 * 1024, "image is too short");
    ensure!(raw_bytes <= MAX_IMAGE, "image is too large");
    let table = gpt_entries(prefix, raw_bytes / SECTOR - 1)?;
    let mut last_end = 0_u64;
    let mut spans = [PartitionSpan {
        start_lba: 0,
        end_lba: 0,
    }; 5];
    for (i, expected) in EXPECTED_LABELS.iter().enumerate() {
        let entry = &table[i * 128..(i + 1) * 128];
        ensure!(
            entry[..16].iter().any(|x| *x != 0),
            "partition {} is missing",
            i + 1
        );
        let start = le_u64(entry, 32)?;
        let end = le_u64(entry, 40)?;
        ensure!(
            start > last_end && end >= start,
            "partition layout overlaps"
        );
        ensure!(
            end < raw_bytes / SECTOR - 34,
            "partition extends into backup GPT"
        );
        let name = entry[56..128]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .take_while(|c| *c != 0)
            .collect::<Vec<_>>();
        ensure!(
            String::from_utf16(&name)? == *expected,
            "unexpected partition {}",
            i + 1
        );
        ensure!(
            (end - start + 1).checked_mul(SECTOR) == Some(EXPECTED_SIZES[i] * 1024 * 1024),
            "unexpected partition {} size",
            i + 1
        );
        spans[i] = PartitionSpan {
            start_lba: start,
            end_lba: end,
        };
        last_end = end;
    }
    ensure!(
        table[5 * 128..6 * 128].iter().all(|x| *x == 0),
        "image already has a data partition"
    );
    let data_lba = (last_end + 1 + 16_384).div_ceil(2_048) * 2_048;
    let data_start = data_lba * SECTOR;
    ensure!(
        raw_bytes < data_start,
        "image overlaps future data partition"
    );
    Ok((data_start, spans))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beta2_layout_prefix() -> (Vec<u8>, u64) {
        let raw_bytes = 7_265_583_104;
        let mut prefix = vec![0_u8; PREFIX];
        prefix[510..512].copy_from_slice(&[0x55, 0xaa]);
        let positions = [
            (163_840_u64, 294_911_u64),
            (294_912, 557_055),
            (557_056, 6_848_511),
            (6_848_512, 13_139_967),
            (13_139_968, 14_188_543),
        ];
        let table = &mut prefix[1024..1024 + 128 * 128];
        for (i, (start, end)) in positions.into_iter().enumerate() {
            let entry = &mut table[i * 128..(i + 1) * 128];
            entry[0] = 1;
            entry[32..40].copy_from_slice(&start.to_le_bytes());
            entry[40..48].copy_from_slice(&end.to_le_bytes());
            for (j, code) in EXPECTED_LABELS[i].encode_utf16().enumerate() {
                entry[56 + j * 2..58 + j * 2].copy_from_slice(&code.to_le_bytes());
            }
        }
        let table_crc = crc32fast::hash(table);
        let header = &mut prefix[512..1024];
        header[..8].copy_from_slice(b"EFI PART");
        header[12..16].copy_from_slice(&92_u32.to_le_bytes());
        header[24..32].copy_from_slice(&1_u64.to_le_bytes());
        header[32..40].copy_from_slice(&(raw_bytes / SECTOR - 1).to_le_bytes());
        header[72..80].copy_from_slice(&2_u64.to_le_bytes());
        header[80..84].copy_from_slice(&128_u32.to_le_bytes());
        header[84..88].copy_from_slice(&128_u32.to_le_bytes());
        header[88..92].copy_from_slice(&table_crc.to_le_bytes());
        let crc = crc32fast::hash(&header[..92]);
        header[16..20].copy_from_slice(&crc.to_le_bytes());
        (prefix, raw_bytes)
    }

    #[test]
    fn recognizes_beta2_partition_layout_and_rejects_bad_header() {
        let (mut prefix, raw_bytes) = beta2_layout_prefix();
        assert!(parse_gpt(&prefix, raw_bytes).unwrap() > raw_bytes);
        prefix[512 + 16] ^= 1;
        assert!(parse_gpt(&prefix, raw_bytes).is_err());
    }

    #[test]
    fn distinguishes_edition_and_board() {
        assert_eq!(
            filename_identity(Path::new("dslot-1.0.0-beta2-rg-ds-plus.img.xz")).unwrap(),
            (Edition::DSlot, "1.0.0-beta2".to_string())
        );
        assert!(filename_identity(Path::new("dslot-other-board.img.xz")).is_err());
    }

    #[test]
    fn checksum_requires_exact_single_filename() {
        let dir = tempfile::tempdir().unwrap();
        let sums = dir.path().join("SHA256SUMS");
        let name = "nibos-1-rg-ds-plus.img.xz";
        std::fs::write(&sums, format!("{}  {name}\n", "a".repeat(64))).unwrap();
        assert_eq!(
            checksum_for(Path::new(name), &sums).unwrap(),
            "a".repeat(64)
        );
        std::fs::write(
            &sums,
            format!("{}  {name}\n{}  {name}\n", "a".repeat(64), "b".repeat(64)),
        )
        .unwrap();
        assert!(checksum_for(Path::new(name), &sums).is_err());
    }

    #[test]
    fn progress_preserves_checksum_decompression_and_layout_rejection() {
        use std::io::Write;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("dslot-1.0.0-beta3-rg-ds-plus.img.xz");
        let raw = vec![0x5a_u8; 2 * 1024 * 1024]; // Deliberately has no valid GPT.
        let mut encoder = xz2::write::XzEncoder::new(Vec::new(), 1);
        encoder.write_all(&raw).unwrap();
        let compressed = encoder.finish().unwrap();
        std::fs::write(&path, &compressed).unwrap();
        let mut events = Vec::new();
        assert!(inspect_with_progress(&path, &"0".repeat(64), |e| events.push(e)).is_err());
        assert!(
            events
                .iter()
                .all(|e| matches!(e, InspectionProgress::Compressed { .. }))
        );
        events.clear();
        let expected = format!("{:x}", Sha256::digest(&compressed));
        assert!(inspect_with_progress(&path, &expected, |e| events.push(e)).is_err());
        assert!(events.contains(&InspectionProgress::Compressed {
            checked: compressed.len() as u64,
            total: compressed.len() as u64
        }));
        assert!(events.contains(&InspectionProgress::Expanded {
            checked: raw.len() as u64
        }));
        assert_eq!(events.last(), Some(&InspectionProgress::Layout));
        let truncated = &compressed[..compressed.len() / 2];
        std::fs::write(&path, truncated).unwrap();
        events.clear();
        let expected = format!("{:x}", Sha256::digest(truncated));
        assert!(inspect_with_progress(&path, &expected, |e| events.push(e)).is_err());
        assert!(!events.contains(&InspectionProgress::Layout));
    }
    #[test]
    fn inspection_cancelled_in_each_phase_never_returns_a_checked_image() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dslot-1.0.0-beta3-rg-ds-plus.img.xz");
        let mut encoder = xz2::write::XzEncoder::new(Vec::new(), 1);
        encoder.write_all(&vec![0; 4096]).unwrap();
        let compressed = encoder.finish().unwrap();
        std::fs::write(&path, &compressed).unwrap();
        let hash = format!("{:x}", Sha256::digest(&compressed));
        for phase in 0..3 {
            let token = crate::cancel::Token::default();
            let signal = token.clone();
            let result = inspect_cancellable(&path, &hash, &token, |event| {
                if matches!(
                    (phase, event),
                    (0, InspectionProgress::Compressed { .. })
                        | (1, InspectionProgress::Expanded { .. })
                        | (2, InspectionProgress::Layout)
                ) {
                    signal.request();
                }
            });
            assert!(crate::cancel::is_cancelled(&result.unwrap_err()));
            assert_eq!(std::fs::read(&path).unwrap(), compressed);
        }
    }
}
