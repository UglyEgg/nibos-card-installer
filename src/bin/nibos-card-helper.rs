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
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    anyhow::ensure!(args.len() == 1, "unexpected native helper arguments");
    match args[0].to_str() {
        Some("--native-bootstrap-version") => {
            println!("{{\"native_bootstrap_protocol\":1,\"physical_operations_available\":false}}");
            Ok(())
        }
        Some("--native-service") => nibos_card_installer::platform::native_bootstrap::serve(),
        _ => anyhow::bail!("unsupported native helper operation; card operations remain disabled"),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("This Linux host component is unavailable on this platform")
}
