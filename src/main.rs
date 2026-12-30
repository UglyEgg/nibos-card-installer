#![cfg_attr(windows, windows_subsystem = "windows")]

use anyhow::{Context, Result, bail, ensure};
use nibos_card_installer::image::{CheckedImage, Edition, checksum_for_cancellable, inspect};
use nibos_card_installer::provision;
use nibos_card_installer::{
    backend, backup, cancel, desktop_card, progress, release, target, write,
};
use slint::{ModelRc, SharedString, VecModel};

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

slint::include_modules!();

mod file_dialog;

#[derive(Default)]
struct Selection {
    completed_target: Option<desktop_card::Card>,
    image: Option<CheckedImage>,
    sums: Option<PathBuf>,
    targets: Vec<desktop_card::InventoryEntry>,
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

fn apply_file_selection(
    ui: &AppWindow,
    kind: file_dialog::Kind,
    selection: Option<PathBuf>,
) -> Result<()> {
    let Some(path) = selection else { return Ok(()) };
    let path = file_dialog::selected_path(kind, path)?;
    match kind {
        file_dialog::Kind::Image => ui.set_image_path(path.into()),
        file_dialog::Kind::Checksums => ui.set_sums_path(path.into()),
        file_dialog::Kind::Backup => {
            ui.set_backup_path(path.into());
            ui.set_backup_ready(false);
            return Ok(());
        }
    }
    ui.set_image_ready(false);
    ui.set_confirmation("".into());
    ui.set_review_ack(false);
    Ok(())
}

fn bind_file_dialogs(ui: &AppWindow) {
    let weak = ui.as_weak();
    ui.on_browse_path(move |index| {
        let Some(ui) = weak.upgrade() else { return };
        if ui.get_busy() {
            return;
        }
        let Some(kind) = file_dialog::Kind::from_index(index) else {
            return;
        };
        let current = match kind {
            file_dialog::Kind::Image | file_dialog::Kind::Checksums
                if ui.get_step() == 1 && ui.get_local_image() =>
            {
                if kind == file_dialog::Kind::Image {
                    ui.get_image_path()
                } else {
                    ui.get_sums_path()
                }
            }
            file_dialog::Kind::Backup if ui.get_step() == 2 && ui.get_show_backup() => {
                ui.get_backup_path()
            }
            _ => return,
        };
        let dialog = kind
            .dialog(current.as_str())
            .set_parent(&ui.window().window_handle());
        ui.set_busy(true);
        ui.set_file_dialog_open(true);
        let weak = weak.clone();
        if let Err(error) = slint::spawn_local(async move {
            let selection = kind.choose(dialog).await;
            if let Some(ui) = weak.upgrade() {
                ui.set_file_dialog_open(false);
                ui.set_busy(false);
                if let Err(error) = apply_file_selection(&ui, kind, selection) {
                    ui.set_status(format!("File selection rejected: {error:#}").into());
                }
            }
        }) {
            ui.set_file_dialog_open(false);
            ui.set_busy(false);
            ui.set_status(
                format!(
                    "Could not open file dialog: {error}. Enter the full path directly instead."
                )
                .into(),
            );
        }
    });
}

type WorkSlot = Arc<Mutex<Option<cancel::Token>>>;
fn begin_work(ui: &AppWindow, slot: &WorkSlot) -> cancel::Token {
    let token = cancel::Token::default();
    *slot.lock().unwrap() = Some(token.clone());
    ui.set_work_active(true);
    ui.set_work_stopping(false);
    ui.set_work_cancel_available(true);
    ui.set_operation_details("".into());
    ui.set_elapsed_seconds(0);
    token
}
fn finish_work_ui(ui: &AppWindow) {
    ui.set_operation_details("".into());
    ui.set_work_active(false);
    ui.set_work_stopping(false);
    ui.set_work_cancel_available(false);
    ui.set_busy(false);
}
fn request_work_stop(ui: &AppWindow, slot: &WorkSlot) {
    if let Some(token) = slot.lock().unwrap().as_ref() {
        ui.set_work_cancel_available(false);
        if token.request() {
            ui.set_work_stopping(true);
            ui.set_status("Stopping operation; waiting for cleanup. Keep the card connected during backup. If an authorization dialog is open, cancel it there too.".into());
        } else {
            ui.set_status(
                "Finishing verified file publication; cancellation is no longer available.".into(),
            );
        }
    }
}
fn inspection_counts(
    event: nibos_card_installer::image::InspectionProgress,
) -> (&'static str, u64, Option<u64>) {
    use nibos_card_installer::image::InspectionProgress::*;
    match event {
        Compressed { checked, total } => ("Compressed checksum", checked, Some(total)),
        Expanded { checked } => ("Expanded verification", checked, None),
        Layout => ("Partition layout", 0, None),
    }
}

fn checked_local(image_path: &Path, sums_path: &Path) -> Result<CheckedImage> {
    let expected = checksum_for_cancellable(image_path, sums_path, &cancel::Token::default())?;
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

fn set_status(weak: &slint::Weak<AppWindow>, status: String, busy: bool) {
    let weak = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_status(status.into());
            ui.set_busy(busy);
            if !busy {
                ui.set_cancel_available(false);
                finish_work_ui(&ui);
            }
        }
    });
}

fn finish_write(
    weak: &slint::Weak<AppWindow>,
    success: bool,
    eject_available: bool,
    message: String,
) {
    let weak = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_operation_details("".into());
            ui.set_write_succeeded(success);
            ui.set_eject_available(success && eject_available);
            ui.set_status(message.into());
            ui.set_cancel_available(false);
            ui.set_busy(false);
        }
    });
}

fn finish_eject(ui: &AppWindow, result: Result<()>) {
    ui.set_ejecting(false);
    ui.set_busy(false);
    match result {
        Ok(()) => {
            ui.set_ejected(true);
            ui.set_eject_status("Card ejected. It is safe to remove the card reader.".into());
        }
        Err(error) => ui.set_eject_status(format!("Ejection not confirmed: {error:#}. The write remains verified. Keep the card connected; close any files using it and retry, or safely eject through your desktop file manager.").into()),
    }
}

fn bind_card_selection(ui: &AppWindow, selected: &Arc<Mutex<Selection>>) {
    let weak = ui.as_weak();
    let state = selected.clone();
    ui.on_select_target(move |index| {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_target_details("No device selected.".into());
        ui.set_confirmation("".into());
        ui.set_review_ack(false);
        ui.set_backup_ready(false);
        ui.set_target_eligible(false);
        ui.set_requires_unmount(false);
        ui.set_unmount_ack(false);
        ui.set_target_large(false);
        ui.set_large_target_ack(false);
        if let Some(entry) = state.lock().unwrap().targets.get(index as usize) {
            ui.set_target_eligible(entry.target.is_some());
            ui.set_requires_unmount(
                entry
                    .target
                    .as_ref()
                    .is_some_and(|card| card.requires_unmount_consent()),
            );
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
}

fn reviewed_source_matches(ui: &AppWindow, state: &Selection) -> bool {
    state
        .image
        .as_ref()
        .is_some_and(|image| image.path.to_string_lossy() == ui.get_image_path().as_str())
        && state
            .sums
            .as_ref()
            .is_some_and(|sums| sums.to_string_lossy() == ui.get_sums_path().as_str())
}

fn request_from_selection(
    ui: &AppWindow,
    state: &Selection,
    mode: write::DataMode,
) -> Result<desktop_card::Write> {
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
        reviewed_source_matches(ui, state),
        "image path changed; verify it again"
    );
    desktop_card::Write::prepare(
        image,
        sums,
        target.clone(),
        mode,
        ui.get_large_target_ack(),
        ui.get_unmount_ack(),
    )
}

fn selected_write_request(
    ui: &AppWindow,
    state: &Mutex<Selection>,
    mode: write::DataMode,
) -> Result<desktop_card::Write> {
    let (request, source_matches) = {
        let selection = state.lock().unwrap();
        (
            request_from_selection(ui, &selection, mode),
            reviewed_source_matches(ui, &selection),
        )
    };
    // Drop the selection lock before handling UI failure. Card eligibility does
    // not invalidate an independently verified source; changed source paths do.
    if request.is_err() && !source_matches {
        ui.set_image_ready(false);
    }
    request
}

fn accept_verified_image(
    ui: &AppWindow,
    state: &Arc<Mutex<Selection>>,
    image: CheckedImage,
    sums: PathBuf,
    details: String,
) {
    ui.set_image_path(image.path.to_string_lossy().into_owned().into());
    ui.set_sums_path(sums.to_string_lossy().into_owned().into());
    ui.set_edition_index(if image.edition == Edition::Plain {
        1
    } else {
        0
    });
    let mut guard = state.lock().unwrap();
    guard.image = Some(image);
    guard.sums = Some(sums);
    drop(guard);
    ui.set_image_details(details.into());
    ui.set_image_ready(true);
    ui.set_status("Image verified. Select a card and review the erase action.".into());
    finish_work_ui(ui);
}

fn request_helper_setup(ui: &AppWindow, enable: bool) {
    // Neither an unsupported platform nor a reentrant callback can request
    // setup. Native registration independently verifies the installed source.
    if !cfg!(target_os = "macos") || ui.get_busy() || (enable && !ui.get_helper_can_enable()) {
        return;
    }
    ui.set_busy(true);
    ui.set_helper_can_enable(false);
    ui.set_review_ack(false);
    ui.set_confirmation("".into());
    ui.set_helper_setup_status(
        if enable {
            "Requesting the card helper. macOS may ask you to approve it in System Settings."
        } else {
            "Checking helper status…"
        }
        .into(),
    );
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        use nibos_card_installer::platform::native_bootstrap::{self, State};
        let result = if enable {
            native_bootstrap::register()
        } else {
            native_bootstrap::status()
        };
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                let text = match result {
                    Ok(report) => {
                        ui.set_helper_can_enable(matches!(report.state(), State::NotRegistered));
                        match report.state() {
                            State::Enabled => "The helper is enabled. Card writing is not yet available in this development build.".to_owned(),
                            State::ApprovalRequired => "Approve nibOS Card Installer under Login Items in System Settings, then check helper status.".to_owned(),
                            State::NotRegistered => "The helper is not enabled. Choose Enable card helper when you are ready.".to_owned(),
                            State::NotFound => "The helper was not found. Install the complete Mac package before enabling card access.".to_owned(),
                        }
                    }
                    Err(error) => format!(
                        "Helper setup did not complete: {error:#}. Check the installed app and helper status before retrying."
                    ),
                };
                ui.set_helper_setup_status(text.into());
                ui.set_busy(false);
            }
        });
    });
}

fn bind_helper_setup(ui: &AppWindow) {
    ui.set_helper_setup_visible(cfg!(target_os = "macos"));
    let weak = ui.as_weak();
    ui.on_check_helper_setup(move || {
        if let Some(ui) = weak.upgrade() {
            request_helper_setup(&ui, false);
        }
    });
    let weak = ui.as_weak();
    ui.on_enable_helper(move || {
        if let Some(ui) = weak.upgrade() {
            request_helper_setup(&ui, true);
        }
    });
    // Binding callbacks and creating the window perform no Service Management
    // query, registration, helper launch or authorization request.
}

fn run_ui() -> Result<()> {
    nibos_card_installer::platform::ensure_unprivileged_gui()?;
    let ui = AppWindow::new()?;
    bind_file_dialogs(&ui);
    bind_helper_setup(&ui);
    slint::set_xdg_app_id("io.github.UglyEgg.NibosCardInstaller")?;
    let selected = Arc::new(Mutex::new(Selection::default()));
    let writer_cancel = Arc::new(Mutex::new(None::<Arc<AtomicBool>>));
    let work_cancel: WorkSlot = Arc::new(Mutex::new(None));
    let weak = ui.as_weak();
    let slot = work_cancel.clone();
    ui.on_cancel_work(move || {
        if let Some(ui) = weak.upgrade() {
            request_work_stop(&ui, &slot);
        }
    });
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
    let work_slot = work_cancel.clone();
    ui.window().on_close_requested(move || {
        if let Some(ui) = weak.upgrade() && ui.get_busy() {
                if ui.get_file_dialog_open() {
                    ui.set_status("Close the file dialog before closing the installer.".into());
                    return slint::CloseRequestResponse::KeepWindowShown;
                }
                if ui.get_work_active() { request_work_stop(&ui,&work_slot); return slint::CloseRequestResponse::KeepWindowShown; }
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
    let work_slot = work_cancel.clone();
    ui.on_inspect_image(move || {
        let Some(ui) = weak.upgrade() else { return };
        if ui.get_busy() {
            return;
        }
        let token = begin_work(&ui, &work_slot);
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
        let work_slot = work_slot.clone();
        std::thread::spawn(move || {
            let mut meter = progress::Meter::default();
            let result = (|| {
                token.check()?;
                let expected = checksum_for_cancellable(&image_path, &sums_path, &token)?;
                nibos_card_installer::image::inspect_cancellable(
                    &image_path,
                    &expected,
                    &token,
                    |event| {
                        let (phase, done, total) = inspection_counts(event);
                        let details = meter.sample(phase, done, total);
                        let weak = weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade()
                                && !ui.get_work_stopping()
                            {
                                ui.set_operation_details(details.into());
                                let (text, progress, indeterminate) = inspection_activity(event);
                                ui.set_image_activity(text.into());
                                ui.set_download_progress(progress);
                                ui.set_download_indeterminate(indeterminate);
                            }
                        });
                    },
                )
            })();
            *work_slot.lock().unwrap() = None;
            match result {
                Ok(image) => {
                    let details = format!(
                        "Verified local {} {} for RG DS+ • {:.2} GiB expanded • SHA-256 {}",
                        image.edition.label(),
                        image.version,
                        image.raw_bytes as f64 / 1024_f64.powi(3),
                        image.compressed_sha256
                    );
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            accept_verified_image(&ui, &state, image, sums_path, details);
                        }
                    });
                }
                Err(error) => set_status(
                    &weak,
                    if cancel::is_cancelled(&error) {
                        "Image verification cancelled. No card was modified.".into()
                    } else {
                        format!("Image rejected: {error:#}")
                    },
                    false,
                ),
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
    let work_slot = work_cancel.clone();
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
        let token=begin_work(&ui,&work_slot);
        ui.set_busy(true);
        ui.set_image_ready(false);
        ui.set_confirmation("".into());
        ui.set_download_progress(0.0);
        ui.set_download_indeterminate(true);
        ui.set_image_activity("Fetching release checksums…".into());
        ui.set_status(format!("Preparing {}…", choice.image_name).into());
        let weak = weak.clone();
        let state = state.clone();
        let work_slot=work_slot.clone();
        std::thread::spawn(move || {
            let mut meter=progress::Meter::default();
            let result = (|| {
                let base = nibos_card_installer::platform::cache_directory()?;
                release::download_verified_cancellable(&choice, &base, &token, |event| {
                    let (phase,done,total)=match event {
                        release::DownloadProgress::Downloading{received,total}=>("Downloading",received,Some(total)),
                        release::DownloadProgress::Inspecting(event)=>inspection_counts(event),
                        release::DownloadProgress::Checksums=>("Release checksums",0,None),
                        release::DownloadProgress::CheckingCache=>("Checking cache",0,None),
                        release::DownloadProgress::Verifying=>("Image verification",0,None),
                        release::DownloadProgress::Publishing=>("Publishing verified cache",0,None),
                    };
                    let details=meter.sample(phase,done,total);
                    let publishing=matches!(event,release::DownloadProgress::Publishing);
                    let weak = weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() && !ui.get_work_stopping() {
                            ui.set_operation_details(details.into());
                            if publishing {ui.set_work_cancel_available(false);}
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
                                Publishing => ("Publishing verified cache files…".into(),1.0,true),
                            };
                            ui.set_image_activity(activity.into());
                            ui.set_download_progress(progress);
                            ui.set_download_indeterminate(indeterminate);
                        }
                    });
                })
            })();
            *work_slot.lock().unwrap()=None;
            match result {
                Ok((image, sums_path)) => {
                    let details = format!("Verified official {} {} for RG DS+ • {:.2} GiB expanded",
                        image.edition.label(), image.version, image.raw_bytes as f64 / 1024_f64.powi(3));
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            accept_verified_image(&ui, &state, image, sums_path, details);
                        }
                    });
                }
                Err(error) => set_status(&weak, if cancel::is_cancelled(&error) { "Download or verification cancelled. Previous cache retained; no card was modified.".into() } else {format!("Download or verification failed: {error:#}. Retry the selected image.")}, false),
            }
        });
    });

    bind_card_selection(&ui, &selected);
    let weak = ui.as_weak();
    let state = selected.clone();
    ui.on_refresh_targets(move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_busy(true);
        ui.set_target_index(-1);
        ui.set_target_eligible(false);
        ui.set_requires_unmount(false);
        ui.set_unmount_ack(false);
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
        std::thread::spawn(move || match desktop_card::inventory() {
            Ok(targets) => {
                let labels: Vec<SharedString> =
                    targets.iter().map(|t| t.display().into()).collect();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        state.lock().unwrap().targets = targets;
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
    let work_slot = work_cancel.clone();
    ui.on_backup_card(move || {
        let Some(ui) = weak.upgrade() else { return };
        if ui.get_busy() { return; }
        let target = {
            let guard = state.lock().unwrap();
            guard.targets.get(ui.get_target_index() as usize).and_then(|entry| entry.target.clone())
        };
        let Some(target) = target else { ui.set_status("Select a card first.".into()); return };
        let output = PathBuf::from(ui.get_backup_path().to_string());
        if let Err(error) = backup::check_destination(&output, target.capacity()) {
            ui.set_status(format!("Backup destination rejected: {error:#}").into());
            return;
        }
        let large_ack = ui.get_large_target_ack();
        let allow_unmount = ui.get_unmount_ack();
        let token=begin_work(&ui,&work_slot);
        ui.set_backup_ready(false);
        ui.set_confirmation("".into());
        ui.set_busy(true);
        ui.set_progress_value(0.0);
        ui.set_download_indeterminate(true);
        ui.set_status("Authorizing a read-only whole-card backup…".into());
        let weak = weak.clone();
        let work_slot=work_slot.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let mut meter=progress::Meter::default();
                let mut last_phase=String::new();
                let mut reported=std::time::Instant::now();
                let staged=target.stage_backup(&output,large_ack,allow_unmount,&token,|event| {
                        let (phase,done,total)=match event {
                            backup::Progress::Capturing{done,total}=>("Reading and compressing card",done,Some(total)),
                            backup::Progress::Flushing=>("Flushing backup archive",0,None),
                            backup::Progress::Hashing{done,total}=>("Hashing backup archive",done,Some(total)),
                            backup::Progress::Verifying{done,total}=>("Verifying backup archive",done,Some(total)),
                        };
                        let details=meter.sample(phase,done,total);
                        if phase!=last_phase || reported.elapsed()>=std::time::Duration::from_millis(100) || total==Some(done) {
                            last_phase=phase.into();reported=std::time::Instant::now();
                            let weak=weak.clone();
                            let _=slint::invoke_from_event_loop(move ||if let Some(ui)=weak.upgrade() && !ui.get_work_stopping() {
                                ui.set_operation_details(details.into());
                                ui.set_progress_value(total.map_or(0.0,|total|done as f32/total as f32));
                                ui.set_download_indeterminate(total.is_none());
                                ui.set_status(phase.into());
                            });
                        }
                    })?;
                token.commit()?;
                let publication_ui=weak.clone();
                let _=slint::invoke_from_event_loop(move ||if let Some(ui)=publication_ui.upgrade() {
                    ui.set_work_cancel_available(false);ui.set_operation_details("Publishing verified backup and manifest…".into());ui.set_status("Publishing verified backup and manifest…".into());
                });
                let hash=staged.publish()?;
                Ok::<_, anyhow::Error>((output, hash))
            })();
            *work_slot.lock().unwrap()=None;
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    match result {
                        Ok((path, hash)) => {
                            ui.set_backup_ready(true);
                            ui.set_status(format!("Verified whole-card backup: {} (SHA-256 {}). Back up any other data you need before a fresh install.", path.display(), hash).into());
                        }
                        Err(error) => ui.set_status(if cancel::is_cancelled(&error) { "Backup cancelled after cleanup. No completed backup was published.".into() } else {format!("Backup failed: {error:#}. Check the destination before retrying.").into()}),
                    }
                    finish_work_ui(&ui);
                }
            });
        });
    });

    let weak = ui.as_weak();
    let state = selected.clone();
    ui.on_eject_card(move || {
        let Some(ui) = weak.upgrade() else { return };
        if !ui.get_can_eject() {
            return;
        }
        let Some(target) = state.lock().unwrap().completed_target.clone() else {
            ui.set_eject_status(
                "No verified write target is available. Use your desktop file manager.".into(),
            );
            return;
        };
        let large_ack = ui.get_large_target_ack();
        let allow_unmount = ui.get_unmount_ack();
        ui.set_busy(true);
        ui.set_ejecting(true);
        ui.set_eject_status(
            "Safely ejecting the written card. Keep it connected until confirmation.".into(),
        );
        let weak = weak.clone();
        std::thread::spawn(move || {
            let result = target.eject(large_ack, allow_unmount, &cancel::Token::default());
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    finish_eject(&ui, result);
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
        let mut request = match selected_write_request(&ui, &state, mode) {
            Ok(request) => request,
            Err(error) => {
                ui.set_status(format!("Cannot write: {error:#}").into());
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
        ui.set_download_indeterminate(true);
        ui.set_elapsed_seconds(0);
        ui.set_operation_details("".into());
        ui.set_cancel_available(true);
        ui.set_step(4);
        ui.set_write_succeeded(false);
        ui.set_eject_available(false);
        ui.set_ejected(false);
        ui.set_eject_status("".into());
        state.lock().unwrap().completed_target = None;
        let cancel = Arc::new(AtomicBool::new(false));
        *cancellation.lock().unwrap() = Some(cancel.clone());
        let cancellation = cancellation.clone();
        ui.set_status("Requesting administrator authorization for this card…".into());
        let weak = weak.clone();
        let state = state.clone();
        std::thread::spawn(move || {
            let result = {
                let mut meter = progress::Meter::default();
                request.run(cancel, |event| {
                    let details = meter.sample(&event.phase, event.done, event.total);
                    let weak = weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            ui.set_progress_value(
                                event
                                    .total
                                    .map_or(0.0, |total| event.done as f32 / total as f32),
                            );
                            ui.set_download_indeterminate(event.total.is_none());
                            if ui.get_cancel_available() {
                                ui.set_operation_details(details.into());
                                ui.set_status(
                                    event
                                        .total
                                        .map_or_else(
                                            || event.phase.clone(),
                                            |total| {
                                                format!(
                                                    "{}: {:.1} GiB / {:.1} GiB",
                                                    event.phase,
                                                    event.done as f64 / 1024_f64.powi(3),
                                                    total as f64 / 1024_f64.powi(3)
                                                )
                                            },
                                        )
                                        .into(),
                                );
                            }
                        }
                    });
                })
            };
            *cancellation.lock().unwrap() = None;
            if result.is_ok() {
                state.lock().unwrap().completed_target = Some(request.target().clone());
            }
            match result {
                Ok(()) => finish_write(
                    &weak,
                    true,
                    request.target().supports_eject(),
                    "The image and requested first-boot settings passed readback verification."
                        .into(),
                ),
                Err(error) => finish_write(
                    &weak,
                    false,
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
    let action = args.next();
    match action.as_deref() {
        None => run_ui(),
        Some("--build-info") => {
            ensure!(args.next().is_none(), "unexpected build-info arguments");
            println!(
                "{}",
                serde_json::json!({
                    "version": env!("CARGO_PKG_VERSION"), "protocol": nibos_card_installer::protocol::PROTOCOL_VERSION,
                    "dev_self_helper": cfg!(feature = "dev-self-helper"), "debug": cfg!(debug_assertions),
                    "crt_static": cfg!(target_feature = "crt-static"),
                    "os": std::env::consts::OS, "arch": std::env::consts::ARCH,
                    "physical_cards_available": nibos_card_installer::platform::physical_cards_available(),
                })
            );
            Ok(())
        }
        Some("--probe-authenticated-native-helper") => {
            ensure!(
                args.next().is_none(),
                "unexpected authenticated probe arguments"
            );
            println!(
                "{}",
                serde_json::to_string(
                    &nibos_card_installer::platform::native_bootstrap::authenticated_probe()?
                )?
            );
            Ok(())
        }
        Some("--probe-native-control") => {
            ensure!(args.next().is_none(), "unexpected control probe arguments");
            #[cfg(windows)]
            println!(
                "{}",
                serde_json::to_string(
                    &nibos_card_installer::platform::windows_launcher::control_probe(
                        &cancel::Token::default()
                    )?
                )?
            );
            #[cfg(not(windows))]
            anyhow::bail!("Windows control probe requires Windows");
            #[cfg(windows)]
            Ok(())
        }
        Some("--native-inventory") => {
            ensure!(
                args.next().is_none(),
                "unexpected native inventory arguments"
            );
            let report =
                nibos_card_installer::platform::inventory::collect(&cancel::Token::default())?;
            println!("{}", report.snapshot_json()?);
            Ok(())
        }
        Some(
            "--native-helper-status"
            | "--native-helper-registration-preflight"
            | "--register-native-helper"
            | "--unregister-native-helper"
            | "--probe-native-helper",
        ) => {
            ensure!(
                args.next().is_none(),
                "unexpected native bootstrap arguments"
            );
            match action.as_deref() {
                Some("--native-helper-registration-preflight") => println!(
                    "{}",
                    serde_json::to_string(
                        &nibos_card_installer::platform::native_bootstrap::registration_preflight(
                        )?
                    )?
                ),
                Some("--native-helper-status") => println!(
                    "{}",
                    serde_json::to_string(
                        &nibos_card_installer::platform::native_bootstrap::status()?
                    )?
                ),
                Some("--register-native-helper") => println!(
                    "{}",
                    serde_json::to_string(
                        &nibos_card_installer::platform::native_bootstrap::register()?
                    )?
                ),
                Some("--unregister-native-helper") => println!(
                    "{}",
                    serde_json::to_string(
                        &nibos_card_installer::platform::native_bootstrap::unregister()?
                    )?
                ),
                _ => {
                    #[cfg(windows)]
                    println!(
                        "{}",
                        serde_json::to_string(
                            &nibos_card_installer::platform::windows_launcher::probe(
                                &cancel::Token::default()
                            )?
                        )?
                    );
                    #[cfg(not(windows))]
                    println!(
                        "{}",
                        serde_json::to_string(
                            &nibos_card_installer::platform::native_bootstrap::probe()?
                        )?
                    );
                }
            }
            Ok(())
        }
        Some("--inspect-native-inventory") => {
            let path = PathBuf::from(args.next().context("missing inventory snapshot path")?);
            ensure!(
                args.next().is_none(),
                "unexpected inventory snapshot arguments"
            );
            let report = nibos_card_installer::platform::inventory::inspect_file(&path)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Some("--inspect-native-topology") => {
            let path = PathBuf::from(args.next().context("missing topology snapshot path")?);
            ensure!(args.next().is_none(), "unexpected topology arguments");
            let report = nibos_card_installer::platform::topology::inspect_file(&path)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Some("--native-topology-source") => {
            ensure!(
                args.next().is_none(),
                "unexpected native topology arguments"
            );
            println!(
                "{}",
                nibos_card_installer::platform::topology_source::collect(&cancel::Token::default())?
            );
            Ok(())
        }
        Some("--native-system-protection") => {
            ensure!(
                args.next().is_none(),
                "unexpected system protection arguments"
            );
            println!(
                "{}",
                nibos_card_installer::platform::topology_source::system_protection_report(
                    &cancel::Token::default()
                )?
            );
            Ok(())
        }
        Some("--normalize-native-topology") => {
            let path = PathBuf::from(args.next().context("missing native source bundle path")?);
            ensure!(args.next().is_none(), "unexpected normalization arguments");
            println!(
                "{}",
                nibos_card_installer::platform::topology_source::normalize_file(&path)?
            );
            Ok(())
        }
        Some("--broker-write-stdin") => {
            ensure!(args.next().is_none(), "unexpected broker arguments");
            nibos_card_installer::broker::client(true)
        }
        Some("--broker-backup-stdin") => {
            ensure!(args.next().is_none(), "unexpected broker arguments");
            nibos_card_installer::broker::client(false)
        }
        Some("--write-helper-stdin") => {
            ensure!(args.next().is_none(), "unexpected writer arguments");
            nibos_card_installer::helper::run_stdin(true)
        }
        Some("--backup-helper-stdin") => {
            ensure!(args.next().is_none(), "unexpected backup arguments");
            nibos_card_installer::helper::run_stdin(false)
        }
        Some("--backup-helper") => {
            let request = args.next().context("missing backup request")?;
            ensure!(args.next().is_none(), "unexpected backup arguments");
            nibos_card_installer::helper::backup_request(&request, &AtomicBool::new(false))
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
            for entry in backend::inventory()? {
                println!("{}", entry.display());
            }
            Ok(())
        }
        Some("--list-cards") => {
            for card in backend::inventory()?
                .into_iter()
                .filter_map(|entry| entry.target)
            {
                println!("{}", card.display());
            }
            Ok(())
        }
        Some(other) => bail!("unknown option {other}"),
    }
}

#[cfg(test)]
mod ux_tests;
