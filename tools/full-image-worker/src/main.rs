//! Non-shipped owned-capability integration worker, never a media path opener.
//! Production physical-media admission remains unchanged and unqualified here.
use anyhow::{Result, ensure};

#[cfg(any(windows, target_os = "macos", test))]
mod backup_pipeline;

#[cfg(any(windows, target_os = "macos", test))]
const CAPACITY: u64 = 8 * 1024 * 1024 * 1024;

#[cfg(target_os = "macos")]
#[path = "../../../src/platform/macos_binding.rs"]
mod macos_binding;

fn guard() -> Result<()> {
    ensure!(
        cfg!(any(windows, target_os = "macos"))
            && std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
            && std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted")
            && std::env::var("NIBOS_FULL_IMAGE_APPROVED").as_deref() == Ok("true"),
        "requires the separately approved disposable 8 GiB native-image fixture"
    );
    Ok(())
}

#[cfg(any(windows, target_os = "macos"))]
mod owned {
    use super::*;
    use nibos_card_installer::{
        cancel::Token,
        native_install::PreparedInstall,
        native_transaction::{CardLease, Ready},
        provision::Settings,
    };
    use std::{
        fs::File,
        io::{self, Read, Seek, SeekFrom, Write},
        sync::atomic::AtomicBool,
    };

    #[cfg(target_os = "macos")]
    type Data = nibos_card_installer::platform::macos_claimed_io::ClaimedIo;
    #[cfg(windows)]
    type Data = nibos_card_installer::platform::sector_io::SectorIo<
        nibos_card_installer::platform::native_io::NativeFile,
    >;

    struct Owned(Data);
    impl Read for Owned {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            self.0.read(bytes)
        }
    }
    impl Write for Owned {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }
    impl Seek for Owned {
        fn seek(&mut self, offset: SeekFrom) -> io::Result<u64> {
            self.0.seek(offset)
        }
    }
    impl CardLease for Owned {
        fn capacity(&self) -> u64 {
            CAPACITY
        }
        fn revalidate(&mut self) -> Result<()> {
            self.0.revalidate()?;
            ensure!(
                self.0.geometry().capacity == CAPACITY,
                "owned capacity changed"
            );
            Ok(())
        }
        fn synchronize(&mut self) -> Result<()> {
            self.0.synchronize_incomplete()?;
            Ok(())
        }
        fn release(self) -> Result<()> {
            #[cfg(target_os = "macos")]
            self.0.release()?;
            #[cfg(windows)]
            drop(self.0);
            Ok(())
        }
    }

    fn take_capability() -> io::Result<File> {
        #[cfg(target_os = "macos")]
        {
            use std::os::fd::FromRawFd;
            // This worker exclusively consumes its inherited capability on stdin.
            Ok(unsafe { File::from_raw_fd(libc::STDIN_FILENO) })
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::FromRawHandle;
            use windows_sys::Win32::{
                Foundation::INVALID_HANDLE_VALUE,
                System::Console::{GetStdHandle, STD_INPUT_HANDLE},
            };
            let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
            ensure_handle(handle, INVALID_HANDLE_VALUE)?;
            Ok(unsafe { File::from_raw_handle(handle) })
        }
    }
    #[cfg(windows)]
    fn ensure_handle(
        handle: windows_sys::Win32::Foundation::HANDLE,
        invalid: windows_sys::Win32::Foundation::HANDLE,
    ) -> io::Result<()> {
        if handle.is_null() || handle == invalid {
            return Err(io::Error::other("missing owned full-image capability"));
        }
        Ok(())
    }

    fn parent_closed() -> Result<()> {
        let value = std::env::var("NIBOS_TEST_PREPARATION_GATE")?;
        #[cfg(target_os = "macos")]
        let mut pipe = {
            use std::os::fd::FromRawFd;
            let fd: i32 = value.parse()?;
            ensure!(fd >= 3, "gate aliases a standard stream");
            let mut metadata = std::mem::MaybeUninit::<libc::stat>::uninit();
            ensure!(
                unsafe { libc::fstat(fd, metadata.as_mut_ptr()) } == 0,
                "invalid gate"
            );
            ensure!(
                unsafe { metadata.assume_init() }.st_mode & libc::S_IFMT == libc::S_IFIFO,
                "gate is not a pipe"
            );
            unsafe { File::from_raw_fd(fd) }
        };
        #[cfg(windows)]
        let mut pipe = {
            use std::os::windows::io::FromRawHandle;
            use windows_sys::Win32::{
                Foundation::{HANDLE, INVALID_HANDLE_VALUE},
                Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType},
                System::Console::{
                    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
                },
            };
            let handle = value.parse::<usize>()? as HANDLE;
            ensure_handle(handle, INVALID_HANDLE_VALUE)?;
            ensure!(
                ![STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
                    .iter()
                    .any(|kind| unsafe { GetStdHandle(*kind) } == handle),
                "gate aliases a standard stream"
            );
            ensure!(
                unsafe { GetFileType(handle) } == FILE_TYPE_PIPE,
                "gate is not a pipe"
            );
            unsafe { File::from_raw_handle(handle) }
        };
        let mut marker = [0];
        pipe.read_exact(&mut marker)?;
        ensure!(
            marker == [b'C'] && pipe.read(&mut [0])? == 0,
            "parent capability handoff incomplete"
        );
        Ok(())
    }

    fn device(file: File, token: Token, writable: bool) -> Result<Owned> {
        #[cfg(target_os = "macos")]
        {
            use nibos_card_installer::platform::{
                macos_claim::Claim,
                macos_claimed_io::{ClaimedIo, DataAccess},
            };
            let (name, registry) = super::macos_binding::identity(&file, CAPACITY, None)?;
            let claim = Claim::acquire(&file, CAPACITY, registry, true, token)?;
            drop(file); // All preparation aliases have closed before O_EXLOCK.
            Ok(Owned(ClaimedIo::open_prepared(
                &name,
                CAPACITY,
                registry,
                if writable {
                    DataAccess::ReadWrite
                } else {
                    DataAccess::ReadOnly
                },
                claim,
            )?))
        }
        #[cfg(windows)]
        {
            let _ = (token, writable); // Windows parent transfers a kernel read-only backup handle.
            Ok(Owned(
                nibos_card_installer::platform::native_io::NativeFile::from_opened(file, CAPACITY)?,
            ))
        }
    }

    pub fn run(arguments: &[std::ffi::OsString]) -> Result<()> {
        guard()?;
        if arguments.len() == 1
            && (arguments[0] == "--owned-backup-complete"
                || arguments[0] == "--owned-backup-interrupt")
        {
            return backup(arguments[0] == "--owned-backup-interrupt");
        }
        ensure!(
            arguments.len() == 5 && arguments[0] == "--owned-supported-image",
            "fixed owned-image mode required"
        );
        let case = arguments[4]
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("invalid case"))?;
        ensure!(
            [
                "complete",
                "complete-no-provision",
                "wrong-confirmation",
                "cancel-before-write"
            ]
            .contains(&case),
            "unknown case"
        );
        ensure!(
            !nibos_card_installer::platform::physical_cards_available(),
            "native GUI gate must remain disabled"
        );
        let path = std::path::Path::new(&arguments[1]);
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| anyhow::anyhow!("invalid image name"))?;
        let digest = arguments[2]
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("invalid image digest"))?;
        let length = arguments[3]
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("invalid image length"))?
            .parse::<u64>()?;
        let source = nibos_card_installer::platform::open_regular(path)?;
        ensure!(
            source.metadata()?.len() == length,
            "compressed source size changed"
        );
        let token = Token::default();
        // Real source snapshot, XZ, hash and RG DS+ validator, BEFORE target access.
        let source = PreparedInstall::receive(name, digest, length, source, &token, |_| {})?;
        let image = source.review();
        let file = take_capability()?;
        parent_closed()?;
        let lease = device(file, token, true)?;
        let settings = if case == "complete-no-provision" {
            None
        } else {
            Settings::from_form(
                "nibOS CI network",
                "synthetic-only-password",
                "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIN5ZmKEUPNxLeq8mi7VYyk9F1oj1bV0G9Ae/s+H7Osnx nibos-ci",
            )?
        };
        let transaction = Ready::prepare(source, lease, settings)?;
        let confirmation = if case == "wrong-confirmation" {
            "wrong-fixture-confirmation".into()
        } else {
            transaction.review().confirmation.clone()
        };
        let cancel = AtomicBool::new(case == "cancel-before-write");
        let mut phases = Vec::new();
        let receipt = transaction.execute(&confirmation, &cancel, |p| {
            let phase = p.phase.as_str();
            if phases.last().is_none_or(|last| last != phase) {
                phases.push(phase.to_owned());
            }
        });
        println!(
            "{}",
            serde_json::json!({"owned_virtual_bytes":CAPACITY,"image":image,"case":case,
            "receipt":receipt,"phases":phases,"source_and_transaction_implementation":"product-library",
            "production_admission_tested":false,"installed_helper_used":false,
            "physical_reader_qualified":false,"normal_user_consent_qualified":false})
        );
        Ok(())
    }

    struct ReadOwned {
        data: Owned,
        read: std::sync::Arc<std::sync::atomic::AtomicU64>,
        released: std::sync::Arc<AtomicBool>,
        cancel: Token,
        interrupt: bool,
    }
    impl Read for ReadOwned {
        fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
            use std::sync::atomic::Ordering;
            let count = self.data.read(data)?;
            let total = self.read.fetch_add(count as u64, Ordering::SeqCst) + count as u64;
            if self.interrupt && total >= 1024 * 1024 {
                self.cancel.request();
            }
            Ok(count)
        }
    }
    impl Seek for ReadOwned {
        fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
            self.data.seek(position)
        }
    }
    impl nibos_card_installer::native_backup::ReadLease for ReadOwned {
        fn capacity(&self) -> u64 {
            CAPACITY
        }
        fn revalidate(&mut self) -> Result<()> {
            self.data.revalidate()
        }
        fn release(self) -> Result<()> {
            self.data.release()?;
            self.released
                .store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
    }
    fn backup(interrupt: bool) -> Result<()> {
        use std::sync::{
            Arc,
            atomic::{AtomicU64, Ordering},
        };
        ensure!(
            !nibos_card_installer::platform::physical_cards_available(),
            "native GUI gate must remain disabled"
        );
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        // Fixed exclusive fixture namespace from the compiled candidate, never a
        // caller destination or a generic privileged path-writing command.
        let directory = root.join("out/native-full-image-backup");
        std::fs::create_dir(&directory)?;
        let output = directory.join("card.img.xz");
        nibos_card_installer::backup::check_destination(&output, CAPACITY)?;
        let token = Token::default();
        let file = take_capability()?;
        parent_closed()?;
        let data = device(file, token.clone(), false)?;
        let read = Arc::new(AtomicU64::new(0));
        let released = Arc::new(AtomicBool::new(false));
        let source = ReadOwned {
            data,
            read: read.clone(),
            released: released.clone(),
            cancel: token.clone(),
            interrupt,
        };
        let result = super::backup_pipeline::run(source, CAPACITY, &output, &token);
        ensure!(
            released.load(Ordering::SeqCst),
            "backup source release not confirmed"
        );
        let digest = if interrupt {
            let error = result.expect_err("controlled backup cancellation must not publish");
            ensure!(
                nibos_card_installer::cancel::is_cancelled(&error),
                "unexpected backup failure: {error:#}"
            );
            ensure!(
                read.load(Ordering::SeqCst) == 1024 * 1024,
                "controlled backup stopped at unexpected boundary"
            );
            ensure!(
                std::fs::read_dir(&directory)?.next().is_none(),
                "interrupted backup left staged or completed files"
            );
            None
        } else {
            Some(result?)
        };
        println!(
            "{}",
            serde_json::json!({"kind":"owned-native-whole-card-backup","owned_virtual_bytes":CAPACITY,
            "case":if interrupt {"interrupted"} else {"complete"},"captured_bytes":read.load(Ordering::SeqCst),
            "raw_sha256":digest,"source_release_completed":true,"archive_published":!interrupt,
            "format":"nibos-card-backup-v1","read_only_capability":true,
            "installed_helper_used":false,"production_admission_tested":false,"hardware_qualified":false})
        );
        Ok(())
    }
}

fn main() -> Result<()> {
    guard()?;
    #[cfg(any(windows, target_os = "macos"))]
    owned::run(&std::env::args_os().skip(1).collect::<Vec<_>>())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn fixture_capacity_cannot_be_a_production_selection() {
        assert!(
            nibos_card_installer::media_policy::validate_card_capacity(super::CAPACITY).is_err()
        );
    }
    #[test]
    fn missing_explicit_approval_rejects_before_source_or_device_access() {
        // Dedicated child avoids changing process-global environment in parallel tests.
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["tests::guard_rejection_child", "--exact"])
            .env_remove("NIBOS_FULL_IMAGE_APPROVED")
            .env("NIBOS_FULL_IMAGE_GUARD_CHILD", "true")
            .status()
            .unwrap();
        assert!(child.success());
    }
    #[test]
    fn guard_rejection_child() {
        if std::env::var("NIBOS_FULL_IMAGE_GUARD_CHILD").as_deref() == Ok("true") {
            assert!(super::guard().is_err());
        }
    }
}
