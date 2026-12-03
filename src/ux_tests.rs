//! Render the actual compiled UI without starting discovery, authorization or a writer.
use super::*;
use slint::ComponentHandle;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter};
use std::rc::Rc;

struct RenderPlatform(Rc<MinimalSoftwareWindow>);
impl Platform for RenderPlatform {
    fn create_window_adapter(
        &self,
    ) -> std::result::Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

#[test]
fn guided_pages_render_at_supported_window_sizes_without_card_access() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(RenderPlatform(window.clone()))).unwrap();
    let ui = AppWindow::new().unwrap();
    ui.set_image_details("Verified fixture: nibOS + DSlot • beta 3 • 6.77 GiB expanded".into());
    ui.set_targets(ModelRc::new(VecModel::from(vec![SharedString::from(
        "Fixture USB reader — 59.5 GiB — TEST-CARD — /dev/disk/by-id/fixture",
    )])));
    ui.set_target_index(0);
    ui.set_image_ready(true);
    ui.set_image_path("/local/dslot-1.0.0-beta3-rg-ds-plus.img.xz".into());
    ui.set_step(3);
    ui.set_review_ack(true);
    ui.set_confirmation("ERASE".into());
    assert!(ui.get_can_write());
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
        for index in 0..8 {
            let step = if index == 7 { 2 } else { index.min(4) };
            ui.set_step(step);
            ui.set_write_succeeded(index == 4);
            ui.set_busy(index == 6);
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
