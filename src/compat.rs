//! Fail-closed check for nibOS's first-boot data preservation contract.
use crate::image::{CheckedImage, PartitionSpan, gpt_entries};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom};

const SECTOR: u64 = 512;
const MIB: u64 = 1024 * 1024;
const DATA_TYPE: [u8; 16] = [
    0xa2, 0xa0, 0xd0, 0xeb, 0xe5, 0xb9, 0x33, 0x44, 0x87, 0xc0, 0x68, 0xb6, 0xb7, 0x26, 0x99, 0xc7,
];
const SYSTEM_NAMES: [&str; 5] = [
    "falcon",
    "nibos-boot",
    "nibos-root-a",
    "nibos-root-b",
    "nibos-state",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreserveProof {
    pub data_start: u64,
    pub data_end: u64,
    pub edge_sha256: String,
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

fn part_name(entry: &[u8]) -> Result<String> {
    let codes: Vec<_> = entry[56..128]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|value| *value != 0)
        .collect();
    String::from_utf16(&codes).context("invalid GPT partition name")
}

fn exfat_label<R: Read + Seek>(device: &mut R, start: u64, end: u64) -> Result<()> {
    device.seek(SeekFrom::Start(start))?;
    let mut boot = [0_u8; 512];
    device
        .read_exact(&mut boot)
        .context("read data partition boot sector")?;
    ensure!(
        &boot[3..11] == b"EXFAT   " && boot[510..] == [0x55, 0xaa],
        "data partition is not exFAT"
    );
    let sector_size = 1_u64
        .checked_shl(boot[108] as u32)
        .context("invalid exFAT sector size")?;
    let sectors_per_cluster = 1_u64
        .checked_shl(boot[109] as u32)
        .context("invalid exFAT cluster size")?;
    ensure!(
        (512..=4096).contains(&sector_size),
        "unsupported exFAT sector size"
    );
    let cluster_size = sector_size
        .checked_mul(sectors_per_cluster)
        .context("exFAT cluster overflow")?;
    ensure!(
        (4096..=MIB).contains(&cluster_size),
        "unsupported exFAT cluster size"
    );
    let volume_sectors = u64_at(&boot, 72);
    ensure!(
        volume_sectors > 0
            && volume_sectors
                .checked_mul(sector_size)
                .is_some_and(|size| size <= end - start),
        "exFAT volume exceeds data partition"
    );
    let heap_sectors = u32_at(&boot, 88) as u64;
    let cluster_count = u32_at(&boot, 92) as u64;
    let root_cluster = u32_at(&boot, 96) as u64;
    ensure!(
        (2..cluster_count + 2).contains(&root_cluster),
        "invalid exFAT root cluster"
    );
    let root_sectors = (root_cluster - 2)
        .checked_mul(sectors_per_cluster)
        .and_then(|value| value.checked_add(heap_sectors))
        .context("exFAT root sector overflow")?;
    let root_offset = start
        .checked_add(
            root_sectors
                .checked_mul(sector_size)
                .context("exFAT root offset overflow")?,
        )
        .context("exFAT root offset overflow")?;
    ensure!(
        root_offset
            .checked_add(cluster_size)
            .is_some_and(|offset| offset <= end),
        "exFAT root exceeds data partition"
    );
    device.seek(SeekFrom::Start(root_offset))?;
    let mut root = vec![0_u8; cluster_size as usize];
    device
        .read_exact(&mut root)
        .context("read exFAT root directory")?;
    for entry in root.as_chunks::<32>().0 {
        if entry[0] == 0 {
            break;
        }
        if entry[0] != 0x83 {
            continue;
        }
        let length = entry[1] as usize;
        ensure!(length <= 11, "invalid exFAT volume label");
        let codes: Vec<_> = entry[2..2 + length * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        ensure!(
            String::from_utf16(&codes)? == "NIBOS-DATA",
            "data partition has another label"
        );
        return Ok(());
    }
    anyhow::bail!("data partition lacks the NIBOS-DATA volume label")
}

fn edge_hash<R: Read + Seek>(device: &mut R, start: u64, end: u64) -> Result<String> {
    let mut hash = Sha256::new();
    let mut bytes = vec![0_u8; MIB as usize];
    for offset in [start, end - MIB] {
        device.seek(SeekFrom::Start(offset))?;
        device
            .read_exact(&mut bytes)
            .context("read data partition edge")?;
        hash.update(&bytes);
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub fn probe<R: Read + Seek>(
    device: &mut R,
    device_size: u64,
    image: &CheckedImage,
) -> Result<PreserveProof> {
    ensure!(
        device_size >= 15_000_000_000,
        "card is too small for preservation"
    );
    ensure!(
        device_size.is_multiple_of(SECTOR),
        "card capacity is not sector-aligned"
    );
    let mut prefix = vec![0_u8; MIB as usize];
    device.seek(SeekFrom::Start(0))?;
    device
        .read_exact(&mut prefix)
        .context("read existing card GPT")?;
    let entries = gpt_entries(&prefix, device_size / SECTOR - 1)?;
    for (i, expected) in image.system_partitions.iter().enumerate() {
        let entry = &entries[i * 128..(i + 1) * 128];
        ensure!(
            entry[..16].iter().any(|byte| *byte != 0) && part_name(entry)? == SYSTEM_NAMES[i],
            "system partition {} has an unexpected identity",
            i + 1
        );
        let span = PartitionSpan {
            start_lba: u64_at(entry, 32),
            end_lba: u64_at(entry, 40),
        };
        ensure!(
            span == *expected,
            "system partition {} has an incompatible offset or size",
            i + 1
        );
    }
    let data = &entries[5 * 128..6 * 128];
    ensure!(
        data[..16] == DATA_TYPE,
        "data partition has an unexpected type"
    );
    ensure!(
        part_name(data)? == "nibos-data",
        "data partition has an unexpected GPT name"
    );
    let start_lba = u64_at(data, 32);
    let end_lba = u64_at(data, 40);
    ensure!(
        start_lba == image.data_start / SECTOR,
        "data partition starts at an incompatible offset"
    );
    ensure!(
        end_lba >= start_lba + 2 * MIB / SECTOR && end_lba < device_size / SECTOR - 33,
        "invalid data partition end"
    );
    let start = start_lba * SECTOR;
    let end = (end_lba + 1) * SECTOR;
    ensure!(image.raw_bytes < start, "new image overlaps preserved data");
    exfat_label(device, start, end)?;
    Ok(PreserveProof {
        data_start: start,
        data_end: end,
        edge_sha256: edge_hash(device, start, end)?,
    })
}

pub fn verify_preserved<R: Read + Seek>(device: &mut R, proof: &PreserveProof) -> Result<()> {
    exfat_label(device, proof.data_start, proof.data_end)?;
    ensure!(
        edge_hash(device, proof.data_start, proof.data_end)? == proof.edge_sha256,
        "data partition edge changed during reinstall"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::Edition;
    use crate::write::{DataMode, Phase, write_to_mode};
    use std::fs::{File, OpenOptions};
    use std::io::Write;
    use std::process::Command;
    use std::sync::atomic::AtomicBool;
    use xz2::write::XzEncoder;

    const CARD_SIZE: u64 = 16_000_000_000;
    const DATA_START: u64 = 16 * MIB;

    fn table(backup_lba: u64, data: bool) -> Vec<u8> {
        let mut prefix = vec![0_u8; MIB as usize];
        prefix[510..512].copy_from_slice(&[0x55, 0xaa]);
        let spans = [
            (2048_u64, 4095_u64),
            (4096, 8191),
            (8192, 12287),
            (12288, 16383),
            (16384, 18431),
        ];
        let entries = &mut prefix[1024..1024 + 128 * 128];
        for (i, (start, end)) in spans.into_iter().enumerate() {
            let entry = &mut entries[i * 128..(i + 1) * 128];
            entry[0] = 1;
            entry[32..40].copy_from_slice(&start.to_le_bytes());
            entry[40..48].copy_from_slice(&end.to_le_bytes());
            for (j, c) in SYSTEM_NAMES[i].encode_utf16().enumerate() {
                entry[56 + j * 2..58 + j * 2].copy_from_slice(&c.to_le_bytes());
            }
        }
        if data {
            let entry = &mut entries[5 * 128..6 * 128];
            entry[..16].copy_from_slice(&DATA_TYPE);
            entry[32..40].copy_from_slice(&(DATA_START / SECTOR).to_le_bytes());
            entry[40..48].copy_from_slice(&(CARD_SIZE / SECTOR - 34).to_le_bytes());
            for (j, c) in "nibos-data".encode_utf16().enumerate() {
                entry[56 + j * 2..58 + j * 2].copy_from_slice(&c.to_le_bytes());
            }
        }
        let table_crc = crc32fast::hash(entries);
        let header = &mut prefix[512..1024];
        header[..8].copy_from_slice(b"EFI PART");
        header[12..16].copy_from_slice(&92_u32.to_le_bytes());
        header[24..32].copy_from_slice(&1_u64.to_le_bytes());
        header[32..40].copy_from_slice(&backup_lba.to_le_bytes());
        header[72..80].copy_from_slice(&2_u64.to_le_bytes());
        header[80..84].copy_from_slice(&128_u32.to_le_bytes());
        header[84..88].copy_from_slice(&128_u32.to_le_bytes());
        header[88..92].copy_from_slice(&table_crc.to_le_bytes());
        let crc = crc32fast::hash(&header[..92]);
        header[16..20].copy_from_slice(&crc.to_le_bytes());
        prefix
    }

    fn image(dir: &tempfile::TempDir) -> CheckedImage {
        let raw = table(MIB / SECTOR - 1, false);
        let path = dir.path().join("dslot-test-rg-ds-plus.img.xz");
        let mut encoder = XzEncoder::new(File::create(&path).unwrap(), 1);
        encoder.write_all(&raw).unwrap();
        encoder.finish().unwrap();
        CheckedImage {
            path: path.clone(),
            compressed_sha256: format!("{:x}", Sha256::digest(std::fs::read(&path).unwrap())),
            raw_sha256: format!("{:x}", Sha256::digest(&raw)),
            raw_bytes: raw.len() as u64,
            data_start: DATA_START,
            system_partitions: [
                PartitionSpan {
                    start_lba: 2048,
                    end_lba: 4095,
                },
                PartitionSpan {
                    start_lba: 4096,
                    end_lba: 8191,
                },
                PartitionSpan {
                    start_lba: 8192,
                    end_lba: 12287,
                },
                PartitionSpan {
                    start_lba: 12288,
                    end_lba: 16383,
                },
                PartitionSpan {
                    start_lba: 16384,
                    end_lba: 18431,
                },
            ],
            edition: Edition::DSlot,
            version: "test".into(),
        }
    }

    fn card(dir: &tempfile::TempDir, incompatible: bool) -> File {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(dir.path().join("card.img"))
            .unwrap();
        file.set_len(CARD_SIZE).unwrap();
        let mut prefix = table(CARD_SIZE / SECTOR - 1, true);
        if incompatible {
            prefix[1024 + 5 * 128 + 32] ^= 1;
            let crc = crc32fast::hash(&prefix[1024..1024 + 128 * 128]);
            prefix[512 + 88..512 + 92].copy_from_slice(&crc.to_le_bytes());
            prefix[512 + 16..512 + 20].fill(0);
            let crc = crc32fast::hash(&prefix[512..512 + 92]);
            prefix[512 + 16..512 + 20].copy_from_slice(&crc.to_le_bytes());
        }
        file.write_all(&prefix).unwrap();
        file.seek(SeekFrom::Start(DATA_START)).unwrap();
        let mut boot = [0_u8; 512];
        boot[3..11].copy_from_slice(b"EXFAT   ");
        boot[510..].copy_from_slice(&[0x55, 0xaa]);
        boot[72..80].copy_from_slice(&((CARD_SIZE - DATA_START) / SECTOR - 34).to_le_bytes());
        boot[88..92].copy_from_slice(&2048_u32.to_le_bytes());
        boot[92..96].copy_from_slice(&1000_u32.to_le_bytes());
        boot[96..100].copy_from_slice(&2_u32.to_le_bytes());
        boot[108] = 9;
        boot[109] = 3;
        file.write_all(&boot).unwrap();
        file.seek(SeekFrom::Start(DATA_START + MIB)).unwrap();
        let mut label = [0_u8; 32];
        label[0] = 0x83;
        label[1] = 10;
        for (i, c) in "NIBOS-DATA".encode_utf16().enumerate() {
            label[2 + i * 2..4 + i * 2].copy_from_slice(&c.to_le_bytes());
        }
        file.write_all(&label).unwrap();
        file.seek(SeekFrom::Start(CARD_SIZE - 34 * SECTOR - 1))
            .unwrap();
        file.write_all(&[0x5a]).unwrap();
        file
    }

    #[test]
    fn preserves_data_edges_and_rejects_incompatible_card_before_write() {
        let dir = tempfile::tempdir().unwrap();
        let image = image(&dir);
        let mut good = card(&dir, false);
        let mut phases = Vec::new();
        write_to_mode(
            &mut good,
            CARD_SIZE,
            &image,
            DataMode::Preserve,
            &AtomicBool::new(false),
            |p| phases.push(p.phase),
        )
        .unwrap();
        assert_eq!(phases.last(), Some(&Phase::Complete));
        good.seek(SeekFrom::Start(0)).unwrap();
        let mut written_prefix = vec![0; MIB as usize];
        good.read_exact(&mut written_prefix).unwrap();
        let written_entries = gpt_entries(&written_prefix, image.raw_bytes / SECTOR - 1).unwrap();
        assert!(
            written_entries[5 * 128..6 * 128]
                .iter()
                .all(|byte| *byte == 0)
        );
        good.seek(SeekFrom::Start(CARD_SIZE - 34 * SECTOR - 1))
            .unwrap();
        let mut sentinel = [0];
        good.read_exact(&mut sentinel).unwrap();
        assert_eq!(sentinel, [0x5a]);

        let mut bad = card(&dir, true);
        let mut original = vec![0; 4096];
        bad.seek(SeekFrom::Start(0)).unwrap();
        bad.read_exact(&mut original).unwrap();
        assert!(
            write_to_mode(
                &mut bad,
                CARD_SIZE,
                &image,
                DataMode::Preserve,
                &AtomicBool::new(false),
                |_| {}
            )
            .is_err()
        );
        bad.seek(SeekFrom::Start(0)).unwrap();
        let mut after = vec![0; 4096];
        bad.read_exact(&mut after).unwrap();
        assert_eq!(original, after);
    }

    #[test]
    fn reads_label_from_real_exfat_file_when_tool_is_available() {
        if Command::new("mkfs.exfat")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.img");
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        file.set_len(64 * MIB).unwrap();
        let status = Command::new("mkfs.exfat")
            .args(["-n", "NIBOS-DATA"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        exfat_label(&mut file, 0, 64 * MIB).unwrap();
    }
}
