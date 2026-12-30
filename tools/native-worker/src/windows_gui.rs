//! Hosted-only installed GUI observation. No card, helper launch or elevation request.
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    fs::{File, OpenOptions},
    io, mem,
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, HWND, LPARAM, RECT, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Security::{
        DuplicateTokenEx, GetTokenInformation, SecurityImpersonation, TOKEN_ASSIGN_PRIMARY,
        TOKEN_DUPLICATE, TOKEN_ELEVATION, TOKEN_ELEVATION_TYPE, TOKEN_LINKED_TOKEN, TOKEN_QUERY,
        TokenElevation, TokenElevationType, TokenElevationTypeFull, TokenElevationTypeLimited,
        TokenLinkedToken, TokenPrimary,
    },
    Storage::FileSystem::FILE_SHARE_READ,
    System::StationsAndDesktops::{
        GetProcessWindowStation, GetUserObjectInformationW, UOI_FLAGS, USEROBJECTFLAGS,
    },
    System::Threading::{
        CREATE_SUSPENDED, CreateProcessW, CreateProcessWithTokenW, GetCurrentProcess,
        GetCurrentProcessId, GetExitCodeProcess, OpenProcessToken, PROCESS_INFORMATION,
        ResumeThread, STARTUPINFOW, TerminateProcess, WaitForSingleObject,
    },
    UI::WindowsAndMessaging::{
        EnumWindows, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, PostMessageW,
        SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, WM_CLOSE, WM_NULL, WSF_VISIBLE,
    },
};

#[derive(Default, Serialize)]
pub struct Report {
    pub success: bool,
    pub children_settled: bool,
    normal_user_token_verified: bool,
    visible_window_station_verified: bool,
    cli_no_window_rejected: bool,
    stable_visible_window: bool,
    event_loop_responded: bool,
    normal_close_exit_zero: bool,
    width: i32,
    height: i32,
    error: Option<String>,
    physical_device_opened: bool,
    standard_user_consent_qualified: bool,
    pixels_or_interaction_qualified: bool,
}

fn token(process: HANDLE) -> Result<OwnedHandle> {
    let mut raw = ptr::null_mut();
    // SAFETY: borrowed live process, initialized output; successful token is owned.
    ensure!(
        unsafe { OpenProcessToken(process, TOKEN_QUERY | TOKEN_DUPLICATE, &mut raw) } != 0,
        "open owned process token: {}",
        io::Error::last_os_error()
    );
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn elevated(token: &OwnedHandle) -> Result<bool> {
    let mut value = TOKEN_ELEVATION::default();
    let mut length = 0;
    // SAFETY: live owned token and exact SDK-sized output.
    ensure!(
        unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenElevation,
                (&mut value as *mut TOKEN_ELEVATION).cast(),
                mem::size_of_val(&value) as u32,
                &mut length,
            )
        } != 0,
        "query owned token elevation: {}",
        io::Error::last_os_error()
    );
    ensure!(
        length as usize == mem::size_of_val(&value),
        "invalid owned token elevation response length"
    );
    Ok(value.TokenIsElevated != 0)
}
fn unelevated(token: &OwnedHandle) -> Result<()> {
    ensure!(!elevated(token)?, "owned GUI token is elevated");
    Ok(())
}
fn elevation_type(token: &OwnedHandle) -> Result<TOKEN_ELEVATION_TYPE> {
    let mut kind: TOKEN_ELEVATION_TYPE = 0;
    let mut length = 0;
    ensure!(
        unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenElevationType,
                (&mut kind as *mut TOKEN_ELEVATION_TYPE).cast(),
                mem::size_of_val(&kind) as u32,
                &mut length,
            )
        } != 0
            && length as usize == mem::size_of_val(&kind),
        "cannot establish owned token elevation type: {}",
        io::Error::last_os_error()
    );
    Ok(kind)
}

fn visible_station() -> Result<()> {
    // Borrowed process station: do not close it or change it. A service-only
    // station can host invisible windows and is not a visible GUI witness.
    let station = unsafe { GetProcessWindowStation() };
    ensure!(!station.is_null(), "no process window station");
    let mut flags = USEROBJECTFLAGS::default();
    let mut length = 0;
    ensure!(
        unsafe {
            GetUserObjectInformationW(
                station,
                UOI_FLAGS,
                (&mut flags as *mut USEROBJECTFLAGS).cast(),
                mem::size_of_val(&flags) as u32,
                &mut length,
            )
        } != 0,
        "cannot query process window station flags"
    );
    ensure!(
        length as usize == mem::size_of_val(&flags) && flags.dwFlags & WSF_VISIBLE as u32 != 0,
        "host window station has no visible display surfaces; GUI qualification unavailable"
    );
    Ok(())
}

fn normal_user_token() -> Result<OwnedHandle> {
    let input = token(unsafe { GetCurrentProcess() })?;
    let source = if elevated(&input)? {
        let kind = elevation_type(&input)?;
        ensure!(
            kind == TokenElevationTypeFull,
            "elevated host has no split limited token (type {kind}); GUI qualification unavailable"
        );
        let mut linked = TOKEN_LINKED_TOKEN::default();
        let mut length = 0;
        let ok = unsafe {
            GetTokenInformation(
                input.as_raw_handle(),
                TokenLinkedToken,
                (&mut linked as *mut TOKEN_LINKED_TOKEN).cast(),
                mem::size_of_val(&linked) as u32,
                &mut length,
            )
        };
        let error = io::Error::last_os_error();
        let owned = if linked.LinkedToken.is_null() {
            None
        } else {
            Some(unsafe { OwnedHandle::from_raw_handle(linked.LinkedToken) })
        };
        ensure!(
            ok != 0 && length as usize == mem::size_of_val(&linked),
            "cannot obtain own linked token: {error}"
        );
        let linked = owned.ok_or_else(|| anyhow::anyhow!("missing own linked token"))?;
        ensure!(
            elevation_type(&linked)? == TokenElevationTypeLimited,
            "own linked token is not limited"
        );
        unelevated(&linked).context("own limited linked-token elevation check")?;
        linked
    } else {
        input
    };
    let mut raw = ptr::null_mut();
    // Own token only. Obtain a primary token with documented launch rights;
    // never synthesize an elevation status, use another process's token or
    // change account/UAC/policy settings to satisfy the product guard.
    ensure!(
        unsafe {
            DuplicateTokenEx(
                source.as_raw_handle(),
                TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY,
                ptr::null(),
                SecurityImpersonation,
                TokenPrimary,
                &mut raw,
            )
        } != 0,
        "duplicate own normal-user primary token: {}",
        io::Error::last_os_error()
    );
    let primary = unsafe { OwnedHandle::from_raw_handle(raw) };
    unelevated(&primary).context("duplicated primary-token elevation check")?;
    Ok(primary)
}

struct Child {
    process: OwnedHandle,
    thread: OwnedHandle,
    pid: u32,
    settled: bool,
}
impl Child {
    fn spawn(path: &Path, control: bool, launch_token: &OwnedHandle) -> Result<Self> {
        let application: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        ensure!(
            !application[..application.len() - 1].contains(&0),
            "invalid installed GUI path"
        );
        let mut command: Vec<u16> = format!(
            "\"{}\"{}",
            path.display(),
            if control { " --build-info" } else { "" }
        )
        .encode_utf16()
        .chain([0])
        .collect();
        ensure!(
            command.len() <= 1024,
            "installed GUI command exceeds native limit"
        );
        let startup = STARTUPINFOW {
            cb: mem::size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut info = PROCESS_INFORMATION::default();
        // A genuine standard user needs no token-switch privilege to launch its
        // own child. CreateProcessWithTokenW requires SeImpersonatePrivilege;
        // reserve it for the administrator's own limited linked-token route.
        // Both routes still inspect the actual suspended child before resume.
        let current_is_normal = !elevated(&token(unsafe { GetCurrentProcess() })?)?;
        // SAFETY: fixed application, terminated writable command, no inherited
        // handles; the returned process/thread handles remain exactly owned.
        let created = unsafe {
            if current_is_normal {
                CreateProcessW(
                    application.as_ptr(),
                    command.as_mut_ptr(),
                    ptr::null(),
                    ptr::null(),
                    0,
                    CREATE_SUSPENDED,
                    ptr::null(),
                    ptr::null(),
                    &startup,
                    &mut info,
                )
            } else {
                CreateProcessWithTokenW(
                    launch_token.as_raw_handle(),
                    0,
                    application.as_ptr(),
                    command.as_mut_ptr(),
                    CREATE_SUSPENDED,
                    ptr::null(),
                    ptr::null(),
                    &startup,
                    &mut info,
                )
            }
        };
        ensure!(
            created != 0,
            "create owned suspended GUI: {}",
            io::Error::last_os_error()
        );
        Ok(Self {
            process: unsafe { OwnedHandle::from_raw_handle(info.hProcess) },
            thread: unsafe { OwnedHandle::from_raw_handle(info.hThread) },
            pid: info.dwProcessId,
            settled: false,
        })
    }
    fn resume(&self) -> Result<()> {
        // Inspect the actual suspended child, not just our requested input token.
        unelevated(&token(self.process.as_raw_handle())?)
            .context("actual suspended GUI child elevation check")?;
        ensure!(
            unsafe { ResumeThread(self.thread.as_raw_handle()) } == 1,
            "resume owned GUI failed or unexpected suspend count"
        );
        Ok(())
    }
    fn exited(&mut self) -> Result<Option<u32>> {
        match unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                self.settled = true;
                let mut code = 0;
                ensure!(
                    unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) } != 0,
                    "query owned GUI exit code failed"
                );
                Ok(Some(code))
            }
            _ => anyhow::bail!("wait for owned GUI failed"),
        }
    }
    fn stop(&mut self) -> bool {
        if !self.settled && self.exited().ok().flatten().is_none() {
            // Exact retained process handle, never a reopened PID or process-tree kill.
            unsafe {
                TerminateProcess(self.process.as_raw_handle(), 1);
            }
            self.settled =
                unsafe { WaitForSingleObject(self.process.as_raw_handle(), 5000) } == WAIT_OBJECT_0;
        }
        self.settled
    }
}
impl Drop for Child {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Default)]
struct Windows {
    pid: u32,
    own: HWND,
    bounds: RECT,
}
unsafe extern "system" fn enumerate(hwnd: HWND, argument: LPARAM) -> i32 {
    // SAFETY: synchronous EnumWindows callback borrows the caller's live context.
    let windows = unsafe { &mut *(argument as *mut Windows) };
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid == windows.pid && unsafe { IsWindowVisible(hwnd) } != 0 {
        let mut bounds = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut bounds) } != 0
            && suitable(
                bounds.right.saturating_sub(bounds.left),
                bounds.bottom.saturating_sub(bounds.top),
            )
        {
            windows.own = hwnd;
            windows.bounds = bounds;
        }
    }
    1 // No allocation, panic, title or unrelated-window content observation.
}
fn suitable(width: i32, height: i32) -> bool {
    (700..=8192).contains(&width) && (620..=8192).contains(&height)
}
fn own_window(child: &mut Child) -> Result<Windows> {
    let mut windows = Windows {
        pid: child.pid,
        ..Default::default()
    };
    ensure!(
        unsafe { EnumWindows(Some(enumerate), (&mut windows as *mut Windows) as LPARAM) } != 0,
        "native window enumeration failed"
    );
    Ok(windows)
}
fn still_own(child: &mut Child, hwnd: HWND) -> Result<()> {
    ensure!(child.exited()?.is_none(), "owned GUI has exited");
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    ensure!(
        pid == child.pid,
        "observed window no longer belongs to the owned GUI"
    );
    Ok(())
}
fn observe(child: &mut Child, control: bool, report: &mut Report) -> Result<()> {
    child.resume()?;
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut stable = None;
    loop {
        if let Some(code) = child.exited()? {
            ensure!(
                control && code == 0,
                "GUI exited before a stable window or CLI control failed"
            );
            report.cli_no_window_rejected = true;
            return Ok(());
        }
        let window = own_window(child)?;
        if !window.own.is_null() {
            ensure!(
                !control,
                "CLI no-window control unexpectedly produced a native window"
            );
            let since = stable.get_or_insert((window.own, Instant::now()));
            if since.0 != window.own {
                *since = (window.own, Instant::now());
            }
            if since.1.elapsed() >= Duration::from_millis(1500) {
                report.stable_visible_window = true;
                report.width = window.bounds.right - window.bounds.left;
                report.height = window.bounds.bottom - window.bounds.top;
                let mut result = 0;
                still_own(child, window.own)?;
                ensure!(
                    unsafe {
                        SendMessageTimeoutW(
                            window.own,
                            WM_NULL,
                            0,
                            0,
                            SMTO_ABORTIFHUNG | SMTO_BLOCK,
                            2000,
                            &mut result,
                        )
                    } != 0,
                    "owned GUI event loop did not respond"
                );
                report.event_loop_responded = true;
                still_own(child, window.own)?;
                ensure!(
                    unsafe { PostMessageW(window.own, WM_CLOSE, 0, 0) } != 0,
                    "normal close request failed"
                );
                let close_deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < close_deadline {
                    if let Some(code) = child.exited()? {
                        ensure!(code == 0, "GUI normal close returned a failure");
                        report.normal_close_exit_zero = true;
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                anyhow::bail!("GUI did not exit after normal close");
            }
        } else {
            stable = None;
        }
        ensure!(
            Instant::now() < deadline,
            "no stable visible owned GUI window before deadline"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn host_context() -> Result<()> {
    ensure!(
        std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
            && std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted"),
        "requires separately approved disposable hosted Windows runner"
    );
    ensure!(
        std::env::var_os("SLINT_BACKEND").is_none() && std::env::var_os("SLINT_RENDERER").is_none(),
        "renderer overrides are not allowed"
    );
    Ok(())
}
fn host_preflight(report: &mut Report) -> Result<OwnedHandle> {
    host_context()?;
    visible_station()?;
    report.visible_window_station_verified = true;
    let token = normal_user_token()?;
    report.normal_user_token_verified = true;
    Ok(token)
}
fn probe(report: &mut Report) -> Result<()> {
    let token = host_preflight(report)?;
    let mut helper = crate::windows_helper_trust::InstalledHelper::open()?;
    let path = helper
        .checked_path()?
        .parent()
        .ok_or_else(|| anyhow::anyhow!("missing installed directory"))?
        .join("nibos-card-installer.exe");
    // Keep the installed file non-writable/non-deletable for the entire observation.
    let _image: File = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&path)?;
    for control in [true, false] {
        helper.revalidate()?;
        let mut child = Child::spawn(&path, control, &token)?;
        report.children_settled = false;
        let result = observe(&mut child, control, report);
        report.children_settled = child.stop();
        ensure!(
            report.children_settled,
            "owned GUI child termination is unknown; refuse package cleanup"
        );
        result?;
    }
    Ok(())
}
pub fn run(preflight_only: bool) -> Report {
    let mut report = Report {
        children_settled: true,
        ..Default::default()
    };
    let result = if preflight_only {
        host_preflight(&mut report).map(drop)
    } else {
        probe(&mut report)
    };
    match result {
        Ok(()) => report.success = true,
        // Errors contain fixed labels/numeric OS errors, never user paths.
        Err(error) => report.error = Some(error.to_string().chars().take(512).collect()),
    }
    report
}

fn record_nonce(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The account owner launches THIS native observer directly. No interpreter or
/// inherited console is needed in the new logon. Only an actual unelevated
/// process may publish its bounded, exclusive receipt in its own user temp dir.
pub fn record_preflight() -> Result<bool> {
    use std::io::Write;
    let nonce = std::env::var("NIBOS_STANDARD_USER_NONCE")?;
    ensure!(record_nonce(&nonce), "invalid standard-user receipt nonce");
    // Diagnostic only. These bounded stages never authorize cleanup or qualify
    // a GUI. An absent first stage distinguishes pre-main/loader startup from
    // the token, station and receipt operations below without changing policy.
    let mut stages = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(std::env::temp_dir().join(format!("nibos-standard-user-{nonce}.startup")))?;
    fn stage(file: &mut File, label: &[u8]) -> std::io::Result<()> {
        file.write_all(label)?;
        file.write_all(b"\n")?;
        file.sync_all()
    }
    stage(&mut stages, b"entered")?;
    host_context()?;
    stage(&mut stages, b"host-context-checked")?;
    unelevated(&token(unsafe { GetCurrentProcess() })?)?;
    stage(&mut stages, b"own-token-verified")?;
    stage(&mut stages, b"before-host-observation")?;
    let report = run(true);
    stage(&mut stages, b"host-observation-returned")?;
    let success = report.success;
    let data = serde_json::to_vec(&serde_json::json!({
        "nonce":nonce,"pid":unsafe { GetCurrentProcessId() },"report":report
    }))?;
    ensure!(
        data.len() <= 16384,
        "standard-user receipt exceeds its bound"
    );
    let path = std::env::temp_dir().join(format!("nibos-standard-user-{nonce}.json"));
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(&data)?;
    file.sync_all()?;
    stage(&mut stages, b"receipt-synchronized")?;
    Ok(success)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tiny_hidden_or_oversized_window_is_not_gui_evidence() {
        for (width, height) in [(0, 0), (699, 788), (860, 619), (8193, 788), (860, 8193)] {
            assert!(!suitable(width, height));
        }
        assert!(suitable(860, 788));
    }
    #[test]
    fn receipt_nonce_cannot_redirect_a_file_write() {
        assert!(record_nonce(&"a0".repeat(16)));
        for value in [
            "",
            "../other",
            "C:\\other",
            &"a".repeat(31),
            &"A".repeat(32),
            &"a".repeat(33),
        ] {
            assert!(!record_nonce(value));
        }
    }
}
