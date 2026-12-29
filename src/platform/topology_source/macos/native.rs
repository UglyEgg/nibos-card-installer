use super::{Apfs, Listing, Mount, Source};
use anyhow::{Context, Result, bail, ensure};
use core_foundation::{
    array::CFArray,
    base::{CFType, TCFType},
    boolean::CFBoolean,
    data::CFData,
    dictionary::CFDictionary,
    number::CFNumber,
    propertylist::{self, CFPropertyList, kCFPropertyListImmutable},
    string::CFString,
};
use serde_json::Value;
use std::{mem, process::Command, ptr, time::Duration};

fn value(item: CFType, depth: usize, budget: &mut usize) -> Result<Value> {
    ensure!(
        depth <= 32 && *budget > 0,
        "diskutil property list exceeds structure limits"
    );
    *budget -= 1;
    if let Some(v) = item.downcast::<CFString>() {
        ensure!(v.char_len() <= 4096, "diskutil string exceeds limit");
        return Ok(Value::String(v.to_string()));
    }
    if let Some(v) = item.downcast::<CFBoolean>() {
        return Ok(Value::Bool(bool::from(v)));
    }
    if let Some(v) = item.downcast::<CFNumber>() {
        return Ok(Value::from(
            v.to_i64().context("unsupported diskutil number")?,
        ));
    }
    if let Some(v) = item.downcast::<CFArray>() {
        ensure!(
            (0..=4096).contains(&v.len()),
            "diskutil array exceeds limit"
        );
        let mut out = Vec::new();
        for i in 0..v.len() {
            let raw = *v.get(i).context("missing array value")?;
            // SAFETY: borrowed CF object remains alive in the retained array.
            out.push(value(
                unsafe { CFType::wrap_under_get_rule(raw) },
                depth + 1,
                budget,
            )?);
        }
        return Ok(Value::Array(out));
    }
    if let Some(v) = item.downcast::<CFDictionary>() {
        ensure!(v.len() <= 4096, "diskutil dictionary exceeds limit");
        let mut out = serde_json::Map::new();
        let (keys, values) = v.get_keys_and_values();
        for (key, raw) in keys.into_iter().zip(values) {
            // SAFETY: dictionary retains both borrowed objects through this conversion.
            let key = unsafe { CFType::wrap_under_get_rule(key) }
                .downcast::<CFString>()
                .context("invalid property key")?;
            ensure!(key.char_len() <= 128, "property key exceeds limit");
            let entry = value(
                unsafe { CFType::wrap_under_get_rule(raw) },
                depth + 1,
                budget,
            )?;
            out.insert(key.to_string(), entry);
        }
        return Ok(Value::Object(out));
    }
    bail!("unsupported diskutil property type")
}
fn plist(bytes: &[u8]) -> Result<Value> {
    ensure!(
        bytes.len() <= crate::platform::topology::MAX_BYTES,
        "diskutil output exceeds 1 MiB"
    );
    ensure!(
        !bytes.windows(8).any(|b| b == b"<!ENTITY"),
        "custom XML entities are not accepted"
    );
    let (raw, _) =
        propertylist::create_with_data(CFData::from_buffer(bytes), kCFPropertyListImmutable)
            .map_err(|_| anyhow::anyhow!("invalid diskutil property list"))?;
    // SAFETY: create_with_data transfers an owned non-null property-list reference.
    let object = unsafe { CFPropertyList::wrap_under_create_rule(raw) }.into_CFType();
    value(object, 0, &mut 65536)
}
fn text(bytes: &[libc::c_char]) -> Result<String> {
    let end = bytes
        .iter()
        .position(|c| *c == 0)
        .context("unterminated mount metadata")?;
    String::from_utf8(bytes[..end].iter().map(|b| *b as u8).collect())
        .context("non-UTF8 mount metadata")
}
fn mounts() -> Result<Vec<Mount>> {
    // SAFETY: a null/zero-sized query requests only the current mount-record count.
    let count = unsafe { libc::getfsstat(ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    ensure!((0..=1024).contains(&count), "cannot bound mount snapshot");
    let capacity = (count as usize + 16).min(1024);
    // SAFETY: Darwin statfs is a plain C output structure containing scalar/array fields.
    let mut records: Vec<libc::statfs> = (0..capacity).map(|_| unsafe { mem::zeroed() }).collect();
    let bytes = capacity * mem::size_of::<libc::statfs>();
    // SAFETY: writable array and byte size agree; NOWAIT reads cached mount metadata.
    let received =
        unsafe { libc::getfsstat(records.as_mut_ptr(), bytes.try_into()?, libc::MNT_NOWAIT) };
    ensure!(
        received >= 0 && (received as usize) < capacity,
        "mount snapshot changed or failed"
    );
    records[..received as usize]
        .iter()
        .map(|m| {
            Ok(Mount {
                source: text(&m.f_mntfromname)?,
                mount_point: text(&m.f_mntonname)?,
                read_only: Some(m.f_flags & libc::MNT_RDONLY as u32 != 0),
            })
        })
        .collect()
}
fn query(args: &[&str], cancel: &crate::cancel::Token) -> Result<Value> {
    let bytes = crate::platform::metadata_process::capture(
        Command::new("/usr/sbin/diskutil")
            .args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("LC_ALL", "C"),
        cancel,
        Duration::from_secs(30),
    )?;
    plist(&bytes)
}
fn source(cancel: &crate::cancel::Token) -> Result<Source> {
    let list: Listing = serde_json::from_value(query(&["list", "-plist"], cancel)?)
        .context("invalid diskutil list structure")?;
    let apfs: Apfs = serde_json::from_value(query(&["apfs", "list", "-plist"], cancel)?)
        .context("invalid APFS list structure")?;
    cancel.check()?;
    Ok(Source {
        list,
        apfs,
        mounts: mounts()?,
    })
}
pub(super) fn collect(cancel: &crate::cancel::Token) -> Result<Value> {
    serde_json::to_value(source(cancel)?).context("serialize macOS source projection")
}
pub(super) fn collect_system_protection(
    cancel: &crate::cancel::Token,
) -> Result<super::SystemProtection> {
    let source = source(cancel)?;
    let physical: Listing = serde_json::from_value(query(&["list", "-plist", "physical"], cancel)?)
        .context("invalid physical disk listing")?;
    let mut critical = Vec::new();
    for role in super::protection::CRITICAL_PATHS {
        cancel.check()?;
        let path = std::ffi::CString::new(role)?;
        // SAFETY: terminated fixed path and writable native output structure.
        let mut record: libc::statfs = unsafe { mem::zeroed() };
        ensure!(
            unsafe { libc::statfs(path.as_ptr(), &mut record) } == 0,
            "cannot establish running-system path backing"
        );
        critical.push(Mount {
            source: text(&record.f_mntfromname)?,
            mount_point: role.into(),
            read_only: Some(record.f_flags & libc::MNT_RDONLY as u32 != 0),
        });
    }
    cancel.check()?;
    super::protection::resolve(source, physical, critical)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_property_list_parser_projects_fixture_without_querying_disks() {
        let fixture = include_bytes!("../../../../tests/fixtures/topology-source/macos-list.plist");
        let v = plist(fixture).unwrap();
        let list: Listing = serde_json::from_value(v).unwrap();
        assert_eq!(list.all_disks_and_partitions[0].device_identifier, "disk0");
        assert!(plist(b"<!ENTITY forbidden>").is_err());
        assert!(plist(b"not a plist").is_err());
    }
}
