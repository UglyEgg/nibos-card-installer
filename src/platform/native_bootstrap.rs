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
impl Report {
    /// Setup state is presentation data, never permission to access a card.
    pub fn state(&self) -> State {
        self.state
    }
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
    fn nibos_macos_service_register(completion: *mut u32) -> i32;
    fn nibos_macos_service_registration_preflight() -> i32;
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

#[derive(Serialize)]
pub struct RegistrationPreflight {
    protected_setup_source_verified: bool,
    registration_requested: bool,
    service_management_queried: bool,
    physical_operations_available: bool,
}
/// Read-only source check; does not query Service Management or request setup.
pub fn registration_preflight() -> Result<RegistrationPreflight> {
    #[cfg(target_os = "macos")]
    {
        super::ensure_unprivileged_gui()?;
        // SAFETY: no-argument metadata/code check with explicit native cleanup.
        let code = unsafe { nibos_macos_service_registration_preflight() };
        anyhow::ensure!(
            code == 0,
            "protected helper setup source check failed ({code})"
        );
        Ok(RegistrationPreflight {
            protected_setup_source_verified: true,
            registration_requested: false,
            service_management_queried: false,
            physical_operations_available: false,
        })
    }
    #[cfg(not(target_os = "macos"))]
    bail!("managed helper registration preflight requires macOS 13 or later")
}

#[cfg(any(target_os = "macos", test))]
fn registration_result(
    code: i32,
    completion: u32,
    query: impl FnOnce() -> Result<Report>,
) -> Result<Report> {
    // Native classes: rejected source=0, checked call/cleanup=1, uncertain
    // call/cleanup=2. No observed state can override a rejected/unknown call.
    anyhow::ensure!(
        completion == 1,
        "managed helper setup source or cleanup was not verified ({code}, {completion}); inspect installation before retrying"
    );
    let mut report = query()?;
    anyhow::ensure!(
        code == 0 || matches!(report.state, State::Enabled | State::ApprovalRequired),
        "managed helper registration did not complete ({code}); check app installation and System Settings approval"
    );
    report.registration_code = Some(code);
    Ok(report)
}

/// Explicit setup actions only; never invoked by inventory, status or GUI startup.
pub fn register() -> Result<Report> {
    #[cfg(target_os = "macos")]
    {
        super::ensure_unprivileged_gui()?;
        let mut completion = 0;
        // SAFETY: fixed service/plist and one initialized writable classification
        // output. No caller pathname, command or environment reaches setup.
        let code = unsafe { nibos_macos_service_register(&mut completion) };
        registration_result(code, completion, status)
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
    fn rejected_or_unknown_setup_cannot_query_or_borrow_an_enabled_service_state() {
        for completion in [0, 2, 3, u32::MAX] {
            for code in [0, 5, 13] {
                let result = registration_result(code, completion, || {
                    panic!("rejected setup queried service status")
                });
                assert!(result.is_err());
            }
        }
        let pending = registration_result(5, 1, || {
            Ok(Report {
                native_bootstrap_protocol: 1,
                state: State::ApprovalRequired,
                physical_operations_available: false,
                registration_code: None,
            })
        })
        .unwrap();
        assert_eq!(pending.registration_code, Some(5));
        assert_eq!(pending.state, State::ApprovalRequired);
        assert!(
            registration_result(5, 1, || Ok(Report {
                native_bootstrap_protocol: 1,
                state: State::NotRegistered,
                physical_operations_available: false,
                registration_code: None,
            }))
            .is_err()
        );
    }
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
        assert!(registration_preflight().is_err());
    }
}
