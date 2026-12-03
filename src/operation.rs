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
}
