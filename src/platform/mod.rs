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

pub mod unavailable;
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
        let python = if cfg!(windows) { "python" } else { "python3" };
        let mut child = Command::new(python)
            .args([
                "-u",
                "-c",
                "import sys,time; sys.stdout.write('ready'); sys.stdout.flush(); time.sleep(20)",
            ])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let pipe = child.stdout.take().unwrap();
        let token = crate::cancel::Token::default();
        let signal = token.clone();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let mut pipe = crate::cancel::Reader::new(pipe, signal);
            let mut ready = [0; 5];
            pipe.read_exact(&mut ready).unwrap();
            assert_eq!(&ready, b"ready");
            ready_tx.send(()).unwrap();
            result_tx.send(pipe.read(&mut [0])).unwrap();
        });
        let ready = ready_rx.recv_timeout(Duration::from_secs(5));
        if ready.is_ok() {
            std::thread::sleep(Duration::from_millis(50));
            token.request();
        }
        let result = result_rx.recv_timeout(Duration::from_secs(3));
        // Bounded cleanup also releases a broken reader oracle before joining it.
        child.kill().unwrap();
        child.wait().unwrap();
        worker.join().unwrap();
        ready.unwrap();
        let error = anyhow::Error::new(result.unwrap().unwrap_err());
        assert!(crate::cancel::is_cancelled(&error));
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
