use crate::image::{Edition, checksum_for, filename_identity, inspect};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const RELEASES_URL: &str = "https://api.github.com/repos/abradburne/nibos/releases?per_page=10";

#[derive(Clone, Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
}

#[derive(Clone, Debug, Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    assets: Vec<Asset>,
}

#[derive(Clone, Debug)]
pub struct Choice {
    pub tag: String,
    pub image_name: String,
    pub image_url: String,
    pub image_size: u64,
    pub sums_url: String,
}

fn choose(json: &str, edition: Edition) -> Result<Choice> {
    let releases: Vec<Release> = serde_json::from_str(json).context("parse GitHub release list")?;
    for release in releases.into_iter().filter(|r| !r.draft) {
        let Some(sums) = release.assets.iter().find(|a| a.name == "SHA256SUMS") else {
            continue;
        };
        for asset in &release.assets {
            if Path::new(&asset.name)
                .file_name()
                .and_then(|name| name.to_str())
                != Some(asset.name.as_str())
            {
                continue;
            }
            let Ok((asset_edition, version)) = filename_identity(Path::new(&asset.name)) else {
                continue;
            };
            if asset_edition != edition || release.tag_name != format!("v{version}") {
                continue;
            }
            ensure!(asset.size > 0, "release image reports zero bytes");
            check_url(&asset.browser_download_url)?;
            check_url(&sums.browser_download_url)?;
            return Ok(Choice {
                tag: release.tag_name,
                image_name: asset.name.clone(),
                image_url: asset.browser_download_url.clone(),
                image_size: asset.size,
                sums_url: sums.browser_download_url.clone(),
            });
        }
    }
    bail!("no published RG DS+ image and SHA256SUMS found for this edition")
}

fn check_url(url: &str) -> Result<()> {
    ensure!(
        url.starts_with("https://github.com/abradburne/nibos/releases/download/"),
        "unexpected release URL"
    );
    Ok(())
}

fn curl_text(url: &str) -> Result<String> {
    let result = Command::new("curl")
        .args([
            "--fail",
            "--location",
            "--silent",
            "--show-error",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "15",
            "--max-time",
            "30",
            "--user-agent",
            "nibos-card-installer/0.1",
        ])
        .arg(url)
        .output()
        .context("run curl")?;
    ensure!(
        result.status.success(),
        "release lookup failed: {}",
        String::from_utf8_lossy(&result.stderr).trim()
    );
    String::from_utf8(result.stdout).context("release response is not UTF-8")
}

fn curl_file(url: &str, path: &Path) -> Result<()> {
    let file = File::create(path).context("create download staging file")?;
    let result = Command::new("curl")
        .args([
            "--fail",
            "--location",
            "--silent",
            "--show-error",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "15",
            "--speed-time",
            "30",
            "--speed-limit",
            "1024",
            "--user-agent",
            "nibos-card-installer/0.1",
        ])
        .arg(url)
        .stdout(Stdio::from(file))
        .output()
        .context("run curl download")?;
    ensure!(
        result.status.success(),
        "download failed: {}",
        String::from_utf8_lossy(&result.stderr).trim()
    );
    Ok(())
}

pub fn current(edition: Edition) -> Result<Choice> {
    let json = curl_text(RELEASES_URL)?;
    choose(&json, edition)
}

pub fn download(choice: &Choice, directory: &Path) -> Result<(PathBuf, PathBuf)> {
    ensure!(
        Path::new(&choice.image_name)
            .file_name()
            .and_then(|name| name.to_str())
            == Some(choice.image_name.as_str()),
        "invalid release asset path"
    );
    fs::create_dir_all(directory).context("create download directory")?;
    let image = directory.join(&choice.image_name);
    let sums = directory.join(format!("{}.SHA256SUMS", choice.tag));
    let stage_dir = tempfile::Builder::new()
        .prefix(".download-")
        .tempdir_in(directory)
        .context("create exclusive download staging directory")?;
    let staged = stage_dir.path().join(&choice.image_name);
    let staged_sums = stage_dir.path().join("SHA256SUMS");
    check_url(&choice.image_url)?;
    check_url(&choice.sums_url)?;
    curl_file(&choice.sums_url, &staged_sums)?;
    let expected = checksum_for(Path::new(&choice.image_name), &staged_sums)?;
    if image.exists() {
        if inspect(&image, &expected).is_ok() {
            fs::rename(&staged_sums, &sums)?;
            return Ok((image, sums));
        }
        fs::remove_file(&image).context("remove damaged cached image")?;
    }
    curl_file(&choice.image_url, &staged)?;
    ensure!(
        fs::metadata(&staged)?.len() == choice.image_size,
        "download length does not match release"
    );
    inspect(&staged, &expected)?;
    fs::rename(&staged_sums, &sums)?;
    fs::rename(&staged, &image)?;
    Ok((image, sums))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chooses_matching_published_release() {
        let json = r#"[{"tag_name":"v1.0.0-beta2","draft":false,"assets":[
            {"name":"SHA256SUMS","size":120,"browser_download_url":"https://github.com/abradburne/nibos/releases/download/v1.0.0-beta2/SHA256SUMS"},
            {"name":"dslot-1.0.0-beta2-rg-ds-plus.img.xz","size":55,"browser_download_url":"https://github.com/abradburne/nibos/releases/download/v1.0.0-beta2/dslot-1.0.0-beta2-rg-ds-plus.img.xz"}
        ]}]"#;
        let choice = choose(json, Edition::DSlot).unwrap();
        assert_eq!(choice.tag, "v1.0.0-beta2");
        assert!(choose(json, Edition::Plain).is_err());
    }
}
