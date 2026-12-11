#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(windows)]
fn main() -> std::io::Result<()> {
    nibos_card_installer::platform::windows_helper_entry::run()
}
#[cfg(target_os = "macos")]
fn main() -> std::io::Result<()> {
    nibos_card_installer::platform::macos_helper_entry::run()
}
#[cfg(not(any(windows, target_os = "macos")))]
fn main() -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "this native helper requires macOS or Windows; Linux uses its existing host component",
    ))
}
