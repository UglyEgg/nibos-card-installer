//! Bounded, cancellable metadata-command capture. No device handles.
use anyhow::{Context, Result, ensure};
use std::{
    io::Read,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

pub(super) fn capture(
    command: &mut Command,
    cancel: &crate::cancel::Token,
    timeout: Duration,
) -> Result<Vec<u8>> {
    cancel.check()?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("start native metadata query")?;
    let timed_out = AtomicBool::new(false);
    let result = std::thread::scope(|scope| {
        let (done_tx, done_rx) = mpsc::channel();
        let timer_cancel = cancel.clone();
        let expired = &timed_out;
        scope.spawn(move || {
            if done_rx.recv_timeout(timeout) == Err(mpsc::RecvTimeoutError::Timeout) {
                expired.store(true, Ordering::SeqCst);
                timer_cancel.request();
            }
        });
        let result = (|| {
            let stdout = child
                .stdout
                .take()
                .context("missing metadata output pipe")?;
            let mut reader = crate::cancel::Reader::new(stdout, cancel.clone());
            let mut bytes = Vec::new();
            let mut buffer = [0; 8192];
            loop {
                let count = reader
                    .read(&mut buffer)
                    .context("read native metadata query")?;
                if count == 0 {
                    break;
                }
                ensure!(
                    bytes.len() + count <= super::MAX_SNAPSHOT_BYTES,
                    "native metadata query exceeds 1 MiB"
                );
                bytes.extend_from_slice(&buffer[..count]);
            }
            // EOF does not mean the process exited. Keep this phase cancellable too.
            loop {
                cancel.check()?;
                if let Some(status) = child.try_wait().context("inspect native metadata query")? {
                    ensure!(status.success(), "native metadata query failed: {status}");
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(bytes)
        })();
        let _ = done_tx.send(());
        result
    });
    if let Err(error) = result {
        let _ = child.kill();
        let error = match child.wait() {
            Ok(_) => error,
            Err(cleanup) => error.context(format!("metadata query cleanup also failed: {cleanup}")),
        };
        if timed_out.load(Ordering::SeqCst) {
            // The deadline is the primary error, rather than a user-requested cancellation.
            anyhow::bail!("native metadata query timed out: {error:#}");
        }
        return Err(error);
    }
    ensure!(
        !timed_out.load(Ordering::SeqCst),
        "native metadata query timed out"
    );
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    fn python(code: &str) -> Command {
        let executable = std::env::var_os("NIBOS_TEST_PYTHON")
            .unwrap_or_else(|| if cfg!(windows) { "python" } else { "python3" }.into());
        let mut cmd = Command::new(executable);
        cmd.args(["-I", "-S", "-u", "-c", code]);
        cmd
    }
    #[test]
    fn query_success_failure_limits_and_precancellation() {
        let timeout = Duration::from_secs(20);
        assert_eq!(
            capture(
                &mut python("import sys; sys.stdout.buffer.write(b'fixture')"),
                &crate::cancel::Token::default(),
                timeout
            )
            .unwrap(),
            b"fixture"
        );
        assert!(
            capture(
                &mut python("raise SystemExit(7)"),
                &crate::cancel::Token::default(),
                timeout
            )
            .unwrap_err()
            .to_string()
            .contains("query failed")
        );
        let error = capture(
            &mut python("import sys; sys.stdout.write('x' * (1024*1024+1))"),
            &crate::cancel::Token::default(),
            timeout,
        )
        .unwrap_err();
        assert!(error.to_string().contains("exceeds 1 MiB"));
        let token = crate::cancel::Token::default();
        token.request();
        let error = capture(
            &mut Command::new("nibos-nonexistent-fixture-program"),
            &token,
            timeout,
        )
        .unwrap_err();
        assert!(crate::cancel::is_cancelled(&error));
    }
    #[test]
    fn query_deadline_reaps_a_quiet_child() {
        let started = Instant::now();
        let error = capture(
            &mut python("import time; time.sleep(60)"),
            &crate::cancel::Token::default(),
            Duration::from_millis(300),
        )
        .unwrap_err();
        assert!(error.to_string().contains("timed out"), "{error:#}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
