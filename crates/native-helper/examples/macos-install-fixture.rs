//! Hosted, installed-pair source rejection proof; not a shipped command or GUI.
//! The actual Rust helper must reject malformed bytes or cancel before admission.
//! No admissible board image, real target or confirmation is supplied.
#[cfg(target_os = "macos")]
mod fixture {
    use anyhow::{Context, Result, ensure};
    use nibos_card_installer::{
        native_stream::{Command, Event, Intent, SOURCE_CHUNK, Source, Wire},
        native_transaction::Outcome,
        native_unix::AnonymousStream,
        platform::macos_media::Choice,
    };
    use std::{
        ffi::c_void,
        fs::File,
        io::{Read, Write},
        os::{
            fd::{AsFd, FromRawFd},
            unix::{fs::FileTypeExt, net::UnixStream},
        },
        path::Path,
        ptr::NonNull,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };
    const SOURCE_HASH: &str = "944044fe482bc4e91085c15c5a923a1b9e02eac98d3bce04997d6dbecd2a5b8d";
    // Valid CRC64 XZ of 64 KiB of sector-aligned zero bytes: no MBR/GPT.
    const INVALID_LAYOUT_XZ: &[u8] = &[
        0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00, 0x00, 0x04, 0xe6, 0xd6, 0xb4, 0x46, 0x02, 0x00, 0x21,
        0x01, 0x16, 0x00, 0x00, 0x00, 0x74, 0x2f, 0xe5, 0xa3, 0xe0, 0xff, 0xff, 0x00, 0x4c, 0x5d,
        0x00, 0x00, 0x6f, 0xfd, 0xff, 0xff, 0xa3, 0xb7, 0xff, 0x47, 0x3e, 0x48, 0x15, 0x72, 0x39,
        0x61, 0x51, 0xb8, 0x92, 0x28, 0xe6, 0xa3, 0x86, 0x07, 0xf9, 0xee, 0xe4, 0x1e, 0x82, 0xd3,
        0x2f, 0xc5, 0x3a, 0x3c, 0x01, 0x4b, 0xb1, 0x7e, 0xc9, 0x8a, 0x8a, 0x4d, 0x2f, 0xa3, 0x0d,
        0xd9, 0x7f, 0xa6, 0xe3, 0x8c, 0x23, 0x11, 0x53, 0xe0, 0x59, 0x18, 0xc5, 0x75, 0x8a, 0xe2,
        0x77, 0xf8, 0xb6, 0x94, 0x7f, 0x0c, 0x6a, 0xc0, 0xde, 0x74, 0x49, 0x64, 0x5c, 0x9e, 0x3a,
        0xd1, 0x00, 0x00, 0x5e, 0x65, 0x4f, 0x49, 0xca, 0x09, 0xaf, 0x26, 0x00, 0x01, 0x68, 0x80,
        0x80, 0x04, 0x00, 0x00, 0x9f, 0xf7, 0x44, 0x7c, 0xb1, 0xc4, 0x67, 0xfb, 0x02, 0x00, 0x00,
        0x00, 0x00, 0x04, 0x59, 0x5a,
    ];
    const INVALID_LAYOUT_HASH: &str =
        "4a6f3a6d1bc59c6ba082915cfd64a2cc07ce863f053a935ff517692e88f4a690";
    #[repr(C)]
    struct Monitor {
        context: *const c_void,
        lost: unsafe extern "C" fn(*const c_void),
        release: unsafe extern "C" fn(*const c_void),
    }
    unsafe extern "C" {
        fn nibos_macos_operation_preflight() -> i32;
        fn nibos_macos_operation_begin(
            form: *const u8,
            length: usize,
            monitor: Monitor,
            owner: *mut *mut c_void,
            descriptor: *mut i32,
        ) -> i32;
        fn nibos_macos_operation_activate(owner: *mut c_void) -> i32;
        fn nibos_macos_operation_finish(owner: *mut c_void) -> i32;
        fn nibos_macos_operation_abandon(owner: *mut c_void);
    }
    fn status(stage: &str, code: i32) -> Result<()> {
        // Fixed labels and numeric codes only; no form/buffer/OS text in logs.
        eprintln!("NIBOS_OPERATION_META={{\"stage\":\"{stage}\",\"code\":{code}}}");
        ensure!(
            code == 0,
            "native fixture {stage} failed with status {code}"
        );
        Ok(())
    }
    fn observed<T>(stage: &str, result: Result<T>) -> Result<T> {
        eprintln!(
            "NIBOS_OPERATION_META={{\"stage\":\"{stage}\",\"code\":{}}}",
            if result.is_ok() { 0 } else { libc::EIO }
        );
        result.context(stage.to_owned())
    }
    struct Form([u8; 32]);
    impl Drop for Form {
        fn drop(&mut self) {
            for byte in &mut self.0 {
                // SAFETY: live uniquely owned opaque credential storage.
                unsafe { std::ptr::write_volatile(byte, 0) };
            }
        }
    }
    unsafe extern "C" fn lost(raw: *const c_void) {
        // SAFETY: native owner serializes loss and release of this Arc reference.
        unsafe { &*raw.cast::<AtomicBool>() }.store(true, Ordering::SeqCst);
    }
    unsafe extern "C" fn release(raw: *const c_void) {
        // SAFETY: one into_raw reference, consumed by begin on every return path.
        drop(unsafe { Arc::from_raw(raw.cast::<AtomicBool>()) });
    }
    struct Session {
        owner: Option<NonNull<c_void>>,
        stream: Option<AnonymousStream>,
    }
    impl Session {
        fn begin(form: &Form) -> Result<Self> {
            // SAFETY: read-only exact protected installed-code checks, no dialog.
            status("code_self", unsafe { nibos_macos_operation_preflight() })?;
            let peer_lost = Arc::new(AtomicBool::new(false));
            let monitor = Monitor {
                context: Arc::into_raw(peer_lost.clone()).cast(),
                lost,
                release,
            };
            let mut owner = std::ptr::null_mut();
            let mut fd = -1;
            // SAFETY: exact input, initialized outputs, transferred monitor ref.
            status("operation_begin", unsafe {
                nibos_macos_operation_begin(
                    form.0.as_ptr(),
                    form.0.len(),
                    monitor,
                    &mut owner,
                    &mut fd,
                )
            })?;
            let mut session = Self {
                owner: NonNull::new(owner),
                stream: None,
            };
            // SAFETY: bridge returns a new uniquely owned CLOEXEC duplicate.
            let socket = (fd >= 0).then(|| unsafe { UnixStream::from_raw_fd(fd) });
            ensure!(
                session.owner.is_some(),
                "native operation returned no owner"
            );
            session.stream = Some(AnonymousStream::from_operation_stream(
                socket.context("native operation returned no descriptor")?,
                peer_lost,
            )?);
            // SAFETY: same retained unique session, after endpoint validation.
            status("operation_activate", unsafe {
                nibos_macos_operation_activate(owner)
            })?;
            Ok(session)
        }
        fn channel(&mut self) -> Result<AnonymousStream> {
            self.stream
                .take()
                .context("fixture stream already transferred")
        }
        fn finish(mut self) -> Result<()> {
            ensure!(self.stream.is_none(), "fixture stream was not transferred");
            let owner = self
                .owner
                .take()
                .context("fixture session already consumed")?;
            // SAFETY: consume this owner only after all controller aliases close.
            status("operation_finish", unsafe {
                nibos_macos_operation_finish(owner.as_ptr())
            })
        }
    }
    impl Drop for Session {
        fn drop(&mut self) {
            drop(self.stream.take());
            if let Some(owner) = self.owner.take() {
                // SAFETY: consume unique owner, signal cooperative cancellation.
                unsafe { nibos_macos_operation_abandon(owner.as_ptr()) };
            }
        }
    }
    fn absent_target() -> Result<()> {
        for path in ["/dev/disk4294967295", "/dev/rdisk4294967295"] {
            match Path::new(path).symlink_metadata() {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                _ => anyhow::bail!("nonexistent fixture target cannot be established"),
            }
        }
        Ok(())
    }
    pub fn run() -> Result<()> {
        ensure!(
            std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
                && std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted"),
            "source fixture requires an approved disposable hosted runner"
        );
        // SAFETY: process-local core limit, UID observation and signal disposition.
        unsafe {
            ensure!(libc::geteuid() != 0, "controller must be an ordinary user");
            let limit = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            ensure!(
                libc::setrlimit(libc::RLIMIT_CORE, &limit) == 0,
                "disable fixture core dumps"
            );
            ensure!(
                libc::signal(libc::SIGPIPE, libc::SIG_IGN) != libc::SIG_ERR,
                "configure fixture pipe failure"
            );
        }
        let args: Vec<_> = std::env::args().skip(1).collect();
        ensure!(args.len() == 1, "source fixture requires one fixed case");
        let case = args[0].as_str();
        ensure!(
            matches!(
                case,
                "--wrong-digest"
                    | "--invalid-xz"
                    | "--invalid-layout"
                    | "--cancel-upload"
                    | "--backup-absent-target"
                    | "--eject-absent-target"
            ),
            "unsupported source fixture case"
        );
        absent_target()?; // metadata on fixed absent names only, never a device open.
        let stdin = std::io::stdin();
        let mut input = File::from(stdin.as_fd().try_clone_to_owned()?);
        ensure!(
            input.metadata()?.file_type().is_fifo(),
            "form must arrive through an anonymous pipe"
        );
        let mut form = Form([0; 32]);
        input.read_exact(&mut form.0)?;
        let mut session = Session::begin(&form)?;
        let channel = session.channel()?;
        // Each direction starts at sequence 1. The logical reader shares the
        // same retained descriptor but owns an independent wire counter.
        let reader = channel.reader(Arc::new(AtomicBool::new(false)))?;
        let mut outgoing = Wire::new(channel);
        let mut incoming = Wire::new(reader);
        if case == "--eject-absent-target" {
            use nibos_card_installer::native_eject_stream as eject;
            eject::begin(
                &mut outgoing,
                eject::Intent {
                    card: Choice {
                        bsd_name: "disk4294967295".into(),
                        registry_id: 1,
                        capacity: 32_000_000_000,
                    },
                    large_target_acknowledged: false,
                    allow_unmount: true,
                },
            )?;
            let eject::Event::Result { receipt } =
                observed("eject_receipt", incoming.receive::<eject::Event>())?;
            ensure!(
                receipt.outcome == Outcome::Failed
                    && !receipt.card_may_be_incomplete
                    && receipt.error.is_some(),
                "absent eject target was not rejected"
            );
            status("eject_target_rejection", 0)?;
            observed("wire_ack", outgoing.send(eject::Command::Acknowledge {}))?;
            drop(incoming);
            drop(outgoing);
            session.finish()?;
            return finish_issuer(&mut input);
        }
        if case == "--backup-absent-target" {
            use nibos_card_installer::native_backup_stream as backup;
            backup::begin(
                &mut outgoing,
                backup::Intent {
                    card: Choice {
                        bsd_name: "disk4294967295".into(),
                        registry_id: 1,
                        capacity: 32_000_000_000,
                    },
                    expected_bytes: 32_000_000_000,
                    large_target_acknowledged: false,
                    allow_unmount: true,
                },
            )?;
            match observed("backup_receipt", incoming.receive::<backup::Event>())? {
                backup::Event::Result {
                    outcome,
                    capture,
                    error,
                    ..
                } => {
                    ensure!(
                        outcome == Outcome::Failed && capture.is_none() && error.is_some(),
                        "absent backup target was not rejected"
                    );
                }
                backup::Event::Chunk { .. } => {
                    anyhow::bail!("absent backup target returned card bytes")
                }
            }
            status("backup_target_rejection", 0)?;
            observed("wire_ack", outgoing.send(backup::Command::Acknowledge {}))?;
            drop(incoming);
            drop(outgoing);
            session.finish()?;
            return finish_issuer(&mut input);
        }
        let invalid_layout = case == "--invalid-layout";
        let source_bytes = if invalid_layout {
            INVALID_LAYOUT_XZ.len()
        } else {
            4 * SOURCE_CHUNK
        };
        outgoing.send(Command::Begin {
            intent: Intent {
                source: Source {
                    name: "dslot-ci-invalid-rg-ds-plus.img.xz".into(),
                    compressed_sha256: if case == "--wrong-digest" {
                        "0".repeat(64)
                    } else if invalid_layout {
                        INVALID_LAYOUT_HASH.into()
                    } else {
                        SOURCE_HASH.into()
                    },
                    compressed_bytes: source_bytes as u64,
                },
                card: Choice {
                    bsd_name: "disk4294967295".into(),
                    registry_id: 1,
                    capacity: 32_000_000_000,
                },
                large_target_acknowledged: false,
                allow_unmount: true,
                settings: None,
            },
        })?;
        outgoing.send(Command::<Choice>::Chunk {
            bytes: if invalid_layout {
                INVALID_LAYOUT_XZ.to_vec()
            } else {
                vec![0x5a; SOURCE_CHUNK]
            },
        })?;
        if case == "--cancel-upload" {
            outgoing.send(Command::<Choice>::Cancel {})?;
        } else {
            if !invalid_layout {
                for _ in 1..4 {
                    outgoing.send(Command::<Choice>::Chunk {
                        bytes: vec![0x5a; SOURCE_CHUNK],
                    })?;
                }
            }
            outgoing.send(Command::<Choice>::End {})?;
        }
        let receipt = loop {
            match observed("wire_receipt", incoming.receive::<Event>())? {
                Event::Checking { .. } => (),
                Event::Result { receipt } => break receipt,
                Event::Ready { .. } | Event::Progress { .. } => {
                    anyhow::bail!("malformed source reached native admission")
                }
            }
        };
        ensure!(
            receipt.outcome
                == if case == "--cancel-upload" {
                    Outcome::Cancelled
                } else {
                    Outcome::Failed
                },
            "source fixture did not return the expected terminal outcome"
        );
        ensure!(
            receipt.cleanup_completed && !receipt.card_may_be_incomplete && receipt.error.is_some(),
            "source fixture cleanup or non-mutation is unknown"
        );
        if case == "--wrong-digest" || case == "--invalid-xz" || invalid_layout {
            let expected = if case == "--wrong-digest" {
                "SHA-256"
            } else if invalid_layout {
                "missing MBR signature"
            } else {
                "decompress image"
            };
            status(
                "source_error_kind",
                if receipt
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains(expected))
                {
                    0
                } else {
                    libc::EPROTO
                },
            )?;
        }
        status("source_receipt", 0)?;
        observed("wire_ack", outgoing.send(Command::<Choice>::Acknowledge {}))?;
        drop(incoming);
        drop(outgoing);
        session.finish()?;
        finish_issuer(&mut input)
    }
    fn finish_issuer(input: &mut File) -> Result<()> {
        // Original grant lives in a separate protected fixture issuer. Close that
        // owner after helper cleanup and require notification plus process EOF.
        std::io::stdout().write_all(b"R")?;
        std::io::stdout().flush()?;
        let mut signal = [0];
        input.read_exact(&mut signal)?;
        ensure!(
            signal == [b'F'] && input.read(&mut signal)? == 0,
            "issuer reference cleanup not observed"
        );
        absent_target()?;
        Ok(())
    }
}
#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    fixture::run()
}
#[cfg(not(target_os = "macos"))]
fn main() -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "the installed source fixture requires macOS",
    ))
}
