//! Render the actual compiled UI without starting discovery, authorization or a writer.
use super::*;
use slint::ComponentHandle;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter};
use std::{cell::Cell, rc::Rc};

struct RenderPlatform(Rc<MinimalSoftwareWindow>);
impl Platform for RenderPlatform {
    fn create_window_adapter(
        &self,
    ) -> std::result::Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

fn click(ui: &AppWindow, x: f32, y: f32) {
    use slint::platform::{PointerEventButton, WindowEvent};
    let position = slint::LogicalPosition::new(x, y);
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
fn exercise_navigation(window: &MinimalSoftwareWindow) {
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
    ui.window().set_size(slint::PhysicalSize::new(860, 760));
    ui.window()
        .dispatch_event(slint::platform::WindowEvent::WindowActiveChanged(true));
    render(window, &ui);
    click(&ui, 785.0, 708.0);
    assert_eq!(ui.get_step(), 1);
    render(window, &ui);
    click(&ui, 785.0, 708.0);
    assert_eq!(ui.get_step(), 1, "unverified image must block Continue");
    // Stand in for a successful image service; no download is made.
    ui.set_image_ready(true);
    render(window, &ui);
    click(&ui, 785.0, 708.0);
    assert_eq!(ui.get_step(), 2);
    render(window, &ui);
    click(&ui, 785.0, 708.0);
    assert_eq!(ui.get_step(), 2, "missing destination must block Continue");
    ui.set_targets(ModelRc::new(VecModel::from(vec![SharedString::from(
        "Fixture card",
    )])));
    ui.set_target_index(0);
    ui.set_target_eligible(true);
    render(window, &ui);
    click(&ui, 785.0, 708.0);
    assert_eq!(ui.get_step(), 3);
    render(window, &ui);
    click(&ui, 430.0, 547.0);
    assert_eq!(writes.get(), 0);
    click(&ui, 52.0, 427.0);
    assert!(ui.get_review_ack());
    click(&ui, 240.0, 499.0);
    type_text(&ui, "ERAS");
    assert_eq!(ui.get_confirmation().as_str(), "ERAS");
    click(&ui, 430.0, 547.0);
    assert_eq!(
        writes.get(),
        0,
        "partial confirmation must not activate write"
    );
    click(&ui, 240.0, 499.0);
    type_text(&ui, "E");
    assert!(ui.get_can_write());
    ui.set_busy(true);
    render(window, &ui);
    click(&ui, 430.0, 547.0);
    assert_eq!(writes.get(), 0, "busy write must not reactivate");
    ui.set_busy(false);
    render(window, &ui);
    click(&ui, 430.0, 547.0);
    assert_eq!(writes.get(), 1, "reviewed action must reach its callback");
    // Back must invalidate the typed authorization even if the card is unchanged.
    click(&ui, 60.0, 708.0);
    assert_eq!(ui.get_step(), 2);
    assert_eq!(ui.get_confirmation().as_str(), "");
    render(window, &ui);
    click(&ui, 785.0, 708.0);
    assert_eq!(ui.get_step(), 3);
    assert!(!ui.get_can_write());
    // A failed operation requires a new selection; retry itself must not write.
    ui.set_step(4);
    ui.set_write_succeeded(false);
    render(window, &ui);
    click(&ui, 430.0, 280.0);
    assert_eq!(ui.get_step(), 2);
    assert_eq!(ui.get_target_index(), -1);
    assert!(!ui.get_review_ack());
    assert_eq!(refreshes.get(), 1);
    assert_eq!(writes.get(), 1);
    ui.hide().unwrap();
}

#[test]
fn guided_pages_render_at_supported_window_sizes_without_card_access() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(RenderPlatform(window.clone()))).unwrap();
    exercise_navigation(&window);
    let ui = AppWindow::new().unwrap();
    ui.set_image_details("Verified fixture: nibOS + DSlot • beta 3 • 6.77 GiB expanded".into());
    ui.set_targets(ModelRc::new(VecModel::from(vec![SharedString::from(
        "Fixture USB reader — 59.5 GiB — TEST-CARD — /dev/disk/by-id/fixture",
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
    ui.show().unwrap();
    for (width, height) in [(860, 760), (700, 620)] {
        ui.window()
            .set_size(slint::PhysicalSize::new(width, height));
        for index in 0..12 {
            let step = match index {
                7 | 11 => 2,
                8 | 9 => 1,
                10 => 3,
                _ => index.min(4),
            };
            ui.set_step(step);
            ui.set_write_succeeded(index == 4);
            ui.set_busy(index == 6 || index == 8 || index == 9);
            ui.set_image_ready(index != 8 && index != 9);
            ui.set_target_large(index == 10 || index == 11);
            ui.set_target_eligible(index != 11);
            ui.set_large_target_ack(false);
            let label = match index {
                10 => "Fixture USB card — 119.2 GiB — LARGE-TEST-CARD",
                11 => {
                    "Fixture USB data disk — 5589.0 GiB [Unavailable: mounted or in use; stable identity unavailable]"
                }
                _ => "Fixture USB reader — 59.5 GiB — TEST-CARD — /dev/disk/by-id/fixture",
            };
            ui.set_targets(ModelRc::new(VecModel::from(vec![SharedString::from(
                label,
            )])));
            ui.set_target_details(if index == 11 { "Mounted or in use; stable identity unavailable. This device cannot be used for writing." } else { "Fixture device selected." }.into());
            ui.set_download_progress(0.5);
            ui.set_download_indeterminate(index == 9);
            ui.set_image_activity(
                if index == 9 {
                    "Verifying checksum, expanded image and RG DS+ layout…"
                } else {
                    "Downloading: 375.0 / 750.0 MiB (50%)"
                }
                .into(),
            );
            ui.set_cancel_available(index == 6);
            ui.set_show_setup(index == 7);
            ui.set_show_backup(index == 7);
            ui.set_progress_value(0.5);
            ui.set_status(
                match index {
                    4 => "Fixture: image and setup readback complete",
                    5 => "Fixture: readback differs from the image",
                    6 => "Fixture: writing image — 50%",
                    _ => "Ready",
                }
                .into(),
            );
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
        }
    }
}
