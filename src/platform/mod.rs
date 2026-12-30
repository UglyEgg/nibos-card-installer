//! OS boundaries. Physical card support is enabled only for implemented backends.
#[cfg(target_os = "linux")]
#[path = "linux/backend.rs"]
pub mod backend;
#[cfg(target_os = "linux")]
#[path = "linux/block.rs"]
pub mod block;
#[cfg(target_os = "linux")]
#[path = "linux/eject.rs"]
pub mod eject;
#[cfg(target_os = "linux")]
#[path = "linux/target.rs"]
pub mod target_backend;

pub mod inventory;
#[cfg(target_os = "macos")]
pub mod macos_authorization;
#[cfg(target_os = "macos")]
pub mod macos_claim;
#[cfg(target_os = "macos")]
pub mod macos_claimed_io;
#[cfg(target_os = "macos")]
pub mod macos_helper_entry;
#[cfg(target_os = "macos")]
pub mod macos_install;
#[cfg(any(target_os = "macos", test))]
pub mod macos_inventory;
#[cfg(target_os = "macos")]
pub mod macos_lease;
#[cfg(any(target_os = "macos", test))]
pub mod macos_media;
#[cfg(target_os = "macos")]
pub mod macos_namespace;
#[cfg(target_os = "macos")]
pub mod macos_operation;
#[cfg(any(target_os = "macos", windows, test))]
pub(crate) mod metadata_process;
pub mod native_bootstrap;
pub mod native_io;
pub mod native_session;
pub mod regular_lease;
pub mod sector_io;
pub mod topology;
pub mod topology_source;
pub mod unavailable;
#[cfg(windows)]
pub mod windows_helper_entry;
#[cfg(windows)]
pub mod windows_helper_trust;
#[cfg(windows)]
pub mod windows_launcher;
#[cfg(not(target_os = "linux"))]
pub use unavailable::{backend, block, eject, target_backend};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{PipeRead, available_space, ensure_unprivileged_gui, open_regular};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{PipeRead, available_space, ensure_unprivileged_gui, open_regular};

pub const fn physical_cards_available() -> bool {
    cfg!(target_os = "linux")
}

/// Native application cache location; image downloads never need card privileges.
pub fn cache_directory() -> anyhow::Result<std::path::PathBuf> {
    use std::{env, path::PathBuf};
    #[cfg(target_os = "macos")]
    let base = env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Caches"));
    #[cfg(windows)]
    let base = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(not(any(target_os = "macos", windows)))]
    let base = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")));
    Ok(base
        .ok_or_else(|| anyhow::anyhow!("no cache directory"))?
        .join("nibos-card-installer"))
}

#[cfg(test)]
mod tests {
    use std::{
        io::Read,
        process::{Command, Stdio},
        sync::mpsc,
        time::Duration,
    };
    #[test]
    fn regular_inputs_and_capacity_use_native_file_primitives() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input");
        std::fs::write(&path, b"fixture").unwrap();
        let mut file = super::open_regular(&path).unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"fixture");
        assert!(super::open_regular(dir.path()).is_err());
        assert!(super::available_space(dir.path()).unwrap() > 0);
    }
    #[test]
    fn quiet_child_pipe_remains_cancellable() {
        // Establish child startup independently of the pipe under test. On a cold
        // runner, interpreter startup is not evidence about read cancellation.
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("ready");
        let python = std::env::var_os("NIBOS_TEST_PYTHON")
            .unwrap_or_else(|| if cfg!(windows) { "python" } else { "python3" }.into());
        let diagnostics_path = dir.path().join("child-stderr");
        let diagnostics = std::fs::File::create(&diagnostics_path).unwrap();
        let mut child = Command::new(&python)
            .args([
                "-I", "-S", "-u", "-c",
                "import sys; open(sys.argv[1], 'wb').close(); sys.stdout.write('ready'); sys.stdout.flush(); sys.stdin.buffer.read(1)",
            ])
            .arg(&marker)
            .stderr(diagnostics)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let startup_deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !marker.exists() && std::time::Instant::now() < startup_deadline {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if !marker.exists() {
            let _ = child.kill();
            let status = child.wait().unwrap();
            panic!(
                "fixture did not start: interpreter={python:?}, child={status}, stderr={}",
                std::fs::read_to_string(&diagnostics_path).unwrap_or_default()
            );
        }
        let pipe = child.stdout.take().unwrap();
        let token = crate::cancel::Token::default();
        let signal = token.clone();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let mut pipe = crate::cancel::Reader::new(pipe, signal);
            let mut ready = [0; 5];
            let readiness = pipe.read_exact(&mut ready).and_then(|()| {
                if &ready == b"ready" {
                    Ok(())
                } else {
                    Err(std::io::Error::other("invalid child readiness bytes"))
                }
            });
            let started = readiness.is_ok();
            let _ = ready_tx.send(readiness);
            if started {
                let _ = result_tx.send(pipe.read(&mut [0]));
            }
        });
        let ready = ready_rx.recv_timeout(Duration::from_secs(3));
        let result = if matches!(&ready, Ok(Ok(()))) {
            std::thread::sleep(Duration::from_millis(50));
            token.request();
            Some(result_rx.recv_timeout(Duration::from_secs(3)))
        } else {
            None
        };
        // Kill/reap before asserting, including when the pipe oracle fails.
        let exited_before_cleanup = child.try_wait().unwrap();
        let _ = child.kill();
        child.wait().unwrap();
        worker.join().unwrap();
        assert!(
            matches!(&ready, Ok(Ok(()))),
            "child pipe readiness={ready:?}, interpreter={python:?}, exited before cleanup={exited_before_cleanup:?}, stderr={}",
            std::fs::read_to_string(&diagnostics_path).unwrap_or_default()
        );
        let error = anyhow::Error::new(
            result
                .unwrap()
                .expect("quiet read did not cancel within 3 seconds")
                .unwrap_err(),
        );
        assert!(crate::cancel::is_cancelled(&error), "{error:#}");
    }
    #[cfg(windows)]
    #[test]
    fn image_inputs_reject_device_namespaces_without_opening_them() {
        for path in [
            r"\\.\NibosNonexistentFixtureDevice",
            r"\\?\GLOBALROOT\NibosNonexistentFixtureObject",
        ] {
            let error = super::open_regular(std::path::Path::new(path)).unwrap_err();
            assert!(error.to_string().contains("device namespaces"));
        }
    }
}

#[cfg(windows)]
pub mod windows_bootstrap_gate;

#[cfg(windows)]
pub mod windows_control;

#[cfg(windows)]
pub mod windows_storage;

#[cfg(windows)]
pub mod windows_media;

#[cfg(windows)]
pub mod windows_install;
