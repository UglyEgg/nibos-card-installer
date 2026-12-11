#![cfg_attr(windows, windows_subsystem = "windows")]
//! Installed native helper: no window or arbitrary command dispatcher.
#[cfg(target_os = "linux")]
use anyhow::{Result, bail, ensure};
#[cfg(target_os = "linux")]
use nibos_card_installer::helper;
#[cfg(target_os = "linux")]
fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let action = args.next();
    ensure!(args.next().is_none(), "unexpected helper arguments");
    match action.as_deref() {
        Some("--protocol-version") => {
            println!("{}", helper::PROTOCOL_VERSION);
            Ok(())
        }
        Some("--write-helper-stdin") => helper::run_stdin(true),
        Some("--backup-helper-stdin") => helper::run_stdin(false),
        _ => bail!("unsupported card helper operation"),
    }
}

#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    nibos_card_installer::platform::macos_helper_entry::run()?;
    Ok(())
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    nibos_card_installer::platform::windows_helper_entry::run()?;
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("This Linux host component is unavailable on this platform")
}
