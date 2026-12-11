#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(windows)]
#[path = "../../../src/platform/windows_helper_entry.rs"]
mod entry;
#[cfg(target_os = "macos")]
#[path = "../../../src/platform/macos_helper_entry.rs"]
mod entry;

#[cfg(any(windows, target_os = "macos"))]
fn main() -> std::io::Result<()> {
    entry::run()
}
#[cfg(not(any(windows, target_os = "macos")))]
fn main() -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "this native helper requires macOS or Windows; Linux uses its existing host component",
    ))
}

#[cfg(windows)]
#[path = "../../../src/platform/windows_bootstrap_gate.rs"]
pub mod windows_bootstrap_gate;
