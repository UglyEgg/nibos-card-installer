use anyhow::{Context, Result, bail, ensure};
use nibos_card_installer::image::{CheckedImage, Edition, checksum_for, inspect};
use nibos_card_installer::provision;
use nibos_card_installer::{backup, release, target, write};
use serde::{Deserialize, Serialize};
use slint::{ModelRc, SharedString, VecModel};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

slint::include_modules!();

#[derive(Clone, Serialize, Deserialize)]
struct WriteRequest {
    image_path: PathBuf,
    sums_path: PathBuf,
    compressed_sha256: String,
    raw_sha256: String,
    target: target::Target,
    mode: write::DataMode,
    #[serde(default)]
    provision: Option<provision::Settings>,
}

#[derive(Serialize, Deserialize)]
struct BackupRequest {
    target: target::Target,
}

#[derive(Default)]
struct Selection {
    image: Option<CheckedImage>,
    sums: Option<PathBuf>,
    targets: Vec<target::Target>,
}

fn checked_local(image_path: &Path, sums_path: &Path) -> Result<CheckedImage> {
    let expected = checksum_for(image_path, sums_path)?;
    inspect(image_path, &expected)
}

fn checked_request(request: &str) -> Result<(WriteRequest, CheckedImage, target::Target)> {
    let request: WriteRequest = serde_json::from_str(request).context("invalid write request")?;
    let image = checked_local(&request.image_path, &request.sums_path)?;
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

fn helper(request: &str) -> Result<()> {
    let (request, image, actual) = checked_request(request)?;
    let provision_text = request.provision.as_ref().map(|p| p.render()).transpose()?;
    let cancel = AtomicBool::new(false);
    write::write_block(
        &actual,
        &image,
        request.mode,
        provision_text.as_deref(),
        &cancel,
        |progress| {
            let event = serde_json::json!({"phase": progress.phase.as_str(), "done": progress.done, "total": progress.total});
            println!("{event}");
        },
    )?;
    Ok(())
}

fn probe_helper(request: &str) -> Result<()> {
    let (_, image, actual) = checked_request(request)?;
    let proof = write::probe_block(&actual, &image)?;
    println!(
        "{}",
        serde_json::json!({"data_start": proof.data_start, "data_end": proof.data_end})
    );
    Ok(())
}

fn backup_helper(request: &str) -> Result<()> {
    let request: BackupRequest = serde_json::from_str(request).context("invalid backup request")?;
    write::stream_backup_block(&request.target, std::io::stdout().lock())
}

fn set_status(weak: &slint::Weak<AppWindow>, status: String, busy: bool) {
    let weak = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_status(status.into());
            ui.set_busy(busy);
        }
    });
}

fn request_from_selection(
    ui: &AppWindow,
    state: &Selection,
    mode: write::DataMode,
) -> Result<WriteRequest> {
    let image = state.image.as_ref().context("verify an image first")?;
    let sums = state.sums.as_ref().context("checksum file is missing")?;
    let target = state
        .targets
        .get(ui.get_target_index() as usize)
        .context("select a card first")?;
    ensure!(
        image.path.to_string_lossy() == ui.get_image_path().as_str()
            && sums.to_string_lossy() == ui.get_sums_path().as_str(),
        "image path changed; verify it again"
    );
    Ok(WriteRequest {
        image_path: image.path.clone(),
        sums_path: sums.clone(),
        compressed_sha256: image.compressed_sha256.clone(),
        raw_sha256: image.raw_sha256.clone(),
        target: target.clone(),
        mode,
        provision: None,
    })
}

fn run_ui() -> Result<()> {
    let ui = AppWindow::new()?;
    let selected = Arc::new(Mutex::new(Selection::default()));

    let weak = ui.as_weak();
    let state = selected.clone();
    ui.on_inspect_image(move || {
        let Some(ui) = weak.upgrade() else { return };
        let image_path = PathBuf::from(ui.get_image_path().to_string());
        let sums_path = PathBuf::from(ui.get_sums_path().to_string());
        ui.set_busy(true);
        ui.set_image_ready(false);
        ui.set_preserve_available(false);
        ui.set_preserve_data(false);
        ui.set_confirmation("".into());
        ui.set_status("Checking image checksum, decompression, and card layout…".into());
        let state = state.clone();
        let weak = weak.clone();
        std::thread::spawn(move || {
            let result = checked_local(&image_path, &sums_path);
            match result {
                Ok(image) => {
                    let details = format!(
                        "Verified {} {} for RG DS+ • {:.2} GiB expanded • SHA-256 {}",
                        image.edition.label(),
                        image.version,
                        image.raw_bytes as f64 / 1024_f64.powi(3),
                        image.compressed_sha256
                    );
                    let mut guard = state.lock().unwrap();
                    guard.image = Some(image);
                    guard.sums = Some(sums_path);
                    drop(guard);
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            ui.set_image_details(details.into());
                            ui.set_image_ready(true);
                            ui.set_status(
                                "Image verified. Select a card and review the erase action.".into(),
                            );
                            ui.set_busy(false);
                        }
                    });
                }
                Err(error) => set_status(&weak, format!("Image rejected: {error:#}"), false),
            }
        });
    });

    let weak = ui.as_weak();
    let state = selected.clone();
    ui.on_download_image(move || {
        let Some(ui) = weak.upgrade() else { return };
        let edition = if ui.get_edition_index() == 0 {
            Edition::DSlot
        } else {
            Edition::Plain
        };
        ui.set_busy(true);
        ui.set_image_ready(false);
        ui.set_preserve_available(false);
        ui.set_preserve_data(false);
        ui.set_confirmation("".into());
        ui.set_status("Finding and downloading the current official release…".into());
        let weak = weak.clone();
        let state = state.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let choice = release::current(edition)?;
                let base = std::env::var_os("XDG_CACHE_HOME")
                    .map(PathBuf::from)
                    .or_else(|| {
                        std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache"))
                    })
                    .context("no cache directory")?
                    .join("nibos-card-installer");
                let (image_path, sums_path) = release::download(&choice, &base)?;
                let image = checked_local(&image_path, &sums_path)?;
                Ok::<_, anyhow::Error>((image, sums_path))
            })();
            match result {
                Ok((image, sums_path)) => {
                    let details = format!(
                        "Verified official {} {} for RG DS+ • {:.2} GiB expanded",
                        image.edition.label(),
                        image.version,
                        image.raw_bytes as f64 / 1024_f64.powi(3)
                    );
                    let image_path = image.path.display().to_string();
                    let sums_string = sums_path.display().to_string();
                    let mut guard = state.lock().unwrap();
                    guard.image = Some(image);
                    guard.sums = Some(sums_path);
                    drop(guard);
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            ui.set_image_path(image_path.into());
                            ui.set_sums_path(sums_string.into());
                            ui.set_image_details(details.into());
                            ui.set_image_ready(true);
                            ui.set_status(
                                "Image verified. Select a card and review the erase action.".into(),
                            );
                            ui.set_busy(false);
                        }
                    });
                }
                Err(error) => set_status(
                    &weak,
                    format!("Download or verification failed: {error:#}"),
                    false,
                ),
            }
        });
    });

    let weak = ui.as_weak();
    let state = selected.clone();
    ui.on_refresh_targets(move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_busy(true);
        ui.set_target_index(-1);
        ui.set_confirmation("".into());
        ui.set_preserve_available(false);
        ui.set_preserve_data(false);
        ui.set_status("Checking removable whole cards…".into());
        let weak = weak.clone();
        let state = state.clone();
        std::thread::spawn(move || match target::discover() {
            Ok(targets) => {
                let labels: Vec<SharedString> =
                    targets.iter().map(|t| t.display().into()).collect();
                state.lock().unwrap().targets = targets;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.set_targets(ModelRc::new(VecModel::from(labels)));
                        ui.set_target_index(-1);
                        ui.set_status(
                            "Choose the intended card; nothing is selected automatically.".into(),
                        );
                        ui.set_busy(false);
                    }
                });
            }
            Err(error) => set_status(&weak, format!("Card discovery failed: {error:#}"), false),
        });
    });

    let weak = ui.as_weak();
    let state = selected.clone();
    ui.on_backup_card(move || {
        let Some(ui) = weak.upgrade() else { return };
        let target = {
            let guard = state.lock().unwrap();
            guard.targets.get(ui.get_target_index() as usize).cloned()
        };
        let Some(target) = target else { ui.set_status("Select a card first.".into()); return };
        let output = PathBuf::from(ui.get_backup_path().to_string());
        if let Err(error) = backup::check_destination(&output, target.size) {
            ui.set_status(format!("Backup destination rejected: {error:#}").into());
            return;
        }
        ui.set_backup_ready(false);
        ui.set_preserve_available(false);
        ui.set_preserve_data(false);
        ui.set_confirmation("".into());
        ui.set_busy(true);
        ui.set_progress_value(0.0);
        ui.set_status("Authorizing a read-only whole-card backup…".into());
        let weak = weak.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let mut child = Command::new("pkexec")
                    .arg(std::env::current_exe()?)
                    .arg("--backup-helper")
                    .arg(serde_json::to_string(&BackupRequest { target: target.clone() })?)
                    .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
                    .context("start read-only backup helper")?;
                let stdout = child.stdout.take().context("backup stream unavailable")?;
                let mut last_report = 0_u64;
                let staged = backup::stage_from(stdout, target.size, &output, |done, total| {
                    if done - last_report >= 256 * 1024 * 1024 || done == total {
                        last_report = done;
                        let weak = weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() {
                                ui.set_progress_value(done as f32 / total as f32);
                                ui.set_status(format!("Backing up: {:.1} / {:.1} GiB", done as f64 / 1024_f64.powi(3), total as f64 / 1024_f64.powi(3)).into());
                            }
                        });
                    }
                });
                if staged.is_err() { let _ = child.kill(); }
                let process = child.wait_with_output()?;
                let staged = staged?;
                ensure!(process.status.success(), "{}", String::from_utf8_lossy(&process.stderr).trim());
                let hash = staged.publish()?;
                Ok::<_, anyhow::Error>((output, hash))
            })();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    match result {
                        Ok((path, hash)) => {
                            ui.set_backup_ready(true);
                            ui.set_status(format!("Verified whole-card backup: {} (SHA-256 {}). You can check preservation now.", path.display(), hash).into());
                        }
                        Err(error) => ui.set_status(format!("Backup failed: {error:#}. No completed backup was published.").into()),
                    }
                    ui.set_busy(false);
                }
            });
        });
    });

    let weak = ui.as_weak();
    let state = selected.clone();
    ui.on_check_preserve(move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_preserve_available(false);
        ui.set_preserve_data(false);
        ui.set_confirmation("".into());
        let request = match request_from_selection(&ui, &state.lock().unwrap(), write::DataMode::Preserve) {
            Ok(request) => request,
            Err(error) => { ui.set_status(format!("Cannot check card: {error:#}").into()); return; }
        };
        ui.set_busy(true);
        ui.set_status("Authorizing a read-only compatibility check…".into());
        let weak = weak.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let output = Command::new("pkexec")
                    .arg(std::env::current_exe()?)
                    .arg("--probe-helper")
                    .arg(serde_json::to_string(&request)?)
                    .output()
                    .context("run read-only compatibility check")?;
                ensure!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr).trim());
                serde_json::from_slice::<serde_json::Value>(&output.stdout).context("invalid compatibility result")?;
                Ok::<_, anyhow::Error>(())
            })();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    match result {
                        Ok(()) => {
                            ui.set_preserve_available(true);
                            ui.set_status("Compatible NIBOS-DATA found. You may keep games and saves; back up any data you need first.".into());
                        }
                        Err(error) => ui.set_status(format!("Preservation is unavailable: {error:#}").into()),
                    }
                    ui.set_busy(false);
                }
            });
        });
    });

    let weak = ui.as_weak();
    let state = selected;
    ui.on_write_card(move || {
        let Some(ui) = weak.upgrade() else { return };
        let mode = if ui.get_preserve_data() { write::DataMode::Preserve } else { write::DataMode::Fresh };
        if (mode == write::DataMode::Preserve && (!ui.get_preserve_available() || ui.get_confirmation().as_str() != "KEEP"))
            || (mode == write::DataMode::Fresh && ui.get_confirmation().as_str() != "ERASE") { return; }
        let mut request = match request_from_selection(&ui, &state.lock().unwrap(), mode) {
            Ok(request) => request,
            Err(error) => { ui.set_status(format!("Cannot write: {error:#}").into()); ui.set_image_ready(false); return; }
        };
        request.provision = match provision::Settings::from_form(
            ui.get_wifi_ssid().as_str(),
            ui.get_wifi_password().as_str(),
            ui.get_ssh_public_key().as_str(),
        ) {
            Ok(settings) => settings,
            Err(error) => { ui.set_status(format!("First-boot settings rejected: {error:#}").into()); return; }
        };
        ui.set_wifi_password("".into());
        ui.set_busy(true);
        ui.set_status("Requesting administrator authorization for this card…".into());
        let weak = weak.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let executable = std::env::current_exe()?;
                let request_json = serde_json::to_string(&request)?;
                let mut child = Command::new("pkexec").arg(executable).arg("--write-helper-stdin")
                    .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
                    .spawn().context("start privileged card writer")?;
                child.stdin.take().context("writer input unavailable")?.write_all(request_json.as_bytes())?;
                let stdout = child.stdout.take().context("writer output unavailable")?;
                for line in BufReader::new(stdout).lines() {
                    let line = line?;
                    let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
                    let phase = value["phase"].as_str().unwrap_or("working").to_owned();
                    let done = value["done"].as_u64().unwrap_or(0);
                    let total = value["total"].as_u64().unwrap_or(1).max(1);
                    let weak = weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            ui.set_progress_value(done as f32 / total as f32);
                            ui.set_status(format!("{}: {:.1} GiB / {:.1} GiB", phase, done as f64 / 1024_f64.powi(3), total as f64 / 1024_f64.powi(3)).into());
                        }
                    });
                }
                let output = child.wait_with_output()?;
                ensure!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr).trim());
                Ok::<_, anyhow::Error>(())
            })();
            match result {
                Ok(()) => set_status(&weak, if mode == write::DataMode::Preserve { "System image verified and NIBOS-DATA edges unchanged. Safely eject, insert in TF1, and check games and saves after first boot." } else { "Card write and read-back verified. Safely eject it, then insert it in TF1." }.into(), false),
                Err(error) => set_status(&weak, format!("Write failed or was cancelled: {error:#}. If writing started, the card may be incomplete; retry from the beginning."), false),
            }
        });
    });

    ui.run()?;
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args();
    let _program = args.next();
    match args.next().as_deref() {
        None => run_ui(),
        Some("--write-helper-stdin") => {
            ensure!(args.next().is_none(), "unexpected writer arguments");
            let mut request = String::new();
            std::io::stdin()
                .take(64 * 1024)
                .read_to_string(&mut request)
                .context("read write request")?;
            helper(&request)
        }
        Some("--probe-helper") => {
            let request = args.next().context("missing probe request")?;
            ensure!(args.next().is_none(), "unexpected probe arguments");
            probe_helper(&request)
        }
        Some("--backup-helper") => {
            let request = args.next().context("missing backup request")?;
            ensure!(args.next().is_none(), "unexpected backup arguments");
            backup_helper(&request)
        }
        Some("--inspect") => {
            let image = PathBuf::from(args.next().context("missing image path")?);
            let sums = PathBuf::from(args.next().context("missing SHA256SUMS path")?);
            ensure!(args.next().is_none(), "unexpected inspect arguments");
            let checked = checked_local(&image, &sums)?;
            println!(
                "{} {}: {} expanded bytes, SHA-256 {}",
                checked.edition.label(),
                checked.version,
                checked.raw_bytes,
                checked.raw_sha256
            );
            Ok(())
        }
        Some("--list-cards") => {
            for card in target::discover()? {
                println!("{}", card.display());
            }
            Ok(())
        }
        Some(other) => bail!("unknown option {other}"),
    }
}
