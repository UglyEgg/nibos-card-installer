//! macOS managed-helper bootstrap. No file, device or operation capability is exposed.
use anyhow::{Result, bail};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    NotRegistered,
    Enabled,
    ApprovalRequired,
    NotFound,
}
#[derive(Serialize)]
pub struct Report {
    native_bootstrap_protocol: u32,
    state: State,
    physical_operations_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    registration_code: Option<i32>,
}
#[cfg(any(target_os = "macos", test))]
fn state(code: i32) -> Result<State> {
    match code {
        0 => Ok(State::NotRegistered),
        1 => Ok(State::Enabled),
        2 => Ok(State::ApprovalRequired),
        3 => Ok(State::NotFound),
        _ => bail!("managed helper status unavailable; a matching macOS app bundle is required"),
    }
}
#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn nibos_macos_service_status() -> i32;
    fn nibos_macos_service_register() -> i32;
    fn nibos_macos_service_unregister() -> i32;
    fn nibos_macos_service_probe(nonce: *const u64, uid: *mut u32) -> i32;
    fn nibos_macos_service_authenticated_probe(nonce: *const u64, uid: *mut u32) -> i32;
}

pub fn status() -> Result<Report> {
    #[cfg(target_os = "macos")]
    {
        super::ensure_unprivileged_gui()?;
        // SAFETY: fixed no-argument bridge; the bridge checks bundle identity before querying.
        let state = state(unsafe { nibos_macos_service_status() })?;
        Ok(Report {
            native_bootstrap_protocol: 1,
            state,
            physical_operations_available: false,
            registration_code: None,
        })
    }
    #[cfg(not(target_os = "macos"))]
    bail!("managed helper bootstrap requires macOS 13 or later")
}

/// Explicit setup actions only; never invoked by inventory, status or GUI startup.
pub fn register() -> Result<Report> {
    #[cfg(target_os = "macos")]
    {
        super::ensure_unprivileged_gui()?;
        // SAFETY: fixed service and plist; no caller pathname, command or environment input.
        let code = unsafe { nibos_macos_service_register() };
        let mut report = status()?;
        anyhow::ensure!(
            code == 0 || matches!(report.state, State::Enabled | State::ApprovalRequired),
            "managed helper registration did not complete ({code}); check app installation and System Settings approval"
        );
        report.registration_code = Some(code);
        Ok(report)
    }
    #[cfg(not(target_os = "macos"))]
    bail!("managed helper registration requires macOS 13 or later")
}
pub fn unregister() -> Result<Report> {
    #[cfg(target_os = "macos")]
    {
        super::ensure_unprivileged_gui()?;
        // SAFETY: only the fixed app-associated service can be unregistered.
        let code = unsafe { nibos_macos_service_unregister() };
        anyhow::ensure!(code == 0, "managed helper unregistration failed ({code})");
        status()
    }
    #[cfg(not(target_os = "macos"))]
    bail!("managed helper unregistration requires macOS 13 or later")
}

#[derive(Serialize)]
pub struct Probe {
    native_bootstrap_protocol: u32,
    kernel_peer_uid: u32,
    physical_operations_available: bool,
}
#[cfg(target_os = "macos")]
fn probe_uid(authenticated: bool) -> Result<u32> {
    super::ensure_unprivileged_gui()?;
    let mut nonce = [0_u64; 4];
    // SAFETY: fixed 32-byte writable buffer, below getentropy's 256-byte maximum.
    anyhow::ensure!(
        unsafe { libc::getentropy(nonce.as_mut_ptr().cast(), 32) } == 0,
        "cannot generate helper probe nonce"
    );
    let mut uid = u32::MAX;
    // SAFETY: live exact-size buffers. Native callbacks never capture their pointers.
    let code = unsafe {
        if authenticated {
            nibos_macos_service_authenticated_probe(nonce.as_ptr(), &mut uid)
        } else {
            nibos_macos_service_probe(nonce.as_ptr(), &mut uid)
        }
    };
    anyhow::ensure!(
        code == 0 && uid == 0,
        "managed helper peer probe failed ({code})"
    );
    Ok(uid)
}
pub fn probe() -> Result<Probe> {
    #[cfg(target_os = "macos")]
    {
        Ok(Probe {
            native_bootstrap_protocol: 1,
            kernel_peer_uid: probe_uid(false)?,
            physical_operations_available: false,
        })
    }
    #[cfg(not(target_os = "macos"))]
    bail!("managed helper probe requires macOS 13 or later")
}
#[derive(Serialize)]
pub struct AuthenticatedProbe {
    native_bootstrap_protocol: u32,
    kernel_peer_uid: u32,
    code_identity_verified: bool,
    physical_operations_available: bool,
}
/// Fixed read-only handshake, never registration, authorization or card authority.
pub fn authenticated_probe() -> Result<AuthenticatedProbe> {
    #[cfg(target_os = "macos")]
    {
        Ok(AuthenticatedProbe {
            native_bootstrap_protocol: 1,
            kernel_peer_uid: probe_uid(true)?,
            code_identity_verified: true,
            physical_operations_available: false,
        })
    }
    #[cfg(not(target_os = "macos"))]
    bail!("authenticated helper probe requires macOS 13 or later")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_known_registration_states_are_accepted_and_none_is_card_authority() {
        for code in 0..4 {
            let report = Report {
                native_bootstrap_protocol: 1,
                state: state(code).unwrap(),
                physical_operations_available: false,
                registration_code: None,
            };
            let value = serde_json::to_value(report).unwrap();
            assert_eq!(value["physical_operations_available"], false);
        }
        for code in [-1, 4, i32::MIN, i32::MAX] {
            assert!(state(code).is_err());
        }
    }
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn unsupported_platforms_do_not_register_or_launch_anything() {
        assert!(status().is_err());
        assert!(register().is_err());
        assert!(unregister().is_err());
        assert!(probe().is_err());
        assert!(authenticated_probe().is_err());
    }
}
