//! Optional first-boot settings for the downloadable nibOS image.
//! The rules mirror the Wi-Fi and SSH subset of nibOS's provision parser.

use crate::image::CheckedImage;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::io::{Read, Seek, SeekFrom, Write};

const SECTOR: u64 = 512;
const NAME: &str = "provision.toml";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    pub wifi: Option<Wifi>,
    pub ssh_public_key: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Wifi {
    pub ssid: String,
    pub password: Option<String>,
}

#[derive(Serialize)]
struct Document<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    wifi: Option<&'a Wifi>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ssh: Option<Ssh<'a>>,
}

#[derive(Serialize)]
struct Ssh<'a> {
    authorized_keys: [&'a str; 1],
}

fn valid_text(value: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&value.len())
        && !value.chars().any(|c| c == '\n' || c == '\r' || c == '\0')
}

fn valid_key(key: &str) -> bool {
    const TYPES: &[&str] = &[
        "ssh-ed25519",
        "ssh-rsa",
        "ecdsa-sha2-nistp256",
        "ecdsa-sha2-nistp384",
        "ecdsa-sha2-nistp521",
        "sk-ssh-ed25519@openssh.com",
        "sk-ecdsa-sha2-nistp256@openssh.com",
    ];
    let mut words = key.split_whitespace();
    let (Some(kind), Some(encoded)) = (words.next(), words.next()) else {
        return false;
    };
    TYPES.contains(&kind)
        && encoded.len() >= 16
        && encoded
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+/=".contains(&byte))
}

impl Settings {
    pub fn from_form(ssid: &str, password: &str, public_key: &str) -> Result<Option<Self>> {
        ensure!(
            !ssid.is_empty() || password.is_empty(),
            "enter a Wi-Fi name when supplying its password"
        );
        let wifi = (!ssid.is_empty()).then(|| Wifi {
            ssid: ssid.to_owned(),
            password: (!password.is_empty()).then(|| password.to_owned()),
        });
        let key = public_key.trim();
        let ssh_public_key = (!key.is_empty()).then(|| key.to_owned());
        if wifi.is_none() && ssh_public_key.is_none() {
            return Ok(None);
        }
        let settings = Self {
            wifi,
            ssh_public_key,
        };
        settings.render()?;
        Ok(Some(settings))
    }

    pub fn render(&self) -> Result<String> {
        ensure!(
            self.wifi.is_some() || self.ssh_public_key.is_some(),
            "no first-boot settings were selected"
        );
        if let Some(wifi) = &self.wifi {
            ensure!(
                valid_text(&wifi.ssid, 1, 32),
                "Wi-Fi name must be 1 to 32 bytes without line breaks"
            );
            if let Some(password) = &wifi.password {
                ensure!(
                    valid_text(password, 8, 63),
                    "Wi-Fi password must be 8 to 63 bytes without line breaks"
                );
            }
        }
        if let Some(key) = &self.ssh_public_key {
            ensure!(
                valid_text(key, 1, 16384) && valid_key(key),
                "SSH key must be a supported public-key line"
            );
        }
        let document = Document {
            wifi: self.wifi.as_ref(),
            ssh: self.ssh_public_key.as_deref().map(|key| Ssh {
                authorized_keys: [key],
            }),
        };
        toml::to_string(&document).context("encode first-boot settings")
    }
}

/// A bounded view of the verified boot partition, with every I/O limited to its span.
struct Partition<'a, D> {
    device: &'a mut D,
    start: u64,
    len: u64,
    pos: u64,
}

impl<D: Read + Write + Seek> Partition<'_, D> {
    fn move_to(&mut self) -> std::io::Result<()> {
        self.device.seek(SeekFrom::Start(self.start + self.pos))?;
        Ok(())
    }
}

impl<D: Read + Write + Seek> Read for Partition<'_, D> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.move_to()?;
        let n = buf.len().min(self.len.saturating_sub(self.pos) as usize);
        let read = self.device.read(&mut buf[..n])?;
        self.pos += read as u64;
        Ok(read)
    }
}

impl<D: Read + Write + Seek> Write for Partition<'_, D> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.move_to()?;
        let n = buf.len().min(self.len.saturating_sub(self.pos) as usize);
        let written = self.device.write(&buf[..n])?;
        self.pos += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.device.flush()
    }
}

impl<D> Seek for Partition<'_, D> {
    fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
        let next = match from {
            SeekFrom::Start(offset) => offset as i128,
            SeekFrom::Current(delta) => self.pos as i128 + delta as i128,
            SeekFrom::End(delta) => self.len as i128 + delta as i128,
        };
        if next < 0 || next > self.len as i128 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "FAT access outside boot partition",
            ));
        }
        self.pos = next as u64;
        Ok(self.pos)
    }
}

fn partition<'a, D: Read + Write + Seek>(
    device: &'a mut D,
    image: &CheckedImage,
) -> Result<Partition<'a, D>> {
    let span = image.system_partitions[1];
    ensure!(span.end_lba > span.start_lba, "invalid boot partition span");
    let start = span
        .start_lba
        .checked_mul(SECTOR)
        .context("boot offset overflow")?;
    let len = (span.end_lba - span.start_lba + 1)
        .checked_mul(SECTOR)
        .context("boot length overflow")?;
    ensure!(
        start
            .checked_add(len)
            .is_some_and(|end| end <= image.raw_bytes),
        "invalid boot partition span"
    );
    Ok(Partition {
        device,
        start,
        len,
        pos: 0,
    })
}

pub fn write_and_verify<D: Read + Write + Seek>(
    device: &mut D,
    image: &CheckedImage,
    text: &str,
    mut flush: impl FnMut(&mut D) -> Result<()>,
) -> Result<()> {
    {
        let fs = fatfs::FileSystem::new(partition(device, image)?, fatfs::FsOptions::new())
            .context("open image boot filesystem")?;
        {
            let root = fs.root_dir();
            let mut file = root.create_file(NAME).context("create provision.toml")?;
            file.truncate().context("replace provision.toml")?;
            file.write_all(text.as_bytes())
                .context("write provision.toml")?;
        }
        fs.unmount().context("finish boot filesystem")?;
    }
    flush(device)?;
    {
        let fs = fatfs::FileSystem::new(partition(device, image)?, fatfs::FsOptions::new())
            .context("reopen boot filesystem")?;
        let mut actual = Vec::new();
        fs.root_dir()
            .open_file(NAME)
            .context("read back provision.toml")?
            .take(65537)
            .read_to_end(&mut actual)?;
        ensure!(
            actual == text.as_bytes(),
            "provision.toml read-back differs"
        );
        fs.unmount()
            .context("finish boot filesystem after verification")?;
    }
    flush(device)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{Edition, PartitionSpan};
    use std::io::Cursor;

    const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIN5ZmKEUPNxLeq8mi7VYyk9F1oj1bV0G9Ae/s+H7Osnx me@laptop";

    #[test]
    fn optional_fields_and_escaping() {
        assert!(Settings::from_form("", "", "").unwrap().is_none());
        let settings = Settings::from_form("Cafe \"One\"", "correct horse", KEY)
            .unwrap()
            .unwrap();
        let text = settings.render().unwrap();
        let parsed: toml::Value = text.parse().unwrap();
        assert_eq!(parsed["wifi"]["ssid"].as_str(), Some("Cafe \"One\""));
        assert_eq!(parsed["wifi"]["password"].as_str(), Some("correct horse"));
        assert_eq!(parsed["ssh"]["authorized_keys"][0].as_str(), Some(KEY));
        assert!(!text.contains("ssh_public_key"));
    }

    #[test]
    fn invalid_values_never_echo_secrets() {
        for (ssid, password, key) in [
            ("x", "secret", ""),
            ("", "secret password", ""),
            ("x", "correct horse", "PRIVATE KEY secret"),
        ] {
            let error = Settings::from_form(ssid, password, key)
                .unwrap_err()
                .to_string();
            assert!(!error.contains("secret"), "{error}");
        }
    }

    fn fat_fixture() -> (Cursor<Vec<u8>>, CheckedImage) {
        let mut device = Cursor::new(vec![0xa5; 24 * 1024 * 1024]);
        let mut spans = [PartitionSpan {
            start_lba: 1,
            end_lba: 2,
        }; 5];
        spans[1] = PartitionSpan {
            start_lba: 2048,
            end_lba: 2048 + 32768 - 1,
        };
        let image = CheckedImage {
            path: "fixture.img.xz".into(),
            compressed_sha256: String::new(),
            raw_sha256: String::new(),
            raw_bytes: 20 * 1024 * 1024,
            data_start: 21 * 1024 * 1024,
            system_partitions: spans,
            edition: Edition::DSlot,
            version: "fixture".into(),
        };
        fatfs::format_volume(
            partition(&mut device, &image).unwrap(),
            fatfs::FormatVolumeOptions::new(),
        )
        .unwrap();
        (device, image)
    }

    #[test]
    fn provision_is_written_only_inside_boot_partition() {
        let (mut device, image) = fat_fixture();
        let before = device.get_ref().clone();
        let text = Settings::from_form("Cafe", "correct horse", KEY)
            .unwrap()
            .unwrap()
            .render()
            .unwrap();
        let mut flushes = 0;
        write_and_verify(&mut device, &image, &text, |d| {
            flushes += 1;
            d.flush().map_err(Into::into)
        })
        .unwrap();
        assert_eq!(flushes, 2);
        let start = image.system_partitions[1].start_lba as usize * 512;
        let end = (image.system_partitions[1].end_lba as usize + 1) * 512;
        assert_eq!(&device.get_ref()[..start], &before[..start]);
        assert_eq!(&device.get_ref()[end..], &before[end..]);
    }

    #[test]
    fn provision_readback_detects_corruption() {
        let (mut device, image) = fat_fixture();
        let text = Settings::from_form("Cafe", "correct horse", "")
            .unwrap()
            .unwrap()
            .render()
            .unwrap();
        let result = write_and_verify(&mut device, &image, &text, |d| {
            let offset = d
                .get_ref()
                .windows(text.len())
                .position(|part| part == text.as_bytes())
                .unwrap();
            d.get_mut()[offset] ^= 1;
            Ok(())
        });
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("read-back differs")
        );
    }

    #[test]
    fn actual_release_boot_partition_when_supplied() {
        let Some(source) = std::env::var_os("NIBOS_TEST_BOOT_PARTITION") else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("boot.img");
        std::fs::copy(source, &path).unwrap();
        let mut device = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let size = device.metadata().unwrap().len();
        let mut spans = [PartitionSpan {
            start_lba: 1,
            end_lba: 2,
        }; 5];
        spans[1] = PartitionSpan {
            start_lba: 0,
            end_lba: size / 512 - 1,
        };
        let image = CheckedImage {
            path: "release.img.xz".into(),
            compressed_sha256: String::new(),
            raw_sha256: String::new(),
            raw_bytes: size,
            data_start: size,
            system_partitions: spans,
            edition: Edition::DSlot,
            version: "release".into(),
        };
        {
            let fs = fatfs::FileSystem::new(
                partition(&mut device, &image).unwrap(),
                fatfs::FsOptions::new(),
            )
            .unwrap();
            assert_eq!(fs.volume_label().trim(), "NIBOS");
            fs.unmount().unwrap();
        }
        let text = Settings::from_form("TestNet", "correct horse", KEY)
            .unwrap()
            .unwrap()
            .render()
            .unwrap();
        write_and_verify(&mut device, &image, &text, |d| {
            d.sync_all().map_err(Into::into)
        })
        .unwrap();
    }
}
