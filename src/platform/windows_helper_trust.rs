//! Read-only installed-helper checks. No launcher, elevation, device or caller path API.
use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io, mem,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, BorrowedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr,
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_INSUFFICIENT_BUFFER, GENERIC_ALL, GENERIC_WRITE, GetLastError, LocalFree,
        },
        Security::{
            ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation,
            Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT},
            CreateWellKnownSid, DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetAclInformation,
            GetLengthSid, INHERIT_ONLY_ACE, IsValidAcl, IsValidSid, LookupAccountNameW,
            OWNER_SECURITY_INFORMATION, PSID, WELL_KNOWN_SID_TYPE, WinBuiltinAdministratorsSid,
            WinLocalSystemSid,
        },
        Storage::FileSystem::{
            DELETE, FILE_APPEND_DATA, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_DELETE_CHILD, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_SHARE_READ,
            FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA, FileIdInfo, GetFileAttributesW,
            GetFileInformationByHandleEx, WRITE_DAC, WRITE_OWNER,
        },
        System::{
            Com::CoTaskMemFree,
            SystemServices::{
                ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE, ACCESS_DENIED_CALLBACK_ACE_TYPE,
                ACCESS_DENIED_CALLBACK_OBJECT_ACE_TYPE, ACCESS_DENIED_OBJECT_ACE_TYPE,
            },
        },
        UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath},
    },
    core::GUID,
};

fn wide(path: &Path) -> Result<Vec<u16>> {
    let mut value: Vec<_> = path.as_os_str().encode_wide().collect();
    ensure!(!value.contains(&0), "invalid helper component path");
    value.push(0);
    Ok(value)
}
fn known_folder(folder: &GUID) -> Result<PathBuf> {
    struct ComPath(*mut u16);
    impl Drop for ComPath {
        fn drop(&mut self) {
            unsafe {
                CoTaskMemFree(self.0.cast());
            }
        }
    }
    let mut pointer = ptr::null_mut();
    // SAFETY: fixed native folder ID, null current-user token and initialized output.
    let code = unsafe { SHGetKnownFolderPath(folder, 0, ptr::null_mut(), &mut pointer) };
    let allocation = ComPath(pointer);
    ensure!(
        code >= 0 && !pointer.is_null(),
        "cannot resolve native helper installation folder ({code:#x})"
    );
    let mut length = 0;
    while length < 32768 && unsafe { *pointer.add(length) } != 0 {
        length += 1;
    }
    ensure!(length < 32768, "invalid native installation folder length");
    // SAFETY: successful shell-allocated, terminated native path remains alive until copied.
    let path = PathBuf::from(OsString::from_wide(unsafe {
        std::slice::from_raw_parts(pointer, length)
    }));
    drop(allocation);
    Ok(path)
}

struct Sid(Vec<usize>);
impl Sid {
    fn pointer(&self) -> PSID {
        self.0.as_ptr().cast_mut().cast()
    }
    fn well_known(kind: WELL_KNOWN_SID_TYPE) -> Result<Self> {
        let mut sid = Self(vec![0; 72_usize.div_ceil(mem::size_of::<usize>())]);
        let mut size = (sid.0.len() * mem::size_of::<usize>()) as u32;
        // SAFETY: aligned bounded SID allocation; native function initializes it.
        ensure!(
            unsafe {
                CreateWellKnownSid(kind, ptr::null_mut(), sid.0.as_mut_ptr().cast(), &mut size)
            } != 0,
            "cannot resolve trusted native principal: {}",
            io::Error::last_os_error()
        );
        Ok(sid)
    }
    fn trusted_installer() -> Result<Self> {
        let name: Vec<u16> = "NT SERVICE\\TrustedInstaller\0".encode_utf16().collect();
        let (mut size, mut domain_size, mut kind) = (0, 0, 0);
        // SAFETY: null/zero buffers request sizes for a fixed local service principal only.
        let first = unsafe {
            LookupAccountNameW(
                ptr::null(),
                name.as_ptr(),
                ptr::null_mut(),
                &mut size,
                ptr::null_mut(),
                &mut domain_size,
                &mut kind,
            )
        };
        let error = unsafe { GetLastError() };
        ensure!(
            first == 0
                && error == ERROR_INSUFFICIENT_BUFFER
                && (8..=68).contains(&size)
                && domain_size <= 1024,
            "cannot size the local TrustedInstaller principal (Windows status {error})"
        );
        let mut sid = Self(vec![0; (size as usize).div_ceil(mem::size_of::<usize>())]);
        let mut domain = vec![0; domain_size as usize];
        // SAFETY: aligned native SID and bounded domain outputs use the successful sizing response.
        ensure!(
            unsafe {
                LookupAccountNameW(
                    ptr::null(),
                    name.as_ptr(),
                    sid.0.as_mut_ptr().cast(),
                    &mut size,
                    domain.as_mut_ptr(),
                    &mut domain_size,
                    &mut kind,
                )
            } != 0,
            "cannot resolve the local TrustedInstaller principal"
        );
        ensure!(
            unsafe { IsValidSid(sid.pointer()) } != 0,
            "invalid trusted service principal"
        );
        Ok(sid)
    }
}
struct Trusted(Vec<Sid>);
impl Trusted {
    fn load() -> Result<Self> {
        Ok(Self(vec![
            Sid::well_known(WinLocalSystemSid)?,
            Sid::well_known(WinBuiltinAdministratorsSid)?,
            Sid::trusted_installer()?,
        ]))
    }
    fn contains(&self, sid: PSID) -> bool {
        // SAFETY: owner/ACE SID belongs to the live validated native descriptor.
        !sid.is_null()
            && unsafe { IsValidSid(sid) } != 0
            && self
                .0
                .iter()
                .any(|trusted| unsafe { EqualSid(sid, trusted.pointer()) } != 0)
    }
}

fn dangerous_rights(mask: u32, directory: bool) -> bool {
    let mutable = DELETE
        | FILE_DELETE_CHILD
        | FILE_WRITE_ATTRIBUTES
        | FILE_WRITE_EA
        | WRITE_DAC
        | WRITE_OWNER
        | GENERIC_ALL
        | GENERIC_WRITE;
    // Adding a new sibling is not permission to replace an existing protected child.
    // Every existing component is checked separately, including child DELETE rights.
    mask & (mutable
        | if directory {
            0
        } else {
            FILE_WRITE_DATA | FILE_APPEND_DATA
        })
        != 0
}

fn check_dacl(dacl: *mut ACL, trusted: &Trusted, directory: bool) -> Result<()> {
    ensure!(
        !dacl.is_null() && unsafe { IsValidAcl(dacl) } != 0,
        "helper has an absent or invalid DACL"
    );
    let mut info = ACL_SIZE_INFORMATION::default();
    // SAFETY: valid OS-returned ACL; correctly sized native information output.
    ensure!(
        unsafe {
            GetAclInformation(
                dacl,
                (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
                mem::size_of_val(&info) as u32,
                AclSizeInformation,
            )
        } != 0
            && info.AceCount <= 4096,
        "cannot inspect bounded helper DACL"
    );
    for index in 0..info.AceCount {
        let mut ace = ptr::null_mut();
        // SAFETY: index is within the validated native ACL; descriptor remains owned by caller.
        ensure!(
            unsafe { GetAce(dacl, index, &mut ace) } != 0 && !ace.is_null(),
            "cannot inspect helper access entry"
        );
        let header = unsafe { ptr::read_unaligned(ace.cast::<ACE_HEADER>()) };
        if u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 {
            continue;
        }
        match u32::from(header.AceType) {
            ACCESS_DENIED_ACE_TYPE
            | ACCESS_DENIED_OBJECT_ACE_TYPE
            | ACCESS_DENIED_CALLBACK_ACE_TYPE
            | ACCESS_DENIED_CALLBACK_OBJECT_ACE_TYPE => (),
            ACCESS_ALLOWED_ACE_TYPE => {
                ensure!(header.AceSize >= 16, "invalid helper allow-entry size");
                let mask = unsafe { ptr::read_unaligned(ace.cast::<u8>().add(4).cast::<u32>()) };
                if !dangerous_rights(mask, directory) {
                    continue;
                }
                let sid = unsafe { ace.cast::<u8>().add(8).cast() };
                let size = unsafe { GetLengthSid(sid) };
                ensure!(
                    (8..=68).contains(&size)
                        && size <= u32::from(header.AceSize) - 8
                        && trusted.contains(sid),
                    "helper path grants modification or replacement to an untrusted principal"
                );
            }
            _ => anyhow::bail!("unsupported helper access-entry semantics"),
        }
    }
    Ok(())
}

fn check_path(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute()
            && matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
            && path.components().all(|c| matches!(
                c,
                Component::Prefix(_) | Component::RootDir | Component::Normal(_)
            )),
        "helper needs an absolute local installation path without aliases"
    );
    let trusted = Trusted::load()?;
    let ancestors: Vec<_> = path.ancestors().filter(|p| p.has_root()).collect();
    for (index, component) in ancestors.iter().enumerate().rev() {
        let name = wide(component)?;
        let attributes = unsafe { GetFileAttributesW(name.as_ptr()) };
        ensure!(
            attributes != u32::MAX,
            "cannot inspect helper component: {}",
            io::Error::last_os_error()
        );
        ensure!(
            attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "helper path contains a reparse point"
        );
        let directory = attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
        ensure!(
            directory == (index != 0),
            "unexpected helper component type"
        );
        let (mut owner, mut dacl, mut descriptor) =
            (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        // SAFETY: terminated native path; all returned pointers refer to one LocalAlloc descriptor.
        let code = unsafe {
            GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                &mut dacl,
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        struct Descriptor(*mut core::ffi::c_void);
        impl Drop for Descriptor {
            fn drop(&mut self) {
                unsafe {
                    LocalFree(self.0);
                }
            }
        }
        let _owned = Descriptor(descriptor);
        ensure!(
            code == 0 && !descriptor.is_null(),
            "cannot inspect helper security descriptor ({code})"
        );
        ensure!(
            trusted.contains(owner),
            "helper component is not owned by a trusted administrator principal"
        );
        check_dacl(dacl, &trusted, directory)
            .with_context(|| format!("helper security at ancestor distance {index}"))?;
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
struct Identity(u64, [u8; 16]);
fn identity(file: &File) -> Result<Identity> {
    let mut info = FILE_ID_INFO::default();
    // SAFETY: live retained file and exactly sized native identity output.
    ensure!(
        unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&mut info as *mut FILE_ID_INFO).cast(),
                mem::size_of_val(&info) as u32,
            )
        } != 0,
        "cannot inspect retained helper identity: {}",
        io::Error::last_os_error()
    );
    Ok(Identity(info.VolumeSerialNumber, info.FileId.Identifier))
}

/// A read-only executable claim. It grants no authorization and cannot launch or access a card.
/// No Clone, serialization, caller-selected path or raw-handle export.
pub struct InstalledHelper {
    file: File,
    path: PathBuf,
    identity: Identity,
    valid: bool,
}
impl InstalledHelper {
    pub fn open() -> Result<Self> {
        let path = known_folder(&FOLDERID_ProgramFiles)?
            .join("nibOS Card Installer")
            .join("nibos-card-helper.exe");
        check_path(&path)
            .context("install the matching administrator-controlled Windows helper")?;
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        let metadata = file.metadata()?;
        ensure!(
            metadata.is_file() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "installed helper is not a regular executable"
        );
        let identity = identity(&file)?;
        let mut result = Self {
            file,
            path,
            identity,
            valid: true,
        };
        result.revalidate()?;
        Ok(result)
    }
    pub fn checked_path(&mut self) -> Result<&Path> {
        self.revalidate()?;
        Ok(&self.path)
    }
    pub fn revalidate(&mut self) -> Result<()> {
        ensure!(self.valid, "installed helper claim is invalidated");
        let result = (|| {
            check_path(&self.path)?;
            let current = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&self.path)?;
            ensure!(
                identity(&self.file)? == self.identity && identity(&current)? == self.identity,
                "installed helper identity changed"
            );
            Ok(())
        })();
        if result.is_err() {
            self.valid = false;
        }
        result
    }
    pub fn verify_process_image(&mut self, process: BorrowedHandle<'_>) -> Result<()> {
        use windows_sys::Win32::System::Threading::QueryFullProcessImageNameW;
        self.revalidate()?;
        let result = (|| {
            let mut name = vec![0; 32768];
            let mut size = name.len() as u32;
            // SAFETY: borrowed OS-returned process handle and bounded writable path buffer.
            ensure!(
                unsafe {
                    QueryFullProcessImageNameW(
                        process.as_raw_handle(),
                        0,
                        name.as_mut_ptr(),
                        &mut size,
                    )
                } != 0
                    && size > 0
                    && (size as usize) < name.len(),
                "cannot verify launched helper image: {}",
                io::Error::last_os_error()
            );
            let path = PathBuf::from(OsString::from_wide(&name[..size as usize]));
            let file = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)?;
            ensure!(
                identity(&file)? == self.identity,
                "launched process image differs from the retained helper"
            );
            Ok(())
        })();
        if result.is_err() {
            self.valid = false;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protected_native_executable_is_readable_but_user_owned_paths_are_rejected() {
        use windows_sys::Win32::UI::Shell::FOLDERID_System;
        let system = known_folder(&FOLDERID_System).unwrap();
        let path = system.join("cmd.exe");
        check_path(&path).unwrap();
        let file = File::open(&path).unwrap();
        let mut held = InstalledHelper {
            identity: identity(&file).unwrap(),
            file,
            path,
            valid: true,
        };
        held.revalidate().unwrap();
        let mut process = std::process::Command::new(held.checked_path().unwrap())
            .args(["/d", "/q", "/c", "set /p nibos_identity_fixture="])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        use std::os::windows::io::AsHandle;
        let verified = held.verify_process_image(process.as_handle());
        // Explicit input completes the fixed builtin; do not rely on EOF or a
        // heavyweight PowerShell startup while the full suite runs in parallel.
        use std::io::Write;
        let released = process.stdin.as_mut().unwrap().write_all(b"done\r\n");
        drop(process.stdin.take());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            if process.try_wait().unwrap().is_some() {
                break;
            }
            if std::time::Instant::now() >= deadline {
                let _ = process.kill();
                let _ = process.wait();
                panic!("native identity fixture timed out");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        released.unwrap();
        verified.unwrap();
        held.path = system.join("where.exe");
        assert!(
            held.revalidate().is_err(),
            "another protected executable is still a different object"
        );
        held.path = system.join("cmd.exe");
        assert!(
            held.checked_path().is_err(),
            "restoring a path cannot revive an invalid claim"
        );
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nibos-card-helper.exe");
        std::fs::write(&file, b"not executable").unwrap();
        assert!(check_path(&file).is_err());
        assert!(check_path(Path::new("relative.exe")).is_err());
        assert!(check_path(Path::new("C:\\Windows\\..\\fake.exe")).is_err());
    }
    #[test]
    fn sibling_creation_does_not_imply_replacement_but_all_file_mutation_is_rejected() {
        assert!(!dangerous_rights(FILE_WRITE_DATA | FILE_APPEND_DATA, true));
        assert!(dangerous_rights(FILE_WRITE_DATA, false));
        for right in [
            DELETE,
            FILE_DELETE_CHILD,
            FILE_WRITE_ATTRIBUTES,
            FILE_WRITE_EA,
            WRITE_DAC,
            WRITE_OWNER,
            GENERIC_ALL,
            GENERIC_WRITE,
        ] {
            assert!(dangerous_rights(right, true));
            assert!(dangerous_rights(right, false));
        }
    }
    #[test]
    fn native_acl_grants_cannot_turn_user_write_access_into_trusted_code() {
        use windows_sys::Win32::Security::{
            Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityDescriptorDacl,
        };
        let trusted = Trusted::load().unwrap();
        for (sddl, directory, accepted) in [
            ("D:P(A;;FR;;;BU)", false, true),
            ("D:P(A;;FW;;;BU)", false, false),
            ("D:P(A;;GA;;;BA)", false, true),
            ("D:P(A;;0x00000004;;;BU)", true, true),
            ("D:P(A;;0x00000004;;;BU)", false, false),
            ("D:P(A;;WD;;;BU)", true, false),
            ("D:NO_ACCESS_CONTROL", false, false),
        ] {
            let text: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
            let mut descriptor = ptr::null_mut();
            // SAFETY: fixed test SDDL; returned allocation is owned until after DACL inspection.
            assert_ne!(
                unsafe {
                    ConvertStringSecurityDescriptorToSecurityDescriptorW(
                        text.as_ptr(),
                        1,
                        &mut descriptor,
                        ptr::null_mut(),
                    )
                },
                0
            );
            let (mut present, mut defaulted, mut dacl) = (0, 0, ptr::null_mut());
            assert_ne!(
                unsafe {
                    GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted)
                },
                0
            );
            let result = check_dacl(dacl, &trusted, directory).is_ok();
            unsafe {
                LocalFree(descriptor);
            }
            assert_eq!(result, accepted, "native ACL contract: {sddl}");
        }
    }
    #[test]
    fn native_install_folder_is_not_selected_by_process_environment() {
        const EXPECTED: &str = "NIBOS_TRUST_EXPECTED_FOLDER";
        if let Some(expected) = std::env::var_os(EXPECTED) {
            assert_eq!(
                known_folder(&FOLDERID_ProgramFiles).unwrap(),
                PathBuf::from(expected)
            );
            return;
        }
        let expected = known_folder(&FOLDERID_ProgramFiles).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("native_install_folder_is_not_selected_by_process_environment")
            .arg("--nocapture")
            .env(EXPECTED, expected)
            .env("ProgramFiles", folder.path())
            .env("ProgramW6432", folder.path())
            .env("ProgramFiles(x86)", folder.path())
            .env("SystemDrive", "Z:")
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("native folder fixture timed out");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert!(status.success());
    }
}
