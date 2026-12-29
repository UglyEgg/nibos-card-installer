//! Explicit one-shot UAC bootstrap probe. No paths or operations arrive from a client.
use super::windows_helper_trust::InstalledHelper;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    io, mem,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::Command,
    ptr,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_CANCELLED, STILL_ACTIVE},
    System::{
        Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize},
        SystemInformation::GetSystemWindowsDirectoryW,
        Threading::{CREATE_NO_WINDOW, GetCurrentProcessId, GetExitCodeProcess, GetProcessId},
    },
    UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
        ShellExecuteExW,
    },
};

fn wide(path: &Path) -> Result<Vec<u16>> {
    let mut value: Vec<_> = path.as_os_str().encode_wide().collect();
    ensure!(!value.contains(&0), "invalid installed helper path");
    value.push(0);
    Ok(value)
}
fn system_windows_directory() -> Result<OsString> {
    let mut value = vec![0; 32768];
    // SAFETY: writable bounded path buffer; native API selects the system directory.
    let length =
        unsafe { GetSystemWindowsDirectoryW(value.as_mut_ptr(), value.len() as u32) } as usize;
    ensure!(
        length > 0 && length < value.len(),
        "cannot resolve system Windows directory"
    );
    Ok(OsString::from_wide(&value[..length]))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HelperVersion {
    kind: String,
    native_bootstrap_protocol: u32,
    physical_operations_available: bool,
    crt_static: bool,
    #[serde(default)]
    native_control_protocol: Option<u32>,
    #[serde(default)]
    native_install_protocol: Option<u32>,
}
fn check_version(data: &[u8]) -> Result<()> {
    ensure!(data.len() <= 4096, "helper version output exceeds bound");
    let version: HelperVersion =
        serde_json::from_slice(data).context("invalid native helper version")?;
    ensure!(
        version.kind == "nibos-native-helper"
            && version.native_bootstrap_protocol == 1
            && version.physical_operations_available
                == (version.native_install_protocol == Some(2))
            && matches!(version.native_install_protocol, None | Some(2))
            && version.crt_static,
        "install the matching static-CRT native bootstrap helper"
    );
    Ok(())
}

struct Launched {
    process: OwnedHandle,
    // Retain the executable's no-write/delete-sharing claim through the entire child lifetime.
    executable: InstalledHelper,
    gate: Option<super::windows_bootstrap_gate::Controller>,
    control: Option<super::windows_control::Listener>,
    image_verified: bool,
}
impl Launched {
    fn start(
        mut executable: InstalledHelper,
        control: Option<super::windows_control::Listener>,
        installation: bool,
    ) -> Result<Self> {
        // This function runs on a fresh dedicated STA thread; it inherits no caller COM state.
        let status = unsafe {
            CoInitializeEx(
                ptr::null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            )
        };
        ensure!(
            status >= 0,
            "cannot initialize helper authorization thread ({status:#x})"
        );
        struct Apartment;
        impl Drop for Apartment {
            fn drop(&mut self) {
                unsafe {
                    CoUninitialize();
                }
            }
        }
        let _apartment = Apartment;
        let path = executable.checked_path()?.to_path_buf();
        let name = wide(&path)?;
        let directory = wide(
            path.parent()
                .context("helper installation has no directory")?,
        )?;
        let verb: Vec<_> = "runas\0".encode_utf16().collect();
        ensure!(
            !installation || control.is_some(),
            "installation requires a private control listener"
        );
        let gate = if control.is_none() {
            Some(super::windows_bootstrap_gate::Controller::new()?)
        } else {
            None
        };
        let arguments = if let Some(listener) = &control {
            let controller = unsafe {
                std::os::windows::io::BorrowedHandle::borrow_raw(
                    windows_sys::Win32::System::Threading::GetCurrentProcess(),
                )
            };
            format!(
                "{} {} {} {}\0",
                if installation {
                    "--native-install"
                } else {
                    "--native-control"
                },
                listener.nonce(),
                unsafe { GetCurrentProcessId() },
                super::windows_control::creation_time(controller)?
            )
        } else {
            format!(
                "--native-elevation-check {}\0",
                gate.as_ref().context("missing bootstrap gate")?.nonce()
            )
        };
        let arguments: Vec<_> = arguments.encode_utf16().collect();
        let mut info = SHELLEXECUTEINFOW {
            cbSize: mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: verb.as_ptr(),
            lpFile: name.as_ptr(),
            lpParameters: arguments.as_ptr(),
            lpDirectory: directory.as_ptr(),
            nShow: 0,
            ..Default::default()
        };
        // SAFETY: every string stays live through the synchronous native request; no shell text is built.
        if unsafe { ShellExecuteExW(&mut info) } == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
                return Err(anyhow::Error::new(crate::cancel::Cancelled)
                    .context(format!("Windows authorization canceled: {error}")));
            }
            return Err(error).context("start the fixed native helper");
        }
        ensure!(
            !info.hProcess.is_null(),
            "authorization returned no process handle; outcome unavailable"
        );
        let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
        Ok(Self {
            process,
            executable,
            gate,
            control,
            image_verified: false,
        })
    }
    fn wait(mut self) -> Result<()> {
        // Even an identity rejection must still observe the returned child to exit.
        // Never terminate an unverified process or release the executable claim early.
        let identity = self.verify_image();
        let release = self.gate.as_ref().map(|g| g.release()).transpose();
        drop(self.control.take()); // EOF stops a failed or abandoned control proof.
        let completion = self.wait_for_exit();
        // Still reap/observe the child if release failed; a failure is never success.
        release?;
        match (identity, completion) {
            (Ok(()), Ok(())) => self.executable.revalidate(),
            (Err(identity), Err(completion)) => {
                Err(identity.context(format!("child completion also failed: {completion:#}")))
            }
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }
    fn verify_image(&mut self) -> Result<()> {
        if !self.image_verified {
            ensure!(
                unsafe { GetProcessId(self.process.as_raw_handle()) } != 0,
                "invalid helper process"
            );
            self.executable
                .verify_process_image(self.process.as_handle())?;
            self.image_verified = true;
        }
        Ok(())
    }
    fn control_proof(&mut self) -> Result<()> {
        self.verify_image()?; // Verify while the child waits for our first frame.
        let listener = self.control.take().context("missing control listener")?;
        let nonce = listener.nonce().to_owned();
        let endpoint = listener.accept(self.process.as_handle(), Duration::from_secs(10))?;
        super::windows_control::prove_controller(endpoint, &nonce)
    }
    fn wait_for_exit(&self) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let mut code = 0;
            ensure!(
                unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) } != 0,
                "cannot inspect the owned helper process"
            );
            if code != STILL_ACTIVE as u32 {
                ensure!(code == 0, "native helper bootstrap failed ({code})");
                return Ok(());
            }
            ensure!(
                Instant::now() < deadline,
                "native helper bootstrap did not exit; outcome unavailable"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
#[derive(Serialize)]
pub struct Report {
    native_bootstrap_protocol: u32,
    verified_native_child: bool,
    physical_operations_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    kernel_peer_bound: Option<bool>,
}
/// Explicit diagnostic only. Blocks for the OS consent dialog; run outside the UI thread.
/// This cannot authorize, select or open a device. Ordinary CI never invokes it.
pub fn probe(cancel: &crate::cancel::Token) -> Result<Report> {
    super::ensure_unprivileged_gui()?;
    installed_probe(cancel)
}

/// Test drivers may exercise the same launch core from a hosted administrator
/// account. That cannot qualify a standard-user consent dialog or GUI role.
pub(crate) fn installed_probe(cancel: &crate::cancel::Token) -> Result<Report> {
    installed_probe_impl(cancel, false)
}
pub fn control_probe(cancel: &crate::cancel::Token) -> Result<Report> {
    super::ensure_unprivileged_gui()?;
    installed_control_probe(cancel)
}
pub(crate) fn installed_control_probe(cancel: &crate::cancel::Token) -> Result<Report> {
    installed_probe_impl(cancel, true)
}
fn installed_probe_impl(cancel: &crate::cancel::Token, control: bool) -> Result<Report> {
    cancel.check()?;
    let mut executable = InstalledHelper::open()?;
    let path = executable.checked_path()?.to_path_buf();
    let mut query = Command::new(&path);
    query
        .arg("--native-bootstrap-version")
        .current_dir(
            path.parent()
                .context("helper installation has no directory")?,
        )
        .env_clear()
        .env("SystemRoot", system_windows_directory()?)
        .creation_flags(CREATE_NO_WINDOW);
    let bytes = super::metadata_process::capture(&mut query, cancel, Duration::from_secs(5))?;
    check_version(&bytes)?;
    if control {
        let version: HelperVersion = serde_json::from_slice(&bytes)?;
        ensure!(
            version.native_control_protocol == Some(1),
            "matching control helper required"
        );
    }
    executable.revalidate()?;
    cancel.check()?;
    let listener = if control {
        Some(super::windows_control::Listener::bind()?)
    } else {
        None
    };
    let mut launched = std::thread::Builder::new()
        .name("nibos-uac".into())
        .spawn(move || Launched::start(executable, listener, false))?
        .join()
        .map_err(|_| anyhow::anyhow!("helper authorization thread failed"))??;
    let proof = if control {
        launched.control_proof()
    } else {
        Ok(())
    };
    let result = launched.wait(); // Always wait for the bounded no-op child before acknowledging cancellation.
    cancel.check()?;
    match (proof, result) {
        (Err(primary), Err(cleanup)) => {
            return Err(primary.context(format!("helper completion also failed: {cleanup:#}")));
        }
        (Err(error), _) | (_, Err(error)) => return Err(error),
        (Ok(()), Ok(())) => (),
    }
    Ok(Report {
        native_bootstrap_protocol: 1,
        verified_native_child: true,
        physical_operations_available: false,
        kernel_peer_bound: control.then_some(true),
    })
}

static INSTALLATION_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
struct InstallationTicket;
impl Drop for InstallationTicket {
    fn drop(&mut self) {
        INSTALLATION_ACTIVE.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}
/// Own on an operation worker, never on the GUI thread. Dropping this closes the
/// controller endpoint and waits for the exact launched process to finish cleanup.
/// It never kills a writer or permits a replacement operation while it still runs.
pub struct Installation {
    endpoint: Option<super::windows_control::Endpoint>,
    child: Option<Launched>,
    ticket: Option<InstallationTicket>,
}
impl Installation {
    pub fn channel(&mut self) -> Result<super::windows_control::Endpoint> {
        self.endpoint
            .take()
            .context("installation channel already transferred")
    }
    /// Call only after every controller pipe handle has closed. A receipt alone
    /// is insufficient: the retained child must also exit successfully.
    pub fn finish(mut self) -> Result<()> {
        ensure!(
            self.endpoint.is_none(),
            "close the operation channel before finishing"
        );
        let child = self.child.as_mut().context("installation child missing")?;
        child.wait_for_exit()?;
        child.executable.revalidate()?;
        drop(self.child.take());
        Ok(())
    }
}
impl Drop for Installation {
    fn drop(&mut self) {
        drop(self.endpoint.take());
        if let Some(mut child) = self.child.take() {
            drop(child.control.take());
            drop(child.gate.take());
            loop {
                let mut code = 0;
                if unsafe { GetExitCodeProcess(child.process.as_raw_handle(), &mut code) } == 0 {
                    // An unobservable writer has an unknown outcome. Keep its
                    // executable claim and admission ticket for this process's
                    // remaining lifetime rather than silently enabling a retry.
                    std::mem::forget(child);
                    if let Some(ticket) = self.ticket.take() {
                        std::mem::forget(ticket);
                    }
                    return;
                }
                if code != STILL_ACTIVE as u32 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}
pub fn installation(cancel: &(impl crate::cancel::Check + Sync)) -> Result<Installation> {
    super::ensure_unprivileged_gui()?;
    installation_impl(cancel)
}
// Only the separately approved hosted lifecycle test may enter from its
// administrator account. This entry is absent from shipped application builds.
#[cfg(test)]
pub fn installation_for_test(cancel: &(impl crate::cancel::Check + Sync)) -> Result<Installation> {
    ensure!(
        std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
            && std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted"),
        "installed operation proof requires a separately authorized hosted job"
    );
    installation_impl(cancel)
}
fn installation_impl(cancel: &(impl crate::cancel::Check + Sync)) -> Result<Installation> {
    use std::sync::atomic::Ordering;
    cancel.check()?;
    ensure!(
        INSTALLATION_ACTIVE
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok(),
        "another native installation is still running or has an unknown outcome"
    );
    let ticket = InstallationTicket;
    let mut executable = InstalledHelper::open()?;
    let path = executable.checked_path()?.to_owned();
    let mut query = Command::new(&path);
    query
        .arg("--native-bootstrap-version")
        .current_dir(path.parent().context("missing helper directory")?)
        .env_clear()
        .env("SystemRoot", system_windows_directory()?)
        .creation_flags(CREATE_NO_WINDOW);
    let bytes = super::metadata_process::capture(&mut query, cancel, Duration::from_secs(5))?;
    check_version(&bytes)?;
    let version: HelperVersion = serde_json::from_slice(&bytes)?;
    ensure!(
        version.native_install_protocol == Some(2),
        "install the matching native card helper first"
    );
    executable.revalidate()?;
    cancel.check()?;
    let listener = super::windows_control::Listener::bind()?;
    let launched = std::thread::Builder::new()
        .name("nibos-install-uac".into())
        .spawn(move || Launched::start(executable, Some(listener), true))?
        .join()
        .map_err(|_| anyhow::anyhow!("installation authorization thread failed"))??;
    let mut owner = Installation {
        endpoint: None,
        child: Some(launched),
        ticket: Some(ticket),
    };
    let child = owner
        .child
        .as_mut()
        .context("missing installation process")?;
    child.verify_image()?;
    let listener = child
        .control
        .take()
        .context("missing installation listener")?;
    owner.endpoint = Some(listener.accept_operation(child.process.as_handle())?);
    cancel.check()?;
    Ok(owner)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incompatible_dynamic_or_authority_claiming_helpers_never_reach_elevation() {
        let valid = br#"{"kind":"nibos-native-helper","native_bootstrap_protocol":1,"physical_operations_available":false,"crt_static":true}"#;
        check_version(valid).unwrap();
        check_version(br#"{"kind":"nibos-native-helper","native_bootstrap_protocol":1,"physical_operations_available":true,"crt_static":true,"native_control_protocol":1,"native_install_protocol":2}"#).unwrap();
        for (from, to) in [
            ("\"crt_static\":true", "\"crt_static\":false"),
            (
                "\"physical_operations_available\":false",
                "\"physical_operations_available\":true",
            ),
            ("protocol\":1", "protocol\":2"),
            ("nibos-native-helper", "other-helper"),
        ] {
            let text = std::str::from_utf8(valid).unwrap().replace(from, to);
            assert!(check_version(text.as_bytes()).is_err());
        }
        assert!(check_version(b"{}").is_err());
        assert!(check_version(&vec![0; 4097]).is_err());
    }
}
