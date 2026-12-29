//! Read-only development runner for the exact library API used by the app.
//! Hosted in the GUI-free package to exclude app dev-dependencies, not as a
//! command accepted by the installed helper.
//! No selected device, input path, elevation or destructive operation.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os().len() != 1 {
        return Err("system-protection runner accepts no arguments".into());
    }
    let report = nibos_card_installer::platform::topology_source::system_protection_report(
        &nibos_card_installer::cancel::Token::default(),
    )
    .map_err(|_| "system backing could not be established; provider diagnostics withheld")?;
    println!("{report}");
    Ok(())
}
