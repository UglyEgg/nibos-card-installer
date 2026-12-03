use anyhow::{Context, Result, bail, ensure};
use nibos_card_installer::image::{CheckedImage, Edition, checksum_for, inspect};
use nibos_card_installer::provision;
use nibos_card_installer::{backup, operation, release, target, write};
use serde::{Deserialize, Serialize};
use slint::{ModelRc, SharedString, VecModel};
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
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
    #[serde(default)]
    large_target_ack: bool,
}

#[derive(Serialize, Deserialize)]
struct BackupRequest {
    target: target::Target,
}

#[derive(Default)]
struct Selection {
    image: Option<CheckedImage>,
    sums: Option<PathBuf>,
    targets: Vec<target::InventoryEntry>,
    release_catalog: Vec<release::Choice>,
    releases: Vec<release::Choice>,
}

fn show_release(ui: &AppWindow, choice: &release::Choice) {
    ui.set_release_details(
        format!(
            "{} · {:.1} MiB download\n{}",
            choice.tag,
            choice.image_size as f64 / 1024_f64.powi(2),
            choice.image_name
        )
        .into(),
    );
}

fn selected_edition(ui: &AppWindow) -> Edition {
    if ui.get_edition_index() == 0 {
        Edition::DSlot
    } else {
        Edition::Plain
    }
}

// Model indices and download choices must refer to the same filtered vector.
// Keep the full catalog separately so Back/edition changes need no extra lookup.
fn show_edition_releases(ui: &AppWindow, state: &mut Selection) {
    let edition = selected_edition(ui);
    let previous = state
        .releases
        .get(ui.get_release_index() as usize)
        .filter(|choice| choice.edition == edition)
        .map(|choice| choice.image_name.clone());
    state.releases = state
        .release_catalog
        .iter()
        .filter(|choice| choice.edition == edition)
        .cloned()
        .collect();
    let index = if ui.get_use_current_release() {
        None
    } else {
        previous.and_then(|name| {
            state
                .releases
                .iter()
                .position(|choice| choice.image_name == name)
        })
    }
    .or_else(|| (!state.releases.is_empty()).then_some(0));
    ui.set_release_options(ModelRc::new(VecModel::from(
        state
            .releases
            .iter()
            .map(|choice| format!("{} · {}", choice.edition.label(), choice.tag).into())
            .collect::<Vec<SharedString>>(),
    )));
    ui.set_release_index(index.map_or(-1, |i| i as i32));
    if let Some(index) = index {
        show_release(ui, &state.releases[index]);
    } else {
        ui.set_release_details(
            "No matching release loaded. Refresh releases to retry, or use a local image.".into(),
        );
    }
}

fn bind_release_selection(ui: &AppWindow, selected: &Arc<Mutex<Selection>>) {
    let weak = ui.as_weak();
    let state = selected.clone();
    ui.on_select_release(move |index| {
        let Some(ui) = weak.upgrade() else { return };
        if let Some(choice) = state.lock().unwrap().releases.get(index as usize)
            && choice.edition == selected_edition(&ui)
        {
            show_release(&ui, choice);
        }
    });
    let weak = ui.as_weak();
    let state = selected.clone();
    ui.on_select_current_release(move || {
        let Some(ui) = weak.upgrade() else { return };
        show_edition_releases(&ui, &mut state.lock().unwrap());
    });
}

fn checked_local(image_path: &Path, sums_path: &Path) -> Result<CheckedImage> {
    let expected = checksum_for(image_path, sums_path)?;
    inspect(image_path, &expected)
}

fn inspection_activity(
    event: nibos_card_installer::image::InspectionProgress,
) -> (String, f32, bool) {
    use nibos_card_installer::image::InspectionProgress::*;
    match event {
        Compressed { checked, total } => (
            format!(
                "Checking compressed-file checksum: {:.1} / {:.1} MiB",
                checked as f64 / 1048576.0,
                total as f64 / 1048576.0
            ),
            if total > 0 {
                (checked as f32 / total as f32).min(1.0)
            } else {
                0.0
            },
            false,
        ),
        Expanded { checked } => (
            format!(
                "Decompressing and hashing image: {:.2} GiB checked. This can take a few minutes.",
                checked as f64 / 1024_f64.powi(3)
            ),
            0.0,
            true,
        ),
        Layout => ("Checking RG DS+ partition layout…".to_owned(), 0.0, true),
    }
}

fn checked_request(request: &str) -> Result<(WriteRequest, CheckedImage, target::Target)> {
    let request: WriteRequest = serde_json::from_str(request).context("invalid write request")?;
    ensure!(
        request.mode == write::DataMode::Fresh,
        "v1 supports fresh installs only; data-preserving reinstall is not available"
    );
    ensure!(
        request.target.size <= target::LARGE_TARGET_BYTES || request.large_target_ack,
        "a target larger than 64 GiB requires additional confirmation"
    );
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

fn helper(request: &str, cancel: &AtomicBool) -> Result<()> {
    let (request, image, actual) = checked_request(request)?;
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
            if writeln!(std::io::stdout().lock(), "{event}").is_err() {
                cancel.store(true, Ordering::Relaxed);
            }
        },
    )?;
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
            if !busy {
                ui.set_cancel_available(false);
            }
        }
    });
}

fn finish_write(weak: &slint::Weak<AppWindow>, success: bool, message: String) {
    let weak = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_write_succeeded(success);
            ui.set_status(message.into());
            ui.set_cancel_available(false);
            ui.set_busy(false);
        }
    });
}

fn request_from_selection(
    ui: &AppWindow,
    state: &Selection,
    mode: write::DataMode,
) -> Result<WriteRequest> {
    ensure!(
        ui.get_image_ready(),
        "verify the current image before continuing"
    );
    let image = state.image.as_ref().context("verify an image first")?;
    let sums = state.sums.as_ref().context("checksum file is missing")?;
    let target = state
        .targets
        .get(ui.get_target_index() as usize)
        .and_then(|entry| entry.target.as_ref())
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
        large_target_ack: ui.get_large_target_ack(),
    })
}

fn run_ui() -> Result<()> {
    let ui = AppWindow::new()?;
    slint::set_xdg_app_id("io.github.UglyEgg.NibosCardInstaller")?;
    let selected = Arc::new(Mutex::new(Selection::default()));
    let writer_cancel = Arc::new(Mutex::new(None::<Arc<AtomicBool>>));
    let weak = ui.as_weak();
    let cancellation = writer_cancel.clone();
    ui.on_cancel_write(move || {
        if let Some(flag) = cancellation.lock().unwrap().as_ref() {
            flag.store(true, Ordering::Relaxed);
            if let Some(ui) = weak.upgrade() {
                ui.set_cancel_available(false);
                ui.set_status("Stopping writer; wait for cleanup. If authorization is still open, cancel that dialog too. The card may be incomplete.".into());
            }
        }
    });
    let weak = ui.as_weak();
    let cancellation = writer_cancel.clone();
    ui.window().on_close_requested(move || {
        if let Some(ui) = weak.upgrade() && ui.get_busy() {
                if let Some(flag) = cancellation.lock().unwrap().as_ref() {
                    flag.store(true, Ordering::Relaxed);
                    ui.set_cancel_available(false);
                    ui.set_status("Close requested: stopping writer. Wait for cleanup, then close again. The card may be incomplete.".into());
                } else {
                    ui.set_status("An operation is running. Wait for it to finish, then close again.".into());
                }
                return slint::CloseRequestResponse::KeepWindowShown;
        }
        slint::CloseRequestResponse::HideWindow
    });

    let weak = ui.as_weak();
    let state = selected.clone();
    ui.on_inspect_image(move || {
        let Some(ui) = weak.upgrade() else { return };
        let image_path = PathBuf::from(ui.get_image_path().to_string());
        let sums_path = PathBuf::from(ui.get_sums_path().to_string());
        ui.set_busy(true);
        ui.set_download_indeterminate(true);
        ui.set_image_activity("Verifying local image checksum and RG DS+ layout…".into());
        ui.set_image_ready(false);
        ui.set_confirmation("".into());
        ui.set_status("Checking image checksum, decompression, and card layout…".into());
        let state = state.clone();
        let weak = weak.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let expected = checksum_for(&image_path, &sums_path)?;
                nibos_card_installer::image::inspect_with_progress(
                    &image_path,
                    &expected,
                    |event| {
                        let weak = weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() {
                                let (text, progress, indeterminate) = inspection_activity(event);
                                ui.set_image_activity(text.into());
                                ui.set_download_progress(progress);
                                ui.set_download_indeterminate(indeterminate);
                            }
                        });
                    },
                )
            })();
            match result {
                Ok(image) => {
                    let details = format!(
                        "Verified local {} {} for RG DS+ • {:.2} GiB expanded • SHA-256 {}",
                        image.edition.label(),
                        image.version,
                        image.raw_bytes as f64 / 1024_f64.powi(3),
                        image.compressed_sha256
                    );
                    let image_edition_is_plain = image.edition == Edition::Plain;
                    let mut guard = state.lock().unwrap();
                    guard.image = Some(image);
                    guard.sums = Some(sums_path);
                    drop(guard);
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            ui.set_edition_index(if image_edition_is_plain { 1 } else { 0 });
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

    bind_release_selection(&ui, &selected);
    let weak = ui.as_weak();
    let state = selected.clone();
    ui.on_refresh_releases(move || {
        let Some(ui) = weak.upgrade() else { return };
        if ui.get_busy() { return; }
        ui.set_busy(true);
        ui.set_image_ready(false);
        ui.set_confirmation("".into());
        ui.set_review_ack(false);
        ui.set_release_index(-1);
        ui.set_release_options(ModelRc::new(VecModel::from(Vec::<SharedString>::new())));
        {
            let mut state = state.lock().unwrap();
            state.releases.clear();
            state.release_catalog.clear();
        }
        ui.set_download_indeterminate(true);
        ui.set_image_activity("Loading available official images…".into());
        ui.set_status("Looking up official releases (30-second timeout)…".into());
        let weak = weak.clone();
        let state = state.clone();
        std::thread::spawn(move || match release::available() {
            Ok(choices) => {
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        let mut state = state.lock().unwrap();
                        state.release_catalog = choices;
                        show_edition_releases(&ui, &mut state);
                        drop(state);
                        ui.set_status("Choose an image, then download and verify it.".into());
                        ui.set_busy(false);
                    }
                });
            }
            Err(error) => set_status(&weak, format!("Release lookup failed: {error:#}. Refresh releases to retry, or use a local image."), false),
        });
    });
    let weak = ui.as_weak();
    let state = selected.clone();
    ui.on_download_image(move || {
        let Some(ui) = weak.upgrade() else { return };
        if ui.get_busy() { return; }
        let Some(choice) = state.lock().unwrap().releases.get(ui.get_release_index() as usize).cloned() else { return };
        if choice.edition != selected_edition(&ui) {
            ui.set_image_ready(false);
            ui.set_confirmation("".into());
            ui.set_review_ack(false);
            ui.set_status("Image edition changed. Choose a matching release before downloading.".into());
            return;
        }
        ui.set_busy(true);
        ui.set_image_ready(false);
        ui.set_confirmation("".into());
        ui.set_download_progress(0.0);
        ui.set_download_indeterminate(true);
        ui.set_image_activity("Fetching release checksums…".into());
        ui.set_status(format!("Preparing {}…", choice.image_name).into());
        let weak = weak.clone();
        let state = state.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let base = std::env::var_os("XDG_CACHE_HOME")
                    .map(PathBuf::from)
                    .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
                    .context("no cache directory")?.join("nibos-card-installer");
                release::download_verified(&choice, &base, |event| {
                    let weak = weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            use release::DownloadProgress::*;
                            let (activity, progress, indeterminate) = match event {
                                Checksums => ("Fetching release checksums…".to_owned(), 0.0, true),
                                CheckingCache => ("Verifying cached image and RG DS+ layout. No download needed if it passes…".to_owned(), 0.0, true),
                                Downloading { received, total } => (
                                    format!("Downloading: {:.1} / {:.1} MiB ({:.0}%)", received as f64 / 1048576.0,
                                        total as f64 / 1048576.0, received as f64 / total as f64 * 100.0),
                                    received as f32 / total as f32, false),
                                Verifying => ("Download complete. Verifying checksum, expanded image and RG DS+ layout…".to_owned(), 1.0, true),
                                Inspecting(event) => inspection_activity(event),
                            };
                            ui.set_image_activity(activity.into());
                            ui.set_download_progress(progress);
                            ui.set_download_indeterminate(indeterminate);
                        }
                    });
                })
            })();
            match result {
                Ok((image, sums_path)) => {
                    let details = format!("Verified official {} {} for RG DS+ • {:.2} GiB expanded",
                        image.edition.label(), image.version, image.raw_bytes as f64 / 1024_f64.powi(3));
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
                            ui.set_status("Image verified. Select a card and review the erase action.".into());
                            ui.set_busy(false);
                        }
                    });
                }
                Err(error) => set_status(&weak, format!("Download or verification failed: {error:#}. Retry the selected image."), false),
            }
        });
    });

    let weak = ui.as_weak();
    let state = selected.clone();
    ui.on_select_target(move |index| {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_target_eligible(false);
        ui.set_target_large(false);
        ui.set_large_target_ack(false);
        if let Some(entry) = state.lock().unwrap().targets.get(index as usize) {
            ui.set_target_eligible(entry.target.is_some());
            ui.set_target_large(entry.size > target::LARGE_TARGET_BYTES);
            ui.set_target_details(
                if entry.target.is_some() {
                    entry.display()
                } else {
                    entry.unavailable_reason.clone()
                }
                .into(),
            );
        }
    });
    let weak = ui.as_weak();
    let state = selected.clone();
    ui.on_refresh_targets(move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_busy(true);
        ui.set_target_index(-1);
        ui.set_target_eligible(false);
        ui.set_target_large(false);
        ui.set_large_target_ack(false);
        ui.set_target_details("No device selected.".into());
        ui.set_review_ack(false);
        ui.set_backup_ready(false);
        ui.set_confirmation("".into());
        ui.set_targets(ModelRc::new(VecModel::from(Vec::<SharedString>::new())));
        state.lock().unwrap().targets.clear();
        ui.set_status("Checking removable whole cards…".into());
        let weak = weak.clone();
        let state = state.clone();
        std::thread::spawn(move || match target::inventory() {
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
            guard.targets.get(ui.get_target_index() as usize).and_then(|entry| entry.target.clone())
        };
        let Some(target) = target else { ui.set_status("Select a card first.".into()); return };
        let output = PathBuf::from(ui.get_backup_path().to_string());
        if let Err(error) = backup::check_destination(&output, target.size) {
            ui.set_status(format!("Backup destination rejected: {error:#}").into());
            return;
        }
        ui.set_backup_ready(false);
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
                let stderr = child.stderr.take().context("backup diagnostics unavailable")?;
                let diagnostics = std::thread::spawn(move || operation::drain_diagnostics(stderr));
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
                // Dropping the failed stream closes the pipe. The read-only helper sees
                // EPIPE and exits; the desktop user cannot kill a root-owned helper.
                let status = child.wait();
                let diagnostics = diagnostics.join().map_err(|_| anyhow::anyhow!("backup diagnostics reader failed"))??;
                let status = status?;
                let staged = staged?;
                ensure!(status.success(), "{}", String::from_utf8_lossy(&diagnostics).trim());
                let hash = staged.publish()?;
                Ok::<_, anyhow::Error>((output, hash))
            })();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    match result {
                        Ok((path, hash)) => {
                            ui.set_backup_ready(true);
                            ui.set_status(format!("Verified whole-card backup: {} (SHA-256 {}). Back up any other data you need before a fresh install.", path.display(), hash).into());
                        }
                        Err(error) => ui.set_status(format!("Backup failed: {error:#}. No completed backup was published.").into()),
                    }
                    ui.set_busy(false);
                }
            });
        });
    });

    let weak = ui.as_weak();
    let state = selected;
    let cancellation = writer_cancel;
    ui.on_write_card(move || {
        let Some(ui) = weak.upgrade() else { return };
        let mode = write::DataMode::Fresh;
        if !ui.get_can_write() {
            return;
        }
        let mut request = match request_from_selection(&ui, &state.lock().unwrap(), mode) {
            Ok(request) => request,
            Err(error) => {
                ui.set_status(format!("Cannot write: {error:#}").into());
                ui.set_image_ready(false);
                return;
            }
        };
        request.provision = if ui.get_show_setup() {
            match provision::Settings::from_form(
                ui.get_wifi_ssid().as_str(),
                ui.get_wifi_password().as_str(),
                ui.get_ssh_public_key().as_str(),
            ) {
                Ok(settings) => settings,
                Err(error) => {
                    ui.set_status(format!("First-boot settings rejected: {error:#}").into());
                    return;
                }
            }
        } else {
            None
        };
        ui.set_wifi_password("".into());
        ui.set_busy(true);
        ui.set_confirmation("".into());
        ui.set_progress_value(0.0);
        ui.set_cancel_available(true);
        ui.set_step(4);
        ui.set_write_succeeded(false);
        let cancel = Arc::new(AtomicBool::new(false));
        *cancellation.lock().unwrap() = Some(cancel.clone());
        let cancellation = cancellation.clone();
        ui.set_status("Requesting administrator authorization for this card…".into());
        let weak = weak.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let executable = std::env::current_exe()?;
                let request_json = serde_json::to_string(&request)?;
                operation::run_writer(
                    Command::new("pkexec")
                        .arg(executable)
                        .arg("--write-helper-stdin"),
                    &request_json,
                    cancel,
                    |event| {
                        let weak = weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() {
                                ui.set_progress_value(event.done as f32 / event.total as f32);
                                if ui.get_cancel_available() {
                                    ui.set_status(
                                        format!(
                                            "{}: {:.1} GiB / {:.1} GiB",
                                            event.phase,
                                            event.done as f64 / 1024_f64.powi(3),
                                            event.total as f64 / 1024_f64.powi(3)
                                        )
                                        .into(),
                                    );
                                }
                            }
                        });
                    },
                )
            })();
            *cancellation.lock().unwrap() = None;
            match result {
                Ok(()) => finish_write(
                    &weak,
                    true,
                    "The image and requested first-boot settings passed readback verification."
                        .into(),
                ),
                Err(error) => finish_write(
                    &weak,
                    false,
                    format!("Write failed or was cancelled: {error:#}"),
                ),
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
            let mut input = BufReader::new(std::io::stdin());
            let (request, controlled) = operation::read_request(&mut input)?;
            let cancel = Arc::new(AtomicBool::new(false));
            if controlled {
                let flag = cancel.clone();
                std::thread::spawn(move || operation::watch_controller(input, &flag));
            }
            helper(&request, &cancel)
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
        Some("--list-devices") => {
            ensure!(args.next().is_none(), "unexpected inventory arguments");
            for entry in target::inventory()? {
                println!("{}", entry.display());
            }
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

#[cfg(test)]
mod ux_tests;
