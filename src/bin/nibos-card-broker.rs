//! Unprivileged host bridge, activated on the user's session bus.
fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let action = args.next();
    anyhow::ensure!(args.next().is_none(), "unexpected broker arguments");
    match action.as_deref() {
        None => nibos_card_installer::broker::serve(),
        Some("--protocol-version") => {
            println!("{}", nibos_card_installer::helper::PROTOCOL_VERSION);
            Ok(())
        }
        _ => anyhow::bail!("unsupported host broker operation"),
    }
}
