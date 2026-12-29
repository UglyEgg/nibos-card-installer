//! Disk Arbitration and IOMedia facts only. Never opens a device node.
use super::{Choice, Description};
use anyhow::{Context, Result, ensure};
use core_foundation::{
    base::{CFAllocatorRef, CFRelease, CFType, CFTypeRef, TCFType},
    boolean::CFBoolean,
    dictionary::{CFDictionary, CFDictionaryRef},
    number::CFNumber,
    string::{CFString, CFStringRef},
};
use std::{
    ffi::{CString, c_char},
    ptr,
};

type Ref = CFTypeRef;
#[cfg_attr(
    target_os = "macos",
    link(name = "DiskArbitration", kind = "framework")
)]
unsafe extern "C" {
    fn DASessionCreate(allocator: CFAllocatorRef) -> Ref;
    fn DADiskCreateFromBSDName(allocator: CFAllocatorRef, session: Ref, name: *const c_char)
    -> Ref;
    fn DADiskCopyDescription(disk: Ref) -> CFDictionaryRef;
    fn DADiskCopyIOMedia(disk: Ref) -> u32;
    static kDADiskDescriptionMediaBSDNameKey: CFStringRef;
    static kDADiskDescriptionMediaWholeKey: CFStringRef;
    static kDADiskDescriptionMediaSizeKey: CFStringRef;
    static kDADiskDescriptionMediaRemovableKey: CFStringRef;
    static kDADiskDescriptionMediaWritableKey: CFStringRef;
    static kDADiskDescriptionDeviceInternalKey: CFStringRef;
    static kDADiskDescriptionDeviceProtocolKey: CFStringRef;
}
#[cfg_attr(target_os = "macos", link(name = "IOKit", kind = "framework"))]
unsafe extern "C" {
    fn IOObjectRelease(object: u32) -> i32;
    fn IORegistryEntryGetRegistryEntryID(object: u32, id: *mut u64) -> i32;
    fn IORegistryEntryCreateCFProperty(
        object: u32,
        key: CFStringRef,
        allocator: CFAllocatorRef,
        options: u32,
    ) -> Ref;
}
struct Owned(Ref);
impl Owned {
    fn new(raw: Ref) -> Result<Self> {
        ensure!(!raw.is_null(), "native media description is unavailable");
        Ok(Self(raw))
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) };
    }
}
struct Media(u32);
impl Drop for Media {
    fn drop(&mut self) {
        unsafe { IOObjectRelease(self.0) };
    }
}
impl Media {
    fn from_disk(disk: &Owned) -> Result<Self> {
        let raw = unsafe { DADiskCopyIOMedia(disk.0) };
        ensure!(raw != 0, "disk description has no IOMedia binding");
        Ok(Self(raw))
    }
    fn identity(&self) -> Result<u64> {
        let mut id = 0;
        ensure!(
            unsafe { IORegistryEntryGetRegistryEntryID(self.0, &mut id) } == 0 && id != 0,
            "native registry identity is unavailable"
        );
        Ok(id)
    }
    fn property(&self, key: &'static str) -> Option<CFType> {
        let key = CFString::from_static_string(key);
        // SAFETY: live object/key; Create transfers a single owned reference.
        let raw = unsafe {
            IORegistryEntryCreateCFProperty(self.0, key.as_concrete_TypeRef(), ptr::null(), 0)
        };
        (!raw.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(raw) })
    }
}
fn field(dictionary: &CFDictionary<CFString, CFType>, key: CFStringRef) -> Option<CFType> {
    if key.is_null() {
        return None;
    }
    // SAFETY: non-null constant exported by the native framework. Get-rule
    // ownership is balanced locally; returned values retain their own reference.
    let key = unsafe { CFString::wrap_under_get_rule(key) };
    dictionary.find(&key).map(|value| (*value).clone())
}
fn boolean(value: Option<CFType>) -> Option<bool> {
    value?.downcast::<CFBoolean>().map(bool::from)
}
fn size(value: Option<CFType>) -> Option<u64> {
    value?
        .downcast::<CFNumber>()?
        .to_i64()
        .and_then(|n| u64::try_from(n).ok())
        .filter(|n| *n > 0)
}
fn text(value: Option<CFType>, limit: isize) -> Option<String> {
    let value = value?.downcast::<CFString>()?;
    if value.char_len() > limit {
        return None;
    }
    Some(value.to_string())
}
fn agree(left: Option<bool>, right: Option<bool>) -> Option<bool> {
    left.filter(|_| left == right)
}
pub(super) fn describe(name: &str) -> Result<Description> {
    let encoded = CString::new(name)?;
    // All CF and IOKit references stay local; only owned Rust facts escape.
    let session = Owned::new(unsafe { DASessionCreate(ptr::null()) })?;
    let disk =
        Owned::new(unsafe { DADiskCreateFromBSDName(ptr::null(), session.0, encoded.as_ptr()) })?;
    let media = Media::from_disk(&disk)?;
    let registry_id = media.identity()?;
    let raw = unsafe { DADiskCopyDescription(disk.0) };
    ensure!(!raw.is_null(), "native disk description disappeared");
    let dictionary = unsafe { CFDictionary::<CFString, CFType>::wrap_under_create_rule(raw) };
    let described_name = text(
        field(&dictionary, unsafe { kDADiskDescriptionMediaBSDNameKey }),
        32,
    )
    .context("description lacks a bounded BSD identity")?;
    let kernel_name =
        text(media.property("BSD Name"), 32).context("IOMedia lacks a bounded BSD identity")?;
    ensure!(
        described_name == name && kernel_name == name,
        "disk and IOMedia names disagree"
    );
    let capacity = size(field(&dictionary, unsafe {
        kDADiskDescriptionMediaSizeKey
    }))
    .context("description lacks capacity")?;
    ensure!(
        size(media.property("Size")) == Some(capacity),
        "disk and IOMedia capacities disagree"
    );
    let description = Description {
        choice: Choice {
            bsd_name: name.into(),
            registry_id,
            capacity,
        },
        whole: agree(
            boolean(field(&dictionary, unsafe {
                kDADiskDescriptionMediaWholeKey
            })),
            boolean(media.property("Whole")),
        ),
        removable: agree(
            boolean(field(&dictionary, unsafe {
                kDADiskDescriptionMediaRemovableKey
            })),
            boolean(media.property("Removable")),
        ),
        writable: agree(
            boolean(field(&dictionary, unsafe {
                kDADiskDescriptionMediaWritableKey
            })),
            boolean(media.property("Writable")),
        ),
        internal: boolean(field(&dictionary, unsafe {
            kDADiskDescriptionDeviceInternalKey
        })),
        protocol: text(
            field(&dictionary, unsafe { kDADiskDescriptionDeviceProtocolKey }),
            128,
        ),
    };
    ensure!(
        Media::from_disk(&disk)?.identity()? == registry_id && media.identity()? == registry_id,
        "native media identity changed during observation"
    );
    Ok(description)
}
