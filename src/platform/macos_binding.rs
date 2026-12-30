//! Read-only IOMedia cross-check for an already held raw descriptor. This does
//! not claim, unmount, authorize or open a disk. Its producer still owns admission.
use core_foundation::{
    base::{CFAllocatorRef, CFType, CFTypeRef, TCFType},
    boolean::CFBoolean,
    dictionary::{CFDictionaryRef, CFMutableDictionaryRef},
    number::CFNumber,
    string::{CFString, CFStringRef},
};
use std::{
    ffi::{CString, c_char},
    fs::{self, File},
    io,
    os::unix::fs::{FileTypeExt, MetadataExt},
    ptr,
};

#[cfg_attr(target_os = "macos", link(name = "IOKit", kind = "framework"))]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> CFMutableDictionaryRef;
    fn IOBSDNameMatching(port: u32, options: u32, name: *const c_char) -> CFMutableDictionaryRef;
    fn IOServiceGetMatchingService(port: u32, matching: CFDictionaryRef) -> u32;
    fn IOServiceGetMatchingServices(
        port: u32,
        matching: CFDictionaryRef,
        iterator: *mut u32,
    ) -> i32;
    fn IOIteratorNext(iterator: u32) -> u32;
    fn IOIteratorIsValid(iterator: u32) -> u32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IORegistryEntryGetRegistryEntryID(entry: u32, id: *mut u64) -> i32;
    fn IORegistryEntryCreateCFProperty(
        entry: u32,
        key: CFStringRef,
        allocator: CFAllocatorRef,
        options: u32,
    ) -> CFTypeRef;
}
struct Object(u32);
impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: each Object owns one nonzero IOKit reference.
        unsafe {
            IOObjectRelease(self.0);
        }
    }
}
fn property(object: &Object, key: &'static str) -> Option<CFType> {
    let key = CFString::from_static_string(key);
    // SAFETY: retained registry object and CFString; Create transfers ownership.
    let raw = unsafe {
        IORegistryEntryCreateCFProperty(object.0, key.as_concrete_TypeRef(), ptr::null(), 0)
    };
    if raw.is_null() {
        None
    } else {
        Some(unsafe { CFType::wrap_under_create_rule(raw) })
    }
}
fn whole_name(name: &str) -> bool {
    name.len() <= 32
        && name
            .strip_prefix("disk")
            .is_some_and(|s| s.parse::<u32>().is_ok_and(|n| n.to_string() == s))
}
fn inspect(object: &Object, file: &File, capacity: u64) -> io::Result<Option<(String, u64)>> {
    if property(object, "Whole")
        .and_then(|p| p.downcast::<CFBoolean>())
        .map(bool::from)
        != Some(true)
    {
        return Ok(None);
    }
    let name = property(object, "BSD Name")
        .and_then(|p| p.downcast::<CFString>())
        .filter(|p| p.char_len() <= 32)
        .ok_or_else(|| io::Error::other("IOMedia lacks bounded BSD identity"))?
        .to_string();
    if !whole_name(&name) {
        return Err(io::Error::other("invalid whole IOMedia BSD name"));
    }
    let opened = file.metadata()?;
    // Metadata only: never follow a symlink or open a second raw device. The
    // namespace is cross-checked against the held descriptor, not caller text.
    let current = match fs::symlink_metadata(format!("/dev/r{name}")) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !current.file_type().is_char_device()
        || !opened.file_type().is_char_device()
        || (current.dev(), current.ino(), current.rdev())
            != (opened.dev(), opened.ino(), opened.rdev())
    {
        return Ok(None);
    }
    let size = property(object, "Size")
        .and_then(|p| p.downcast::<CFNumber>())
        .and_then(|p| p.to_i64())
        .and_then(|n| u64::try_from(n).ok());
    if size != Some(capacity) {
        return Err(io::Error::other("IOMedia and opened raw capacity differ"));
    }
    let mut identity = 0;
    // SAFETY: live registry object, initialized writable identity output.
    if unsafe { IORegistryEntryGetRegistryEntryID(object.0, &mut identity) } != 0 || identity == 0 {
        return Err(io::Error::other("IOMedia registry identity unavailable"));
    }
    Ok(Some((name, identity)))
}

pub(crate) fn identity(
    file: &File,
    capacity: u64,
    name: Option<&str>,
) -> io::Result<(String, u64)> {
    if !file.metadata()?.file_type().is_char_device() {
        return Err(io::Error::other(
            "IOMedia binding requires a held raw descriptor",
        ));
    }
    if let Some(name) = name {
        if !whole_name(name) {
            return Err(io::Error::other("invalid retained BSD name"));
        }
        let c_name = CString::new(name).map_err(io::Error::other)?;
        // SAFETY: validated terminated BSD name. MatchingService consumes the
        // created dictionary; a nonzero result transfers one object reference.
        let matching = unsafe { IOBSDNameMatching(0, 0, c_name.as_ptr()) };
        if matching.is_null() {
            return Err(io::Error::other("cannot allocate IOMedia lookup"));
        }
        let raw = unsafe { IOServiceGetMatchingService(0, matching.cast_const()) };
        if raw == 0 {
            return Err(io::Error::other("retained IOMedia disappeared"));
        }
        return inspect(&Object(raw), file, capacity)?
            .filter(|(bsd, _)| bsd == name)
            .ok_or_else(|| io::Error::other("retained raw IOMedia changed"));
    }
    // The initial descriptor has no caller pathname. Resolve it through a
    // bounded registry walk; subsequent checks use only its retained BSD name.
    let matching = unsafe { IOServiceMatching(c"IOMedia".as_ptr()) };
    if matching.is_null() {
        return Err(io::Error::other("cannot allocate IOMedia query"));
    }
    let mut raw = 0;
    if unsafe { IOServiceGetMatchingServices(0, matching.cast_const(), &mut raw) } != 0 || raw == 0
    {
        return Err(io::Error::other(
            "cannot enumerate IOMedia for held descriptor",
        ));
    }
    let iterator = Object(raw);
    let mut found = None;
    let mut visited = 0;
    loop {
        let raw = unsafe { IOIteratorNext(iterator.0) };
        if raw == 0 {
            break;
        }
        let object = Object(raw);
        visited += 1;
        if visited > 4096 {
            return Err(io::Error::other("IOMedia binding walk exceeds limit"));
        }
        if let Some(binding) = inspect(&object, file, capacity)?
            && found.replace(binding).is_some()
        {
            return Err(io::Error::other("ambiguous raw IOMedia identity"));
        }
    }
    if unsafe { IOIteratorIsValid(iterator.0) } == 0 {
        return Err(io::Error::other("IOMedia changed during binding walk"));
    }
    found.ok_or_else(|| io::Error::other("held descriptor has no whole IOMedia binding"))
}

/// Independent metadata observation for the owned partition-exclusion control.
/// Absence is meaningful only alongside the still-bound whole data capability.
#[cfg(test)]
pub(crate) fn child_service_present(name: &str) -> io::Result<bool> {
    let valid = name.rsplit_once('s').is_some_and(|(whole, partition)| {
        whole_name(whole)
            && partition
                .parse::<u32>()
                .is_ok_and(|n| n > 0 && partition == n.to_string())
    });
    if !valid {
        return Err(io::Error::other("invalid owned partition BSD name"));
    }
    let name = CString::new(name).map_err(io::Error::other)?;
    // SAFETY: canonical bounded child name; MatchingServices consumes the
    // allocated dictionary. Object balances each successful owned reference.
    let matching = unsafe { IOBSDNameMatching(0, 0, name.as_ptr()) };
    if matching.is_null() {
        return Err(io::Error::other("cannot allocate owned partition lookup"));
    }
    let mut raw = 0;
    let status = unsafe { IOServiceGetMatchingServices(0, matching.cast_const(), &mut raw) };
    if status != 0 {
        return Err(io::Error::other(format!(
            "cannot query owned partition services ({status})"
        )));
    }
    // IOKitLib.h explicitly permits a null iterator on successful no-match.
    // A nonzero status remains a query failure, never evidence of absence.
    if raw == 0 {
        return Ok(false);
    }
    let iterator = Object(raw);
    let first = unsafe { IOIteratorNext(iterator.0) };
    let present = first != 0;
    if present {
        drop(Object(first));
        let extra = unsafe { IOIteratorNext(iterator.0) };
        if extra != 0 {
            drop(Object(extra));
            return Err(io::Error::other("ambiguous owned partition service"));
        }
    }
    if unsafe { IOIteratorIsValid(iterator.0) } == 0 {
        return Err(io::Error::other("owned partition lookup changed"));
    }
    Ok(present)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn regular_files_and_non_disk_character_nodes_cannot_bind() {
        let file = tempfile::tempfile().unwrap();
        assert!(identity(&file, 8192, None).is_err());
        let null = File::open("/dev/null").unwrap();
        for name in [
            "../disk0",
            "disk0s1",
            "disk01",
            "disk-1",
            "disk",
            "disk4294967296",
        ] {
            assert!(
                identity(&null, 8192, Some(name))
                    .unwrap_err()
                    .to_string()
                    .contains("invalid retained BSD name")
            );
        }
        assert!(identity(&null, 8192, None).is_err());
    }
}
