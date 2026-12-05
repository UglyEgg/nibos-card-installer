use crate::image::{
    CheckedImage, Edition, InspectionProgress, checksum_for_cancellable, filename_identity,
    inspect_cancellable,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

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
    pub edition: Edition,
    pub tag: String,
    pub image_name: String,
    pub image_url: String,
    pub image_size: u64,
    pub sums_url: String,
}

fn choices(json: &str) -> Result<Vec<Choice>> {
    let releases: Vec<Release> = serde_json::from_str(json).context("parse GitHub release list")?;
    let mut choices = Vec::new();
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
            if release.tag_name != format!("v{version}") {
                continue;
            }
            ensure!(
                asset.size > 0 && asset.size <= 32 * 1024 * 1024 * 1024,
                "release image reports invalid size"
            );
            check_url(&asset.browser_download_url)?;
            check_url(&sums.browser_download_url)?;
            choices.push(Choice {
                edition: asset_edition,
                tag: release.tag_name.clone(),
                image_name: asset.name.clone(),
                image_url: asset.browser_download_url.clone(),
                image_size: asset.size,
                sums_url: sums.browser_download_url.clone(),
            });
        }
    }
    ensure!(
        !choices.is_empty(),
        "no published RG DS+ images and SHA256SUMS found"
    );
    Ok(choices)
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

pub fn available() -> Result<Vec<Choice>> {
    choices(&curl_text(RELEASES_URL)?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadProgress {
    Checksums,
    CheckingCache,
    Downloading { received: u64, total: u64 },
    Verifying,
    Publishing,
    Inspecting(InspectionProgress),
}

// Own the child on every path, including a local disk error or oversized response.
// Stderr uses a separate staging file so it cannot deadlock a full pipe.
#[cfg(test)]
fn receive_download(
    command: &mut Command,
    path: &Path,
    expected_size: u64,
    progress: &mut (impl FnMut(DownloadProgress) + ?Sized),
) -> Result<()> {
    receive_cancellable(
        command,
        path,
        Some(expected_size),
        &crate::cancel::Token::default(),
        progress,
    )
}
fn receive_cancellable(
    command: &mut Command,
    path: &Path,
    expected_size: Option<u64>,
    cancel: &crate::cancel::Token,
    progress: &mut (impl FnMut(DownloadProgress) + ?Sized),
) -> Result<()> {
    cancel.check()?;
    let mut file = File::create(path).context("create download staging file")?;
    let mut diagnostics = tempfile::tempfile()?;
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::from(diagnostics.try_clone()?))
        .spawn()
        .context("start image download")?;
    let result = (|| {
        let mut output = crate::cancel::Reader::new(
            child.stdout.take().context("missing download stream")?,
            cancel.clone(),
        );
        let mut received = 0;
        let mut reported = Instant::now();
        let mut buffer = [0_u8; 64 * 1024];
        if let Some(total) = expected_size {
            progress(DownloadProgress::Downloading { received, total });
        }
        loop {
            cancel.check()?;
            let count = output.read(&mut buffer).context("read image download")?;
            if count == 0 {
                break;
            }
            received += count as u64;
            ensure!(
                received <= expected_size.unwrap_or(crate::image::MAX_CHECKSUM_BYTES),
                "download exceeds release length or checksum size limit"
            );
            file.write_all(&buffer[..count])
                .context("write image download")?;
            if reported.elapsed() >= Duration::from_millis(100) {
                if let Some(total) = expected_size {
                    progress(DownloadProgress::Downloading { received, total });
                }
                reported = Instant::now();
            }
        }
        cancel.check()?;
        let status = loop {
            cancel.check()?;
            if let Some(status) = child.try_wait().context("wait for image download")? {
                break status;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        diagnostics.seek(SeekFrom::Start(0))?;
        let mut message = String::new();
        diagnostics.take(8192).read_to_string(&mut message)?;
        ensure!(status.success(), "download failed: {}", message.trim());
        ensure!(
            expected_size.is_none_or(|size| received == size),
            "download length does not match release"
        );
        file.sync_all().context("sync downloaded image")?;
        if let Some(total) = expected_size {
            progress(DownloadProgress::Downloading { received, total });
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

pub fn download_verified_cancellable(
    choice: &Choice,
    directory: &Path,
    cancel: &crate::cancel::Token,
    mut progress: impl FnMut(DownloadProgress),
) -> Result<(CheckedImage, PathBuf)> {
    download_controlled(
        choice,
        directory,
        cancel,
        &mut progress,
        |url, path, size, progress| {
            let mut command = Command::new("curl");
            command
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
                    "--max-time",
                    if size.is_some() { "7200" } else { "30" },
                    "--user-agent",
                    "nibos-card-installer/0.1",
                ])
                .arg(url);
            receive_cancellable(&mut command, path, size, cancel, progress)
        },
    )
}

#[cfg(test)]
fn download_verified_with(
    choice: &Choice,
    directory: &Path,
    progress: &mut dyn FnMut(DownloadProgress),
    fetch: impl FnMut(&str, &Path, Option<u64>, &mut dyn FnMut(DownloadProgress)) -> Result<()>,
) -> Result<(CheckedImage, PathBuf)> {
    download_controlled(
        choice,
        directory,
        &crate::cancel::Token::default(),
        progress,
        fetch,
    )
}
fn download_controlled(
    choice: &Choice,
    directory: &Path,
    cancel: &crate::cancel::Token,
    progress: &mut dyn FnMut(DownloadProgress),
    mut fetch: impl FnMut(&str, &Path, Option<u64>, &mut dyn FnMut(DownloadProgress)) -> Result<()>,
) -> Result<(CheckedImage, PathBuf)> {
    cancel.check()?;
    ensure!(
        choice.image_size > 0 && choice.image_size <= 32 * 1024 * 1024 * 1024,
        "invalid image download size"
    );
    ensure!(
        Path::new(&choice.image_name)
            .file_name()
            .and_then(|name| name.to_str())
            == Some(choice.image_name.as_str()),
        "invalid release asset path"
    );
    let (edition, version) = filename_identity(Path::new(&choice.image_name))?;
    ensure!(
        edition == choice.edition && choice.tag == format!("v{version}"),
        "release identity mismatch"
    );
    let base = format!(
        "https://github.com/abradburne/nibos/releases/download/{}",
        choice.tag
    );
    ensure!(
        choice.image_url == format!("{base}/{}", choice.image_name)
            && choice.sums_url == format!("{base}/SHA256SUMS"),
        "unexpected release asset URL"
    );
    fs::create_dir_all(directory).context("create download directory")?;
    let image = directory.join(&choice.image_name);
    let sums = directory.join(format!("{}.SHA256SUMS", choice.tag));
    check_cache_destination(&image)?;
    check_cache_destination(&sums)?;
    let stage_dir = tempfile::Builder::new()
        .prefix(".download-")
        .tempdir_in(directory)
        .context("create exclusive download staging directory")?;
    let staged = stage_dir.path().join(&choice.image_name);
    let staged_sums = stage_dir.path().join("SHA256SUMS");
    check_url(&choice.image_url)?;
    check_url(&choice.sums_url)?;
    cancel.check()?;
    progress(DownloadProgress::Checksums);
    fetch(&choice.sums_url, &staged_sums, None, progress)?;
    cancel.check()?;
    let expected = checksum_for_cancellable(Path::new(&choice.image_name), &staged_sums, cancel)?;
    if image.exists() {
        progress(DownloadProgress::CheckingCache);
        match inspect_cancellable(&image, &expected, cancel, |event| {
            progress(DownloadProgress::Inspecting(event))
        }) {
            Ok(checked) => {
                cancel.commit()?;
                progress(DownloadProgress::Publishing);
                fs::rename(&staged_sums, &sums)?;
                return Ok((checked, sums));
            }
            Err(error)
                if crate::cancel::is_cancelled(&error)
                    || error.chain().any(|cause| cause.is::<std::io::Error>()) =>
            {
                return Err(error).with_context(|| format!(
                    "cannot inspect cached image {}; check the cache path and permissions before retrying", image.display()));
            }
            // A regular readable file with stale/corrupt contents can be replaced.
            Err(_) => {}
        }
    }
    cancel.check()?;
    fetch(
        &choice.image_url,
        &staged,
        Some(choice.image_size),
        progress,
    )?;
    progress(DownloadProgress::Verifying);
    let mut checked = inspect_cancellable(&staged, &expected, cancel, |event| {
        progress(DownloadProgress::Inspecting(event))
    })?;
    cancel.commit()?;
    progress(DownloadProgress::Publishing);
    fs::rename(&staged_sums, &sums)?;
    fs::rename(&staged, &image)?;
    checked.path = image.canonicalize()?;
    Ok((checked, sums))
}

fn check_cache_destination(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.file_type().is_file(),
                "cache path {} is not a regular file; move the conflicting entry before retrying",
                path.display()
            );
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("inspect cache path {}", path.display())),
    }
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
        let all = choices(json).unwrap();
        let choice = all.iter().find(|c| c.edition == Edition::DSlot).unwrap();
        assert_eq!(choice.tag, "v1.0.0-beta2");
        assert!(!all.iter().any(|c| c.edition == Edition::Plain));
    }

    #[test]
    fn lists_both_editions_and_older_releases_without_drafts() {
        fn release(version: &str, draft: bool) -> serde_json::Value {
            let base = format!("https://github.com/abradburne/nibos/releases/download/v{version}");
            let mut assets = vec![
                serde_json::json!({"name":"SHA256SUMS","size":120,"browser_download_url":format!("{base}/SHA256SUMS")}),
            ];
            for edition in ["dslot", "nibos"] {
                let name = format!("{edition}-{version}-rg-ds-plus.img.xz");
                assets.push(serde_json::json!({"name":name,"size":55,"browser_download_url":format!("{base}/{name}")}));
            }
            serde_json::json!({"tag_name":format!("v{version}"),"draft":draft,"assets":assets})
        }
        let json = serde_json::json!([
            release("1.0.0-beta4", true),
            release("1.0.0-beta3", false),
            release("1.0.0-beta2", false)
        ])
        .to_string();
        let all = choices(&json).unwrap();
        assert_eq!(all.len(), 4);
        for edition in [Edition::DSlot, Edition::Plain] {
            assert_eq!(
                all.iter().find(|c| c.edition == edition).unwrap().tag,
                "v1.0.0-beta3"
            );
            assert_eq!(all.iter().filter(|c| c.edition == edition).count(), 2);
        }
    }

    #[test]
    fn real_curl_stream_reports_bytes_and_rejects_incomplete_or_failed_transfers() {
        use std::net::TcpListener;
        for (declared, body, expected, status, accepted) in [
            (6, "abcdef", 6, "200 OK", true),
            (6, "abc", 6, "200 OK", false),
            (6, "abcdef", 3, "200 OK", false),
            (3, "abc", 3, "500 Internal Server Error", false),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let (mut connection, _) = listener.accept().unwrap();
                connection
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = [0_u8; 4096];
                let _ = connection.read(&mut request);
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {declared}\r\nConnection: close\r\n\r\n{body}"
                );
                let _ = connection.write_all(response.as_bytes());
            });
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("stage");
            let mut command = Command::new("curl");
            // HTTP is allowed only for this loopback fixture, never production downloads.
            command
                .args([
                    "--fail",
                    "--silent",
                    "--show-error",
                    "--max-time",
                    "5",
                    "--noproxy",
                    "*",
                ])
                .arg(format!("http://{address}/fixture"));
            let mut events = Vec::new();
            let result = receive_download(&mut command, &path, expected, &mut |e| events.push(e));
            server.join().unwrap();
            assert_eq!(result.is_ok(), accepted, "{result:?}");
            assert_eq!(
                events.first(),
                Some(&DownloadProgress::Downloading {
                    received: 0,
                    total: expected
                })
            );
            if accepted {
                assert_eq!(fs::read(path).unwrap(), body.as_bytes());
                assert_eq!(
                    events.last(),
                    Some(&DownloadProgress::Downloading {
                        received: expected,
                        total: expected
                    })
                );
            } else {
                assert!(!events.contains(&DownloadProgress::Verifying));
            }
        }
    }

    #[test]
    fn failed_download_or_verification_preserves_cache_and_removes_staging() {
        use sha2::{Digest, Sha256};
        let choice = Choice {
            edition: Edition::DSlot,
            tag: "v1.0.0-beta3".into(),
            image_name: "dslot-1.0.0-beta3-rg-ds-plus.img.xz".into(),
            image_url: "https://github.com/abradburne/nibos/releases/download/v1.0.0-beta3/dslot-1.0.0-beta3-rg-ds-plus.img.xz".into(),
            image_size: 3,
            sums_url: "https://github.com/abradburne/nibos/releases/download/v1.0.0-beta3/SHA256SUMS".into(),
        };
        for transfer_fails in [true, false] {
            let directory = tempfile::tempdir().unwrap();
            let image = directory.path().join(&choice.image_name);
            let sums = directory.path().join(format!("{}.SHA256SUMS", choice.tag));
            fs::write(&image, b"OLD-CACHE").unwrap();
            fs::write(&sums, b"OLD-CHECKSUMS").unwrap();
            let mut events = Vec::new();
            let result = download_verified_with(
                &choice,
                directory.path(),
                &mut |e| events.push(e),
                |_, path, size, _| {
                    if size.is_none() {
                        fs::write(
                            path,
                            format!("{:x}  {}\n", Sha256::digest(b"bad"), choice.image_name),
                        )?;
                    } else {
                        fs::write(path, b"bad")?;
                        ensure!(!transfer_fails, "fixture transport interrupted");
                    }
                    Ok(())
                },
            );
            assert!(result.is_err());
            assert_eq!(fs::read(&image).unwrap(), b"OLD-CACHE");
            assert_eq!(fs::read(&sums).unwrap(), b"OLD-CHECKSUMS");
            assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
            assert_eq!(
                events.contains(&DownloadProgress::Verifying),
                !transfer_fails
            );
        }
    }
    #[test]
    fn cancellation_discards_download_staging_and_preserves_cache_at_every_phase() {
        use sha2::{Digest, Sha256};
        let choice=Choice{edition:Edition::DSlot,tag:"v1.0.0-beta3".into(),image_name:"dslot-1.0.0-beta3-rg-ds-plus.img.xz".into(),image_url:"https://github.com/abradburne/nibos/releases/download/v1.0.0-beta3/dslot-1.0.0-beta3-rg-ds-plus.img.xz".into(),image_size:3,sums_url:"https://github.com/abradburne/nibos/releases/download/v1.0.0-beta3/SHA256SUMS".into()};
        for phase in 0..4 {
            let d = tempfile::tempdir().unwrap();
            let image = d.path().join(&choice.image_name);
            let sums = d.path().join("v1.0.0-beta3.SHA256SUMS");
            fs::write(&image, b"OLD").unwrap();
            fs::write(&sums, b"OLD-SUMS").unwrap();
            let token = crate::cancel::Token::default();
            let signal = token.clone();
            let result = download_controlled(
                &choice,
                d.path(),
                &token,
                &mut |event| {
                    if matches!(
                        (phase, event),
                        (0, DownloadProgress::Checksums)
                            | (1, DownloadProgress::Inspecting(_))
                            | (2, DownloadProgress::Downloading { .. })
                            | (3, DownloadProgress::Verifying)
                    ) {
                        signal.request();
                    }
                },
                |_, path, size, progress| {
                    if size.is_none() {
                        fs::write(
                            path,
                            format!("{:x}  {}\n", Sha256::digest(b"bad"), choice.image_name),
                        )?;
                    } else {
                        fs::write(path, b"bad")?;
                        progress(DownloadProgress::Downloading {
                            received: 3,
                            total: 3,
                        });
                    }
                    Ok(())
                },
            );
            assert!(crate::cancel::is_cancelled(&result.unwrap_err()));
            assert_eq!(fs::read(image).unwrap(), b"OLD");
            assert_eq!(fs::read(sums).unwrap(), b"OLD-SUMS");
            assert_eq!(fs::read_dir(d.path()).unwrap().count(), 2);
        }
    }
    #[cfg(unix)]
    #[test]
    fn cancellation_of_quiet_transfer_kills_and_reaps_its_child() {
        for size in [Some(8), None] {
            let d = tempfile::tempdir().unwrap();
            let pid_file = d.path().join("pid");
            let path = d.path().join("staging");
            let token = crate::cancel::Token::default();
            let signal = token.clone();
            let marker = pid_file.clone();
            let mut command = Command::new("python3");
            command.args(["-c","import os,sys,time; open(sys.argv[1],'w').write(str(os.getpid())); sys.stdout.buffer.write(b'x'); sys.stdout.flush(); time.sleep(10)"]).arg(&pid_file);
            let control = std::thread::spawn(move || {
                for _ in 0..200 {
                    if marker.exists() {
                        signal.request();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                panic!("child did not start");
            });
            let start = Instant::now();
            let result = receive_cancellable(&mut command, &path, size, &token, &mut |_| {});
            control.join().unwrap();
            assert!(crate::cancel::is_cancelled(&result.unwrap_err()));
            assert!(start.elapsed() < Duration::from_secs(3));
            let pid: i32 = fs::read_to_string(pid_file).unwrap().parse().unwrap();
            // SAFETY: signal 0 only checks whether the completed test child exists.
            assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
            assert_eq!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::ESRCH)
            );
        }
    }
    #[test]
    fn cache_path_conflicts_fail_before_any_transfer_or_publication() {
        let choice=Choice{edition:Edition::DSlot,tag:"v1.0.0-beta3".into(),image_name:"dslot-1.0.0-beta3-rg-ds-plus.img.xz".into(),image_url:"https://github.com/abradburne/nibos/releases/download/v1.0.0-beta3/dslot-1.0.0-beta3-rg-ds-plus.img.xz".into(),image_size:3,sums_url:"https://github.com/abradburne/nibos/releases/download/v1.0.0-beta3/SHA256SUMS".into()};
        for name in [&choice.image_name, "v1.0.0-beta3.SHA256SUMS"] {
            let directory = tempfile::tempdir().unwrap();
            std::fs::create_dir(directory.path().join(name)).unwrap();
            let error =
                download_verified_with(&choice, directory.path(), &mut |_| {}, |_, _, _, _| {
                    panic!("permanent conflict must precede network I/O")
                })
                .unwrap_err();
            assert!(error.to_string().contains("not a regular file"));
            assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
        }
    }
}
