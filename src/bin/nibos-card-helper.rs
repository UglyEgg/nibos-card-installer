//! Installed native helper: no window or arbitrary command dispatcher.
use anyhow::{Result, bail, ensure};
use nibos_card_installer::helper;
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
