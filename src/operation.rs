//! Writer process ownership and its bounded, newline-delimited control protocol.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const REQUEST_LIMIT: u64 = 64 * 1024;
const EVENT_LIMIT: u64 = 4096;

/// No helper/proxy child may inherit unrelated descriptors, including transient
/// D-Bus descriptors received while another thread is spawning. Linux 5.11+.
pub(crate) fn isolate_descriptors(command: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: the child callback uses only a raw syscall and errno; no locks
        // or allocation after fork. Stdio setup has already duplicated 0,1,2.
        unsafe {
            command.pre_exec(|| {
                if libc::syscall(
                    libc::SYS_close_range,
                    3u32,
                    u32::MAX,
                    libc::CLOSE_RANGE_CLOEXEC,
                ) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}

pub fn read_request(input: &mut impl BufRead) -> Result<(String, bool)> {
    let mut bytes = Vec::new();
    input
        .take(REQUEST_LIMIT + 1)
        .read_until(b'\n', &mut bytes)?;
    ensure!(
        bytes.len() as u64 <= REQUEST_LIMIT,
        "writer request too large"
    );
    let controlled = bytes.last() == Some(&b'\n');
    Ok((
        String::from_utf8(bytes).context("invalid writer request encoding")?,
        controlled,
    ))
}

/// Any control input, or losing the controller, stops the operation cooperatively.
pub fn watch_controller(mut input: impl Read, cancel: &AtomicBool) {
    let mut byte = [0];
    loop {
        match input.read(&mut byte) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            _ => break,
        }
    }
    cancel.store(true, Ordering::Relaxed);
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub phase: String,
    pub done: u64,
    pub total: u64,
}

fn events(input: impl Read, mut progress: impl FnMut(Event)) -> Result<()> {
    let mut input = BufReader::new(input);
    let mut complete = false;
    loop {
        let mut line = Vec::new();
        input
            .by_ref()
            .take(EVENT_LIMIT + 1)
            .read_until(b'\n', &mut line)?;
        if line.is_empty() {
            break;
        }
        ensure!(line.len() as u64 <= EVENT_LIMIT, "writer event too large");
        ensure!(line.last() == Some(&b'\n'), "truncated writer event");
        let event: Event = serde_json::from_slice(&line).context("invalid writer event")?;
        ensure!(!complete, "writer sent data after completion");
        ensure!(
            event.total > 0 && event.done <= event.total,
            "invalid writer byte counts"
        );
        ensure!(
            matches!(
                event.phase.as_str(),
                "preparing"
                    | "checking compressed image"
                    | "checking expanded image"
                    | "checking image layout"
                    | "staging image"
                    | "writing"
                    | "flushing"
                    | "verifying"
                    | "provisioning"
                    | "verifying provision"
                    | "complete"
            ),
            "unknown writer phase"
        );
        complete = event.phase == "complete";
        ensure!(
            !complete || event.done == event.total,
            "incomplete writer completion"
        );
        progress(event);
    }
    ensure!(complete, "writer ended without verified completion");
    Ok(())
}

pub fn drain_diagnostics(mut input: impl Read) -> std::io::Result<Vec<u8>> {
    let mut retained = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let n = match input.read(&mut buffer) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if n == 0 {
            return Ok(retained);
        }
        retained.extend_from_slice(&buffer[..n]);
        if retained.len() > 8192 {
            retained.drain(..retained.len() - 8192);
        }
    }
}

/// Never report success until the helper has both acknowledged completion and exited 0.
/// Cancellation uses the pipe, since the desktop user cannot signal a root-owned helper.
pub fn run_writer(
    command: &mut Command,
    request: &str,
    cancel: Arc<AtomicBool>,
    progress: impl FnMut(Event),
) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "write cancelled before authorization"
    );
    ensure!(
        request.len() < REQUEST_LIMIT as usize && !request.contains('\n'),
        "invalid writer request framing"
    );
    isolate_descriptors(command);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("start privileged card writer")?;
    let mut stdin = child.stdin.take().expect("piped writer stdin");
    let stdout = child.stdout.take().expect("piped writer stdout");
    let stderr = child.stderr.take().expect("piped writer stderr");
    let errors = std::thread::spawn(move || drain_diagnostics(stderr));
    let sent = writeln!(stdin, "{request}").context("send writer request");
    let finished = Arc::new(AtomicBool::new(false));
    let stop = finished.clone();
    let cancel_control = cancel.clone();
    let control = std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            if cancel_control.load(Ordering::Relaxed) {
                let _ = stdin.write_all(b"cancel\n");
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // EOF is also cancellation, including if the UI process goes away.
    });
    let result = if sent.is_ok() {
        events(stdout, progress)
    } else {
        drop(stdout);
        sent
    };
    if result.is_err() {
        cancel.store(true, Ordering::Relaxed);
    }
    // The helper owns cleanup and sync. Keep waiting if the kernel hasn't returned from I/O.
    let status = child.wait();
    finished.store(true, Ordering::Relaxed);
    let _ = control.join();
    let errors = errors
        .join()
        .map_err(|_| anyhow::anyhow!("writer diagnostics reader failed"))??;
    let status = status.context("reap writer helper")?;
    ensure!(
        status.success(),
        "writer did not complete: {}",
        String::from_utf8_lossy(&errors).trim()
    );
    result
}

/// Consume a read-only helper stream, then reap the helper before publication.
/// The control pipe handles cancellation before authorization and after streaming.
pub fn run_backup<T>(
    command: &mut Command,
    request: &str,
    cancel: &crate::cancel::Token,
    consume: impl FnOnce(crate::cancel::Reader<std::process::ChildStdout>) -> Result<T>,
) -> Result<T> {
    cancel.check()?;
    ensure!(
        request.len() < REQUEST_LIMIT as usize && !request.contains('\n'),
        "invalid backup request framing"
    );
    isolate_descriptors(command);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("start read-only backup helper")?;
    let mut stdin = child.stdin.take().expect("piped backup control");
    let stdout = child.stdout.take().expect("piped backup data");
    let stderr = child.stderr.take().expect("piped backup diagnostics");
    let errors = std::thread::spawn(move || drain_diagnostics(stderr));
    let sent = writeln!(stdin, "{request}").context("send backup request");
    let finished = Arc::new(AtomicBool::new(false));
    let stop = finished.clone();
    let token = cancel.clone();
    let control = std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            if token.is_requested() {
                let _ = stdin.write_all(b"cancel\n");
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let result = match sent {
        Ok(()) => consume(crate::cancel::Reader::new(stdout, cancel.clone())),
        Err(e) => {
            drop(stdout);
            Err(e)
        }
    };
    if result.is_err() {
        cancel.request();
    }
    let status = child.wait();
    finished.store(true, Ordering::Relaxed);
    let _ = control.join();
    let errors = errors
        .join()
        .map_err(|_| anyhow::anyhow!("backup diagnostics reader failed"))??;
    let status = status.context("reap backup helper")?;
    let value = match result {
        Err(error) if !status.success() && !crate::cancel::is_cancelled(&error) => {
            return Err(error.context(format!(
                "read-only backup helper also exited {status}: {}",
                String::from_utf8_lossy(&errors).trim()
            )));
        }
        result => result?,
    };
    cancel.check()?;
    ensure!(
        status.success(),
        "backup helper failed: {}",
        String::from_utf8_lossy(&errors).trim()
    );
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn control_eof_and_input_cancel() {
        for input in [b"".as_slice(), b"cancel\n".as_slice()] {
            let flag = AtomicBool::new(false);
            watch_controller(input, &flag);
            assert!(flag.load(Ordering::Relaxed));
        }
    }
    #[test]
    fn bounded_request_keeps_control_bytes_separate() {
        let mut input = b"{}\ncancel\n".as_slice();
        assert_eq!(read_request(&mut input).unwrap(), ("{}\n".into(), true));
        assert_eq!(input, b"cancel\n");
        assert!(read_request(&mut vec![b'x'; REQUEST_LIMIT as usize + 1].as_slice()).is_err());
    }
    #[test]
    #[cfg(target_os = "linux")]
    fn helper_exec_does_not_inherit_non_cloexec_descriptors() {
        use std::os::fd::AsRawFd;
        let (_reader, writer) = std::os::unix::net::UnixStream::pair().unwrap();
        let fd = writer.as_raw_fd();
        // A deliberate received-FD style fixture: unlike File::open, this FD
        // is temporarily inheritable. No host file or physical device is used.
        // SAFETY: fcntl changes only our live owned fixture descriptor.
        assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFD, 0) }, 0);
        let script = "import os,sys; p='/proc/self/fd/'+sys.argv[1]; print(os.readlink(p) if os.path.exists(p) else 'closed')";
        let expected = std::fs::read_link(format!("/proc/self/fd/{fd}"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let mut baseline = Command::new("python3");
        baseline.args(["-c", script, &fd.to_string()]);
        let output = baseline.output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), expected);
        let mut isolated = Command::new("python3");
        isolated.args(["-c", script, &fd.to_string()]);
        isolate_descriptors(&mut isolated);
        let output = isolated.output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"closed\n");
    }
}
