//! IOKit registry metadata only: never opens a device node or changes media state.
use super::{MAX_DEVICES, Observation};
use anyhow::{Context, Result, ensure};
use core_foundation::{
    base::{CFAllocatorRef, CFType, CFTypeRef, TCFType},
    boolean::CFBoolean,
    dictionary::{CFDictionaryRef, CFMutableDictionaryRef},
    number::CFNumber,
    string::{CFString, CFStringRef},
};
use std::{ffi::c_char, ptr};

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> CFMutableDictionaryRef;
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
        // SAFETY: this owns the nonzero reference returned by IOKit enumeration.
        unsafe {
            IOObjectRelease(self.0);
        }
    }
}
fn property(media: &Object, key: &'static str) -> Option<CFType> {
    let key = CFString::from_static_string(key);
    // SAFETY: live registry object and CFString; Create returns an owned CF reference.
    let value = unsafe {
        IORegistryEntryCreateCFProperty(media.0, key.as_concrete_TypeRef(), ptr::null(), 0)
    };
    if value.is_null() {
        None
    } else {
        Some(unsafe { CFType::wrap_under_create_rule(value) })
    }
}
fn boolean(media: &Object, key: &'static str) -> Option<bool> {
    property(media, key)?
        .downcast::<CFBoolean>()
        .map(bool::from)
}

pub(super) fn collect(cancel: &crate::cancel::Token) -> Result<Vec<Observation>> {
    // SAFETY: constant NUL-terminated class; MatchingServices consumes its dictionary.
    let matching = unsafe { IOServiceMatching(c"IOMedia".as_ptr()) };
    ensure!(!matching.is_null(), "cannot allocate IOMedia query");
    let mut iterator = 0;
    let status = unsafe { IOServiceGetMatchingServices(0, matching.cast_const(), &mut iterator) };
    ensure!(status == 0, "cannot enumerate IOMedia registry");
    // IOKit documents a successful null iterator as an empty result.
    if iterator == 0 {
        return Ok(Vec::new());
    }
    let iterator = Object(iterator);
    let mut devices = Vec::new();
    let mut visited = 0;
    loop {
        cancel.check()?;
        // SAFETY: owned live iterator; each nonzero result transfers an object reference.
        let raw = unsafe { IOIteratorNext(iterator.0) };
        if raw == 0 {
            break;
        }
        let media = Object(raw);
        visited += 1;
        ensure!(visited <= 4096, "IOMedia registry exceeds query limit");
        if boolean(&media, "Whole") != Some(true) {
            continue;
        }
        let mut registry_entry_id = 0;
        // SAFETY: live media and writable u64 output.
        ensure!(
            unsafe { IORegistryEntryGetRegistryEntryID(media.0, &mut registry_entry_id) } == 0,
            "cannot read registry identity"
        );
        let name = property(&media, "BSD Name")
            .and_then(|v| v.downcast::<CFString>())
            .context("whole media lacks BSD name")?;
        ensure!(name.char_len() <= 32, "invalid whole-media BSD name length");
        let bsd_name = name.to_string();
        let size = property(&media, "Size")
            .and_then(|v| v.downcast::<CFNumber>())
            .and_then(|v| v.to_i64())
            .and_then(|v| u64::try_from(v).ok())
            .context("whole media lacks capacity")?;
        devices.push(Observation::Macos {
            bsd_name,
            registry_entry_id,
            size,
            removable: boolean(&media, "Removable"),
            writable: boolean(&media, "Writable"),
            open: boolean(&media, "Open"),
        });
        ensure!(devices.len() <= MAX_DEVICES, "too many native devices");
    }
    // SAFETY: no mutation is performed; an invalidated walk cannot be a complete snapshot.
    ensure!(
        unsafe { IOIteratorIsValid(iterator.0) } != 0,
        "IOMedia inventory changed during enumeration"
    );
    Ok(devices)
}
