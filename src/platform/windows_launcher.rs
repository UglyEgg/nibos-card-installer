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
        Threading::{CREATE_NO_WINDOW, GetExitCodeProcess, GetProcessId},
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
}
fn check_version(data: &[u8]) -> Result<()> {
    ensure!(data.len() <= 4096, "helper version output exceeds bound");
    let version: HelperVersion =
        serde_json::from_slice(data).context("invalid native helper version")?;
    ensure!(
        version.kind == "nibos-native-helper"
            && version.native_bootstrap_protocol == 1
            && !version.physical_operations_available
            && version.crt_static,
        "install the matching static-CRT native bootstrap helper"
    );
    Ok(())
}

struct Launched {
    process: OwnedHandle,
    // Retain the executable's no-write/delete-sharing claim through the entire child lifetime.
    executable: InstalledHelper,
    gate: super::windows_bootstrap_gate::Controller,
}
impl Launched {
    fn start(mut executable: InstalledHelper) -> Result<Self> {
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
        let gate = super::windows_bootstrap_gate::Controller::new()?;
        let arguments: Vec<_> = format!("--native-elevation-check {}\0", gate.nonce())
            .encode_utf16()
            .collect();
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
        })
    }
    fn wait(mut self) -> Result<()> {
        // Even an identity rejection must still observe the returned child to exit.
        // Never terminate an unverified process or release the executable claim early.
        let identity = (|| {
            ensure!(
                unsafe { GetProcessId(self.process.as_raw_handle()) } != 0,
                "invalid native helper process handle"
            );
            self.executable
                .verify_process_image(self.process.as_handle())
        })();
        let release = self.gate.release();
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
    executable.revalidate()?;
    cancel.check()?;
    let launched = std::thread::Builder::new()
        .name("nibos-uac".into())
        .spawn(move || Launched::start(executable))?
        .join()
        .map_err(|_| anyhow::anyhow!("helper authorization thread failed"))??;
    let result = launched.wait(); // Always wait for the bounded no-op child before acknowledging cancellation.
    cancel.check()?;
    result?;
    Ok(Report {
        native_bootstrap_protocol: 1,
        verified_native_child: true,
        physical_operations_available: false,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incompatible_dynamic_or_authority_claiming_helpers_never_reach_elevation() {
        let valid = br#"{"kind":"nibos-native-helper","native_bootstrap_protocol":1,"physical_operations_available":false,"crt_static":true}"#;
        check_version(valid).unwrap();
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
