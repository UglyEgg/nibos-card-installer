//! Minimal Windows helper entry points. No card operations or arbitrary dispatcher.
use std::{
    io, mem,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
};
use windows_sys::Win32::{
    Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

pub fn is_elevated() -> io::Result<bool> {
    let mut raw = ptr::null_mut();
    // SAFETY: current-process pseudo handle; successful query returns one owned token.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut value = TOKEN_ELEVATION::default();
    let mut returned = 0;
    // SAFETY: live token and exactly sized initialized native output.
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenElevation,
            (&mut value as *mut TOKEN_ELEVATION).cast(),
            mem::size_of_val(&value) as u32,
            &mut returned,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if returned as usize != mem::size_of_val(&value) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected elevation response length",
        ));
    }
    Ok(value.TokenIsElevated != 0)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Version,
    ElevationCheck(String),
    Control(String, u32, u64),
    Install(String, u32, u64),
}
pub(crate) fn mode(args: &[std::ffi::OsString]) -> io::Result<Mode> {
    if args.len() == 1 && args[0] == "--native-bootstrap-version" {
        return Ok(Mode::Version);
    }
    if args.len() == 2
        && args[0] == "--native-elevation-check"
        && let Some(nonce) = args[1].to_str()
        && nonce.len() == 64
        && nonce
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Ok(Mode::ElevationCheck(nonce.into()));
    }
    if args.len() == 4
        && matches!(
            args[0].to_str(),
            Some("--native-control" | "--native-install")
        )
        && let (Some(nonce), Some(pid)) = (args[1].to_str(), args[2].to_str())
        && nonce.len() == 64
        && nonce
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        && let Ok(pid) = pid.parse::<u32>()
        && pid != 0
        && let Some(created) = args[3].to_str()
        && let Ok(created) = created.parse::<u64>()
        && created != 0
    {
        return Ok(if args[0] == "--native-install" {
            Mode::Install(nonce.into(), pid, created)
        } else {
            Mode::Control(nonce.into(), pid, created)
        });
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "unsupported native helper operation; card operations remain disabled",
    ))
}
pub(crate) fn version(install: bool) {
    println!(
        "{}",
        serde_json::json!({"kind":"nibos-native-helper","version":env!("CARGO_PKG_VERSION"),"native_bootstrap_protocol":1,
        "physical_operations_available":install,"crt_static":cfg!(target_feature="crt-static"),
        "native_control_protocol":1,"native_install_protocol":install.then_some(2)})
    );
}
pub fn run() -> io::Result<()> {
    match mode(&std::env::args_os().skip(1).collect::<Vec<_>>())? {
        Mode::Version => {
            version(false);
            Ok(())
        }
        Mode::Install(nonce, pid, created) => {
            drop((nonce, pid, created));
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "card installation requires the isolated native helper",
            ))
        }
        Mode::Control(nonce, pid, created) => {
            require_elevated_build()?;
            super::windows_control::serve(&nonce, pid, created)
                .map_err(|e| io::Error::other(format!("{e:#}")))
        }
        Mode::ElevationCheck(nonce) => {
            require_elevated_build()?;
            // Hold the process image live until its controller verifies and releases it.
            // This gate is not an operation request or authorization capability.
            super::windows_bootstrap_gate::wait(&nonce)
        }
    }
}
pub(crate) fn require_elevated_build() -> io::Result<()> {
    if !cfg!(target_feature = "crt-static") {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "elevated helper requires the static CRT build",
        ));
    }
    if !is_elevated()? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "native helper is not elevated",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_fixed_argumentless_bootstrap_operations_exist() {
        assert_eq!(
            mode(&["--native-bootstrap-version".into()]).unwrap(),
            Mode::Version
        );
        assert_eq!(
            mode(&["--native-elevation-check".into(), "a".repeat(64).into()]).unwrap(),
            Mode::ElevationCheck("a".repeat(64))
        );
        for args in [
            vec![],
            vec!["--write".into()],
            vec!["--native-elevation-check".into(), "extra".into()],
        ] {
            assert!(mode(&args).is_err());
        }
    }
    #[test]
    fn current_process_elevation_is_observed_without_a_dialog_or_mutation() {
        assert!(is_elevated().is_ok());
    }
}
