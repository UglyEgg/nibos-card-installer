//! Real subprocess controls, without authorization or block-device access.
use nibos_card_installer::operation::run_writer;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

fn helper(script: &str) -> Command {
    let mut command = Command::new("python3");
    command.args(["-c", script]);
    command
}

#[test]
fn requires_verified_completion_and_successful_exit() {
    for (script, succeeds) in [
        (
            "import sys; sys.stdin.readline(); print('{\"phase\":\"complete\",\"done\":8,\"total\":8}', flush=True)",
            true,
        ),
        ("import sys; sys.stdin.readline()", false),
        (
            "import sys; sys.stdin.readline(); print('{\"phase\":\"complete\",\"done\":8,\"total\":8}', flush=True); sys.exit(2)",
            false,
        ),
        (
            "import sys; sys.stdin.readline(); print('{\"phase\":\"complete\",\"done\":7,\"total\":8}', flush=True)",
            false,
        ),
        (
            "import sys,os,signal; sys.stdin.readline(); os.kill(os.getpid(),signal.SIGTERM)",
            false,
        ),
    ] {
        let result = run_writer(
            &mut helper(script),
            "{}",
            Arc::new(AtomicBool::new(false)),
            |_| {},
        );
        assert_eq!(result.is_ok(), succeeds, "{result:?}");
    }
}

#[test]
fn cancellation_waits_for_helper_cleanup_and_reaps_process() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("cleaned");
    let pid_file = dir.path().join("pid");
    let script = r#"
import sys,os,pathlib,time
sys.stdin.readline()
pathlib.Path(sys.argv[2]).write_text(str(os.getpid()))
print('{"phase":"writing","done":4,"total":8}', flush=True)
assert sys.stdin.readline().strip() == 'cancel'
time.sleep(0.1)
pathlib.Path(sys.argv[1]).write_text('cleaned')
sys.exit(2)
"#;
    let mut command = helper(script);
    command.arg(&marker).arg(&pid_file);
    let cancel = Arc::new(AtomicBool::new(false));
    let signal = cancel.clone();
    assert!(
        run_writer(&mut command, "{}", cancel, |_| signal
            .store(true, Ordering::Relaxed))
        .is_err()
    );
    assert_eq!(std::fs::read(marker).unwrap(), b"cleaned");
    let pid: i32 = std::fs::read_to_string(pid_file).unwrap().parse().unwrap();
    // SAFETY: signal 0 only checks whether this completed test process still exists.
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}

#[test]
fn malformed_or_oversized_progress_cancels_before_returning() {
    for message in ["not-json".to_string(), "x".repeat(5000)] {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("stopped");
        let mut command = helper(
            r#"
import sys,pathlib
sys.stdin.readline()
print(sys.argv[2], flush=True)
assert sys.stdin.readline().strip() == 'cancel'
pathlib.Path(sys.argv[1]).write_text('stopped')
"#,
        );
        command.arg(&marker).arg(message);
        assert!(run_writer(&mut command, "{}", Arc::new(AtomicBool::new(false)), |_| {}).is_err());
        assert!(marker.exists());
    }
}

#[test]
fn noisy_stderr_cannot_deadlock_progress_or_hide_exit_failure() {
    for exit_code in [0, 2] {
        let mut command = helper(
            r#"
import sys
sys.stdin.readline()
sys.stderr.write('x' * (2 * 1024 * 1024))
sys.stderr.flush()
print('{"phase":"complete","done":8,"total":8}', flush=True)
sys.exit(int(sys.argv[1]))
"#,
        );
        command.arg(exit_code.to_string());
        let result = run_writer(&mut command, "{}", Arc::new(AtomicBool::new(false)), |_| {});
        assert_eq!(result.is_ok(), exit_code == 0);
        if let Err(error) = result {
            assert!(error.to_string().len() < 9000);
        }
    }
}

#[test]
fn pre_cancelled_operation_does_not_launch_a_helper() {
    let mut command = Command::new("a-helper-that-must-never-be-started");
    let error =
        run_writer(&mut command, "{}", Arc::new(AtomicBool::new(true)), |_| {}).unwrap_err();
    assert!(error.to_string().contains("cancelled before authorization"));
}
