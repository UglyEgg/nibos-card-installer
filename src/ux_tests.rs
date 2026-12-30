//! Render the actual compiled UI without starting discovery, authorization or a writer.
use super::*;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter};
use slint::{ComponentHandle, Model};
use std::io::Write;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

struct RenderPlatform {
    window: Rc<RefCell<Rc<MinimalSoftwareWindow>>>,
    clock: Rc<Cell<std::time::Duration>>,
}
impl Platform for RenderPlatform {
    fn create_window_adapter(
        &self,
    ) -> std::result::Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.window.borrow().clone())
    }

    fn duration_since_start(&self) -> std::time::Duration {
        self.clock.get()
    }
}

fn click_element(ui: &AppWindow, id: &str) {
    use i_slint_backend_testing::ElementHandle;
    use slint::platform::{PointerEventButton, WindowEvent};
    let elements: Vec<_> =
        ElementHandle::find_by_element_id(ui, &format!("AppWindow::{id}")).collect();
    assert_eq!(elements.len(), 1, "expected one live UI control: {id}");
    let element = &elements[0];
    let origin = element.absolute_position();
    let size = element.size();
    assert!(size.width > 0.0 && size.height > 0.0, "empty control: {id}");
    let position =
        slint::LogicalPosition::new(origin.x + size.width / 2.0, origin.y + size.height / 2.0);
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position,
        button: PointerEventButton::Left,
    });
}

fn type_text(ui: &AppWindow, text: &str) {
    use slint::platform::WindowEvent;
    for character in text.chars() {
        let text: SharedString = character.to_string().into();
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text });
    }
}

fn render(window: &MinimalSoftwareWindow, ui: &AppWindow) {
    slint::platform::update_timers_and_animations();
    ui.window().request_redraw();
    let size = ui.window().size();
    let mut pixels = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(size.width, size.height);
    assert!(window.draw_if_needed(|renderer| {
        renderer.render(pixels.make_mut_slice(), size.width as usize);
    }));
}

// Send events through the real view. All service callbacks below are inert fixtures;
// this verifies navigation and activation, not Rust service wiring or polkit.
fn exercise_navigation(window: &MinimalSoftwareWindow, width: u32) {
    let ui = AppWindow::new().unwrap();
    assert!(
        ui.get_use_current_release(),
        "current official release is the default"
    );
    assert!(
        !ui.get_local_image(),
        "local paths must be an explicit choice"
    );
    let writes = Rc::new(Cell::new(0));
    let write_calls = writes.clone();
    ui.on_write_card(move || write_calls.set(write_calls.get() + 1));
    let refreshes = Rc::new(Cell::new(0));
    let refresh_calls = refreshes.clone();
    ui.on_refresh_targets(move || refresh_calls.set(refresh_calls.get() + 1));
    ui.set_image_details("Verified fixture: nibOS + DSlot • beta 3 • 6.77 GiB expanded".into());
    ui.set_image_path("/local/dslot-1.0.0-beta3-rg-ds-plus.img.xz".into());
    ui.show().unwrap();
    ui.window().set_size(slint::PhysicalSize::new(width, 760));
    ui.window()
        .dispatch_event(slint::platform::WindowEvent::WindowActiveChanged(true));
    render(window, &ui);
    // Disclosure rows are keyboard controls, not decorative text. Exploring
    // the alternate edition must not silently change the recommended image.
    assert!(!ui.get_show_included());
    assert!(!ui.get_show_editions());
    click_element(&ui, "included-disclosure");
    assert!(ui.get_show_included());
    type_text(&ui, " ");
    assert!(
        !ui.get_show_included(),
        "Space collapses the focused disclosure"
    );
    render(window, &ui);
    click_element(&ui, "edition-disclosure");
    assert!(ui.get_show_editions());
    assert_eq!(ui.get_edition_index(), 0);
    type_text(&ui, " ");
    assert!(!ui.get_show_editions());
    click_element(&ui, "continue-button");
    assert_eq!(ui.get_step(), 1);
    render(window, &ui);
    click_element(&ui, "continue-button");
    assert_eq!(ui.get_step(), 1, "unverified image must block Continue");
    // Stand in for a successful image service; no download is made.
    ui.set_image_ready(true);
    render(window, &ui);
    click_element(&ui, "continue-button");
    assert_eq!(ui.get_step(), 2);
    render(window, &ui);
    click_element(&ui, "continue-button");
    assert_eq!(ui.get_step(), 2, "missing destination must block Continue");
    ui.set_targets(ModelRc::new(VecModel::from(vec![SharedString::from(
        "Fixture card",
    )])));
    ui.set_target_index(0);
    ui.set_target_eligible(true);
    render(window, &ui);
    click_element(&ui, "continue-button");
    assert_eq!(ui.get_step(), 3);
    render(window, &ui);
    click_element(&ui, "write-button");
    assert_eq!(writes.get(), 0);
    click_element(&ui, "review-ack-control");
    assert!(ui.get_review_ack());
    click_element(&ui, "confirmation-input");
    type_text(&ui, "ERAS");
    assert_eq!(ui.get_confirmation().as_str(), "ERAS");
    click_element(&ui, "write-button");
    assert_eq!(
        writes.get(),
        0,
        "partial confirmation must not activate write"
    );
    click_element(&ui, "confirmation-input");
    type_text(&ui, "E");
    assert!(ui.get_can_write());
    ui.set_busy(true);
    render(window, &ui);
    click_element(&ui, "write-button");
    assert_eq!(writes.get(), 0, "busy write must not reactivate");
    ui.set_busy(false);
    render(window, &ui);
    click_element(&ui, "write-button");
    assert_eq!(writes.get(), 1, "reviewed action must reach its callback");
    // Back must invalidate the typed authorization even if the card is unchanged.
    click_element(&ui, "back-button");
    assert_eq!(ui.get_step(), 2);
    assert_eq!(ui.get_confirmation().as_str(), "");
    ui.set_requires_unmount(true);
    ui.set_unmount_ack(false);
    render(window, &ui);
    click_element(&ui, "continue-button");
    assert_eq!(ui.get_step(), 2, "native unmount consent must block review");
    click_element(&ui, "unmount-consent");
    assert!(ui.get_unmount_ack());
    render(window, &ui);
    click_element(&ui, "continue-button");
    assert_eq!(ui.get_step(), 3);
    assert!(!ui.get_can_write());
    // A failed operation requires a new selection; retry itself must not write.
    ui.set_step(4);
    ui.set_write_succeeded(false);
    render(window, &ui);
    click_element(&ui, "retry-button");
    assert_eq!(ui.get_step(), 2);
    assert_eq!(ui.get_target_index(), -1);
    assert!(!ui.get_review_ack());
    assert_eq!(refreshes.get(), 1);
    assert_eq!(writes.get(), 1);
    ui.hide().unwrap();
}

fn exercise_work_cancellation(window: &MinimalSoftwareWindow) {
    let ui = AppWindow::new().unwrap();
    ui.show().unwrap();
    ui.window().set_size(slint::PhysicalSize::new(860, 760));
    ui.set_step(1);
    ui.set_busy(true);
    let slot: WorkSlot = Arc::new(Mutex::new(None));
    let token = begin_work(&ui, &slot);
    let weak = ui.as_weak();
    let control = slot.clone();
    ui.on_cancel_work(move || {
        if let Some(ui) = weak.upgrade() {
            request_work_stop(&ui, &control);
        }
    });
    render(window, &ui);
    click_element(&ui, "cancel-operation-button");
    assert!(token.is_requested());
    assert!(ui.get_work_stopping());
    assert!(ui.get_busy(), "Cancel must wait for worker cleanup");
    assert!(!ui.get_work_cancel_available());
    assert!(!ui.get_can_write());
    finish_work_ui(&ui);
    assert!(!ui.get_work_active());
    assert!(!ui.get_busy());
    ui.set_busy(true);
    let token = begin_work(&ui, &slot);
    token.commit().unwrap();
    ui.invoke_cancel_work();
    assert!(!token.is_requested());
    assert!(!ui.get_work_stopping());
    assert!(!ui.get_work_cancel_available());
    assert!(
        ui.get_busy(),
        "Publication must finish before controls unlock"
    );
    finish_work_ui(&ui);
    ui.hide().unwrap();
}

fn exercise_file_selection() {
    use file_dialog::Kind;
    let d = tempfile::tempdir().unwrap();
    let chosen_image = d.path().join("My images/new.img.xz");
    let chosen_sums = d.path().join("Other release/SHA256SUMS");
    let ui = AppWindow::new().unwrap();
    ui.set_image_path("/example/original.img.xz".into());
    ui.set_sums_path("/example/SHA256SUMS".into());
    ui.set_backup_path("/example/backup.img.xz".into());
    ui.set_image_ready(true);
    ui.set_backup_ready(true);
    ui.set_review_ack(true);
    ui.set_confirmation("ERASE".into());
    for kind in [Kind::Image, Kind::Checksums, Kind::Backup] {
        apply_file_selection(&ui, kind, None).unwrap();
        assert!(ui.get_image_ready());
        assert!(ui.get_backup_ready());
        assert!(ui.get_review_ack());
        assert_eq!(ui.get_confirmation(), "ERASE");
    }
    assert_eq!(ui.get_image_path(), "/example/original.img.xz");
    assert_eq!(ui.get_sums_path(), "/example/SHA256SUMS");
    assert_eq!(ui.get_backup_path(), "/example/backup.img.xz");
    apply_file_selection(&ui, Kind::Image, Some(chosen_image.clone())).unwrap();
    assert_eq!(ui.get_image_path(), chosen_image.to_str().unwrap());
    assert!(!ui.get_image_ready());
    assert!(!ui.get_review_ack());
    assert!(ui.get_confirmation().is_empty());
    ui.set_image_ready(true);
    ui.set_review_ack(true);
    ui.set_confirmation("ERASE".into());
    apply_file_selection(&ui, Kind::Checksums, Some(chosen_sums.clone())).unwrap();
    assert_eq!(ui.get_sums_path(), chosen_sums.to_str().unwrap());
    assert!(!ui.get_image_ready());
    assert!(!ui.get_review_ack());
    assert!(ui.get_confirmation().is_empty());
    let existing = d.path().join("existing.img.xz");
    std::fs::write(&existing, b"existing backup").unwrap();
    assert!(apply_file_selection(&ui, Kind::Backup, Some(existing.clone())).is_err());
    assert_eq!(ui.get_backup_path(), "/example/backup.img.xz");
    assert!(ui.get_backup_ready());
    apply_file_selection(&ui, Kind::Backup, Some(d.path().join("new backup"))).unwrap();
    assert!(ui.get_backup_path().ends_with("new backup.img.xz"));
    assert!(!ui.get_backup_ready());
    assert!(
        !d.path().join("new backup.img.xz").exists(),
        "choosing a save path must not create a file"
    );
    assert_eq!(std::fs::read(existing).unwrap(), b"existing backup");
}

fn exercise_eject_result(window: &MinimalSoftwareWindow) {
    let ui = AppWindow::new().unwrap();
    let ejects = Rc::new(Cell::new(0));
    let calls = ejects.clone();
    ui.on_eject_card(move || calls.set(calls.get() + 1));
    ui.show().unwrap();
    ui.window().set_size(slint::PhysicalSize::new(860, 760));
    ui.set_step(4);
    ui.set_eject_available(true);
    assert!(
        !ui.get_can_eject(),
        "failed or incomplete writes cannot eject"
    );
    ui.set_write_succeeded(true);
    ui.set_eject_available(false);
    assert!(
        !ui.get_can_eject(),
        "a remembered verified target is required"
    );
    ui.set_eject_available(true);
    render(window, &ui);
    click_element(&ui, "eject-button");
    assert_eq!(ejects.get(), 1);
    ui.set_busy(true);
    ui.set_ejecting(true);
    render(window, &ui);
    click_element(&ui, "eject-button");
    assert_eq!(ejects.get(), 1, "pending eject cannot be activated again");
    finish_eject(&ui, Err(anyhow::anyhow!("simulated UDisks rejection")));
    assert!(
        ui.get_write_succeeded(),
        "eject failure cannot undo verified write"
    );
    assert!(!ui.get_ejected());
    assert!(ui.get_can_eject(), "failed eject offers retry");
    assert!(ui.get_eject_status().contains("simulated UDisks rejection"));
    render(window, &ui);
    click_element(&ui, "eject-button");
    assert_eq!(ejects.get(), 2);
    finish_eject(&ui, Ok(()));
    assert!(ui.get_write_succeeded());
    assert!(ui.get_ejected());
    assert!(!ui.get_can_eject());
    render(window, &ui);
    click_element(&ui, "eject-button");
    assert_eq!(ejects.get(), 2);
    ui.hide().unwrap();
}

// Selection invalidation uses the real callback; discovery and helpers are absent.
fn exercise_card_selection_invalidation() {
    let ui = AppWindow::new().unwrap();
    let card = target::Target {
        stable_path: "/fixture/by-id/card".into(),
        device_path: "/fixture/card".into(),
        major_minor: "0:0".into(),
        diskseq: 7,
        size: 16_000_000_000,
        model: "fixture".into(),
        serial: "fixture".into(),
    };
    let state = Arc::new(Mutex::new(Selection {
        targets: vec![
            target::InventoryEntry {
                device_path: card.device_path.clone(),
                size: card.size,
                model: card.model.clone(),
                serial: card.serial.clone(),
                target: Some(card),
                unavailable_reason: String::new(),
            }
            .into(),
        ],
        ..Selection::default()
    }));
    bind_card_selection(&ui, &state);
    for index in [0, -1, 999] {
        ui.set_review_ack(true);
        ui.set_backup_ready(true);
        ui.set_confirmation("ERASE".into());
        ui.set_unmount_ack(true);
        ui.set_requires_unmount(true);
        ui.invoke_select_target(index);
        assert!(!ui.get_review_ack());
        assert!(!ui.get_backup_ready());
        assert!(ui.get_confirmation().is_empty());
        assert!(!ui.get_unmount_ack());
        assert!(!ui.get_requires_unmount());
        assert_eq!(ui.get_target_eligible(), index == 0);
        if index != 0 {
            assert_eq!(ui.get_target_details().as_str(), "No device selected.");
        }
    }
}

// Exercise the actual release callbacks with an interleaved catalog. No network
// or writer service is registered on this window.
fn exercise_release_filter() {
    let ui = AppWindow::new().unwrap();
    let choice = |edition: Edition, version: &str| release::Choice {
        edition,
        tag: format!("v{version}"),
        image_name: format!(
            "{}-{version}-rg-ds-plus.img.xz",
            if edition == Edition::DSlot {
                "dslot"
            } else {
                "nibos"
            }
        ),
        image_url: String::new(),
        image_size: 1024,
        sums_url: String::new(),
    };
    let state = Arc::new(Mutex::new(Selection {
        release_catalog: vec![
            choice(Edition::Plain, "1.0.0-beta4"),
            choice(Edition::DSlot, "1.0.0-beta3"),
            choice(Edition::Plain, "1.0.0-beta3"),
            choice(Edition::DSlot, "1.0.0-beta2"),
        ],
        ..Default::default()
    }));
    bind_release_selection(&ui, &state);
    ui.invoke_select_current_release();
    assert_eq!(ui.get_edition_index(), 0);
    assert_eq!(ui.get_release_options().row_count(), 2);
    assert!(
        state
            .lock()
            .unwrap()
            .releases
            .iter()
            .all(|c| c.edition == Edition::DSlot)
    );
    assert!(ui.get_release_details().contains("dslot-1.0.0-beta3"));
    // Opting out of current release and returning through Back keeps the
    // manually selected older image within this edition.
    ui.set_use_current_release(false);
    ui.set_release_index(1);
    ui.invoke_select_release(1);
    assert!(ui.get_release_details().contains("dslot-1.0.0-beta2"));
    ui.invoke_select_current_release();
    assert_eq!(ui.get_release_index(), 1);
    assert_eq!(ui.get_edition_index(), 0);
    // An edition change refilters the cached catalog even in manual mode.
    ui.set_edition_index(1);
    ui.invoke_select_current_release();
    assert_eq!(ui.get_release_options().row_count(), 2);
    assert!(
        state
            .lock()
            .unwrap()
            .releases
            .iter()
            .all(|c| c.edition == Edition::Plain)
    );
    assert!(ui.get_release_details().contains("nibos-1.0.0-beta4"));
    ui.set_release_index(1);
    ui.invoke_select_release(1);
    assert!(ui.get_release_details().contains("nibos-1.0.0-beta3"));
    assert_eq!(ui.get_edition_index(), 1);
    ui.set_use_current_release(true);
    ui.invoke_select_current_release();
    assert_eq!(ui.get_release_index(), 0);
    assert!(ui.get_release_details().contains("nibos-1.0.0-beta4"));
    // Refresh can remove an edition. Never offer the other edition as fallback.
    state
        .lock()
        .unwrap()
        .release_catalog
        .retain(|c| c.edition == Edition::DSlot);
    show_edition_releases(&ui, &mut state.lock().unwrap());
    assert_eq!(ui.get_release_options().row_count(), 0);
    assert_eq!(ui.get_release_index(), -1);
    assert!(ui.get_release_details().contains("No matching release"));
    let details = ui.get_release_details();
    ui.invoke_select_release(0);
    ui.invoke_select_release(-1);
    assert_eq!(ui.get_release_details(), details);
    assert_eq!(ui.get_edition_index(), 1);
}

// Start with unsynchronized alias text, as the real local worker receives it.
// Exercise the same completion function as local/download callbacks, then the
// real request builder. No writer or device discovery is registered here.
#[cfg(unix)]
fn exercise_verified_local_alias() {
    use nibos_card_installer::image::PartitionSpan;
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("images");
    std::fs::create_dir(&real).unwrap();
    let alias = dir.path().join("images-link");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let name = "dslot-test-rg-ds-plus.img.xz";
    std::fs::write(
        real.join(name),
        b"controller fixture; not inspected image bytes",
    )
    .unwrap();
    let sums = dir.path().join("SHA256SUMS");
    for input in [
        real.join(name),
        alias.join(name),
        real.join("..").join("images").join(name),
    ] {
        let ui = AppWindow::new().unwrap();
        ui.set_image_path(input.to_string_lossy().into_owned().into());
        ui.set_sums_path(sums.to_string_lossy().into_owned().into());
        let target = target::Target {
            stable_path: dir.path().join("fixture-stable"),
            device_path: dir.path().join("fixture-target"),
            major_minor: "0:0".into(),
            diskseq: 1,
            size: 16_000_000_000,
            model: "fixture".into(),
            serial: "fixture".into(),
        };
        let state = Arc::new(Mutex::new(Selection {
            targets: vec![
                target::InventoryEntry {
                    device_path: target.device_path.clone(),
                    size: target.size,
                    model: target.model.clone(),
                    serial: target.serial.clone(),
                    target: Some(target),
                    unavailable_reason: String::new(),
                }
                .into(),
            ],
            ..Selection::default()
        }));
        let checked = CheckedImage {
            path: input.canonicalize().unwrap(),
            compressed_sha256: "a".repeat(64),
            raw_sha256: "b".repeat(64),
            raw_bytes: 4096,
            data_start: 8192,
            system_partitions: [PartitionSpan {
                start_lba: 1,
                end_lba: 2,
            }; 5],
            edition: Edition::DSlot,
            version: "test".into(),
        };
        accept_verified_image(
            &ui,
            &state,
            checked,
            sums.clone(),
            "Verified fixture".into(),
        );
        ui.set_target_index(0);
        assert!(
            request_from_selection(&ui, &state.lock().unwrap(), write::DataMode::Fresh).is_ok()
        );
        let remembered = state.lock().unwrap().targets[0].target.take();
        assert!(selected_write_request(&ui, &state, write::DataMode::Fresh).is_err());
        assert!(
            ui.get_image_ready(),
            "card selection errors must not invalidate the verified source"
        );
        assert!(
            state.try_lock().is_ok(),
            "card errors must release the selection lock"
        );
        state.lock().unwrap().targets[0].target = remembered;
        ui.set_image_path("/changed/dslot-test-rg-ds-plus.img.xz".into());
        assert!(
            request_from_selection(&ui, &state.lock().unwrap(), write::DataMode::Fresh).is_err()
        );
        ui.set_image_ready(true);
        assert!(selected_write_request(&ui, &state, write::DataMode::Fresh).is_err());
        assert!(
            !ui.get_image_ready(),
            "changed source paths must invalidate verification"
        );
        assert!(
            state.try_lock().is_ok(),
            "request failure must release the selection lock"
        );
    }
}

// Real view events with inert callbacks: no helper registration or native API.
fn exercise_explicit_helper_setup(window: &MinimalSoftwareWindow) {
    let ui = AppWindow::new().unwrap();
    assert!(!ui.get_helper_setup_visible());
    let checks = Rc::new(Cell::new(0));
    let requests = Rc::new(Cell::new(0));
    let calls = checks.clone();
    ui.on_check_helper_setup(move || calls.set(calls.get() + 1));
    let calls = requests.clone();
    ui.on_enable_helper(move || calls.set(calls.get() + 1));
    ui.set_helper_setup_visible(true);
    ui.set_step(2);
    ui.show().unwrap();
    ui.window().set_size(slint::PhysicalSize::new(860, 760));
    render(window, &ui);
    assert_eq!(
        (checks.get(), requests.get()),
        (0, 0),
        "render must not request setup"
    );
    click_element(&ui, "check-helper-button");
    assert_eq!((checks.get(), requests.get()), (1, 0));
    ui.set_busy(true);
    render(window, &ui);
    click_element(&ui, "check-helper-button");
    click_element(&ui, "enable-helper-button");
    assert_eq!(
        (checks.get(), requests.get()),
        (1, 0),
        "busy setup must be inert"
    );
    ui.set_busy(false);
    ui.set_helper_can_enable(false);
    render(window, &ui);
    click_element(&ui, "enable-helper-button");
    assert_eq!(
        requests.get(),
        0,
        "pending/unknown setup cannot be blindly retried"
    );
    click_element(&ui, "check-helper-button");
    assert_eq!(
        checks.get(),
        2,
        "status remains an independent explicit action"
    );
    ui.set_helper_can_enable(true);
    render(window, &ui);
    click_element(&ui, "enable-helper-button");
    assert_eq!(requests.get(), 1);
    ui.hide().unwrap();
}

#[test]
fn guided_pages_render_at_supported_window_sizes_without_card_access() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let clock = Rc::new(Cell::new(std::time::Duration::ZERO));
    let adapter = Rc::new(RefCell::new(window.clone()));
    slint::platform::set_platform(Box::new(RenderPlatform {
        window: adapter.clone(),
        clock: clock.clone(),
    }))
    .unwrap();
    #[cfg(unix)]
    exercise_verified_local_alias();
    exercise_release_filter();
    exercise_card_selection_invalidation();
    exercise_file_selection();
    let ui = AppWindow::new().unwrap();
    ui.set_image_details("Verified fixture: nibOS + DSlot • beta 3 • 6.77 GiB expanded".into());
    ui.set_targets(ModelRc::new(VecModel::from(vec![SharedString::from(
        "Example USB reader — 59.5 GiB — EXAMPLE-CARD — /dev/disk/by-id/usb-EXAMPLE",
    )])));
    ui.set_target_index(0);
    ui.set_target_eligible(true);
    ui.set_image_ready(true);
    ui.set_image_path("/local/dslot-1.0.0-beta3-rg-ds-plus.img.xz".into());
    ui.set_release_options(ModelRc::new(VecModel::from(vec![SharedString::from(
        "nibOS + DSlot · v1.0.0-beta3",
    )])));
    ui.set_release_index(0);
    ui.set_release_details(
        "v1.0.0-beta3 · 750.0 MiB download\ndslot-1.0.0-beta3-rg-ds-plus.img.xz".into(),
    );
    ui.set_step(3);
    ui.set_review_ack(true);
    ui.set_confirmation("ERASE".into());
    assert!(ui.get_can_write());
    ui.set_target_large(true);
    assert!(!ui.get_can_write());
    ui.set_large_target_ack(true);
    assert!(ui.get_can_write());
    ui.set_target_eligible(false);
    assert!(!ui.get_can_write());
    ui.set_target_eligible(true);
    ui.set_target_large(false);
    ui.set_large_target_ack(false);
    ui.set_busy(true);
    assert!(!ui.get_can_write());
    ui.set_busy(false);
    ui.set_image_ready(false);
    assert!(!ui.get_can_write());
    ui.set_image_ready(true);
    ui.set_target_index(-1);
    assert!(!ui.get_can_write());
    ui.set_target_index(5);
    assert!(!ui.get_can_write());
    ui.set_target_index(0);
    ui.set_review_ack(false);
    assert!(!ui.get_can_write());
    ui.set_review_ack(true);
    ui.set_confirmation("ERASE ".into());
    assert!(!ui.get_can_write());
    ui.set_confirmation("ERASE".into());
    ui.set_step(2);
    assert!(!ui.get_can_write());
    ui.set_review_ack(false);
    ui.set_confirmation("".into());
    let output = std::env::var_os("NIBOS_UX_SNAPSHOT_DIR").map(PathBuf::from);
    if let Some(path) = &output {
        std::fs::create_dir_all(path).unwrap();
    }
    ui.hide().unwrap();
    drop(ui);
    let documentation = std::env::var_os("NIBOS_UX_DOCUMENTATION").is_some();
    let sizes = if documentation {
        vec![(1000, 820)]
    } else {
        vec![(860, 760), (700, 620)]
    };
    for (width, default_height) in sizes {
        for index in 0..26 {
            // A new window/renderer makes each capture independent of prior scene caches.
            let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
            *adapter.borrow_mut() = window.clone();
            let ui = AppWindow::new().unwrap();
            ui.show().unwrap();
            let height = if documentation {
                match index {
                    7 => 1180,
                    13 => 1100,
                    10 | 24 | 25 => 1000,
                    _ => default_height,
                }
            } else {
                default_height
            };
            ui.window()
                .set_size(slint::PhysicalSize::new(width, height));
            let step = match index {
                7 | 11 | 24 | 25 => 2,
                8 | 9 | 13 | 14 | 15 | 16 | 17 | 18 | 23 => 1,
                12 => 0,
                19..=22 => 4,
                10 => 3,
                _ => index.min(4),
            };
            ui.set_step(step);
            ui.set_write_succeeded(matches!(index, 4 | 20..=22));
            ui.set_eject_available(matches!(index, 4 | 20..=22));
            if index == 20 {
                finish_eject(&ui, Ok(()));
            }
            if index == 21 {
                finish_eject(
                    &ui,
                    Err(anyhow::anyhow!("Example: reader in use (simulated)")),
                );
            }
            ui.set_ejecting(index == 22);
            if index == 22 {
                ui.set_eject_status("Safely ejecting the written card. Keep it connected until confirmation. (simulated)".into());
            }
            ui.set_edition_index(if index == 12 { 1 } else { 0 });
            ui.set_use_current_release(index != 13 && index != 16);
            ui.set_local_image(index == 13);
            ui.set_image_path("/example/images/dslot-1.0.0-beta3-rg-ds-plus.img.xz".into());
            ui.set_sums_path("/example/images/SHA256SUMS".into());
            ui.set_backup_path("/example/backups/tf1.img.xz".into());
            ui.set_wifi_ssid(if index == 7 { "Example Wi-Fi" } else { "" }.into());
            ui.set_wifi_password(if index == 7 { "example-only" } else { "" }.into());
            ui.set_image_details(
                "Verified example: nibOS + DSlot • beta 3 • 6.77 GiB expanded".into(),
            );
            ui.set_release_options(ModelRc::new(VecModel::from(vec![
                SharedString::from("nibOS + DSlot · v1.0.0-beta3"),
                SharedString::from("nibOS + DSlot · v1.0.0-beta2"),
            ])));
            ui.set_release_index(if index == 16 { 1 } else { 0 });
            if index == 17 {
                ui.set_release_options(ModelRc::new(VecModel::from(Vec::<SharedString>::new())));
                ui.set_release_index(-1);
            }
            ui.set_release_details(
                if index == 16 {
                    "v1.0.0-beta2 · 300.0 MiB download\ndslot-1.0.0-beta2-rg-ds-plus.img.xz"
                } else {
                    "v1.0.0-beta3 · 300.0 MiB download\ndslot-1.0.0-beta3-rg-ds-plus.img.xz"
                }
                .into(),
            );
            ui.set_busy(matches!(
                index,
                6 | 8 | 9 | 14 | 17 | 18 | 19 | 22 | 23 | 24 | 25
            ));
            ui.set_image_ready(!matches!(index, 8 | 9 | 13 | 14 | 15 | 16 | 17 | 18 | 23));
            ui.set_target_large(index == 10 || index == 11);
            ui.set_target_eligible(index != 11);
            ui.set_large_target_ack(false);
            let label = match index {
                10 => "Example USB card — 119.2 GiB — EXAMPLE-LARGE-CARD",
                11 => {
                    "Example USB data disk — 5589.0 GiB [Unavailable: mounted or in use; stable identity unavailable]"
                }
                _ => "Example USB reader — 59.5 GiB — EXAMPLE-CARD — /dev/disk/by-id/usb-EXAMPLE",
            };
            ui.set_targets(ModelRc::new(VecModel::from(vec![SharedString::from(
                label,
            )])));
            ui.set_target_index(0);
            ui.set_target_details(if index == 11 { "Mounted or in use; stable identity unavailable. This device cannot be used for writing." } else { "Example device selected." }.into());
            ui.set_download_progress(0.5);
            ui.set_download_indeterminate(matches!(index, 9 | 17 | 18));
            ui.set_image_activity(match index {
                9 => "Decompressing and hashing image: 3.50 GiB checked. This can take a few minutes.",
                14 => "Checking compressed-file checksum: 150.0 / 300.0 MiB",
                17 => "Loading available official images…",
                18 => "Checking RG DS+ partition layout…",
                _ => "Downloading: 150.0 / 300.0 MiB (50%)",
            }.into());
            ui.set_cancel_available(index == 6);
            ui.set_show_setup(index == 7);
            ui.set_show_backup(matches!(index, 7 | 24 | 25));
            ui.set_work_active(matches!(index, 8 | 9 | 14 | 18 | 23..=25));
            ui.set_work_stopping(index == 23 || index == 25);
            ui.set_work_cancel_available(ui.get_work_active() && !ui.get_work_stopping());
            ui.set_elapsed_seconds(42);
            if ui.get_work_active() || matches!(index, 6 | 19) {
                ui.set_operation_details(
                    match index {
                        9 => "Expanded verification · 3584.0 MiB · 210.0 MiB/s",
                        14 => "Compressed checksum · 150.0 / 300.0 MiB · 250.0 MiB/s",
                        24 | 25 => {
                            "Reading and compressing card · 30720.0 / 60928.0 MiB · 18.0 MiB/s"
                        }
                        6 | 19 => "writing · 3584.0 / 6930.0 MiB · 20.0 MiB/s",
                        _ => "Downloading · 150.0 / 300.0 MiB · 5.0 MiB/s",
                    }
                    .into(),
                );
            }
            ui.set_progress_value(0.5);
            ui.set_status(
                match index {
                    23 => "Stopping download; waiting for temporary-file cleanup (simulated).",
                    24 => "Reading and compressing card (simulated).",
                    25 => "Stopping backup; keep the card connected until the helper exits (simulated).",
                    4 => "Example result: image and setup readback complete (simulated)",
                    5 => "Example failure: readback differs from the image (simulated)",
                    6 => "Example progress: writing image — 50% (simulated)",
                    8 => "Example: downloading selected release",
                    9 => "Example: verifying expanded image",
                    14 => "Example: checking compressed checksum",
                    15 => "Example error: download failed; retry the selected image.",
                    17 => "Example: looking up official releases",
                    18 => "Example: validating partition layout",
                    19 => "Example: stopping writer; wait for cleanup. Card may be incomplete (simulated).",
                    _ => "Ready",
                }
                .into(),
            );
            // Start then settle transitions before capturing stable widget colors.
            render(&window, &ui);
            clock.set(clock.get() + std::time::Duration::from_secs(1));
            slint::platform::update_timers_and_animations();
            ui.window().request_redraw();
            let mut pixels = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(width, height);
            assert!(window.draw_if_needed(|renderer| {
                renderer.render(pixels.make_mut_slice(), width as usize);
            }));
            assert!(
                pixels.as_slice().windows(2).any(|p| p[0] != p[1]),
                "empty screen at step {step}"
            );
            if let Some(path) = &output {
                let mut file =
                    std::fs::File::create(path.join(format!("step-{index}-{width}.ppm"))).unwrap();
                write!(file, "P6\n{width} {height}\n255\n").unwrap();
                file.write_all(pixels.as_bytes()).unwrap();
            }
            ui.hide().unwrap();
        }
    }
    *adapter.borrow_mut() = window.clone();
    for width in [860, 1000] {
        exercise_navigation(&window, width);
    }
    exercise_eject_result(&window);
    exercise_work_cancellation(&window);
    exercise_explicit_helper_setup(&window);
}
