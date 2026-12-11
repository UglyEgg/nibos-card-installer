//! Direct, read-only Storage Management Provider queries. No PowerShell, scripts,
//! caller-selected namespace/query, device opener or admission authority.
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
use windows::{
    Win32::System::{
        Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoSetProxyBlanket, CoUninitialize, EOAC_NONE, RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
            RPC_C_IMP_LEVEL_IMPERSONATE,
        },
        Variant::{VARIANT, VT_BOOL, VT_BSTR, VT_EMPTY, VT_I4, VT_NULL, VT_UI4, VariantClear},
        Wmi::{
            IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_CONNECT_USE_MAX_WAIT,
            WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_S_FALSE, WBEM_S_TIMEDOUT,
            WbemLocator,
        },
    },
    core::{BSTR, PCWSTR},
};

#[derive(Clone, Debug)]
pub struct Disk {
    pub number: u32,
    pub path: String,
    pub unique_id: Option<String>,
    pub serial: Option<String>,
    pub size: u64,
    pub bus_type: Option<u16>,
    pub is_boot: Option<bool>,
    pub is_system: Option<bool>,
    pub boot_from_disk: Option<bool>,
    pub is_clustered: Option<bool>,
    pub is_offline: Option<bool>,
    pub is_read_only: Option<bool>,
}
#[derive(Clone, Debug)]
pub struct Partition {
    pub disk_number: u32,
    pub is_boot: Option<bool>,
    pub is_system: Option<bool>,
}
/// Not deserializable as a trusted snapshot; only a fresh native query constructs it.
pub struct Snapshot {
    disks: Vec<Disk>,
    partitions: Vec<Partition>,
}
impl Snapshot {
    pub fn disks(&self) -> &[Disk] {
        &self.disks
    }
    pub fn partitions(&self) -> &[Partition] {
        &self.partitions
    }
}
struct Value {
    data: VARIANT,
    kind: i32,
}
impl Drop for Value {
    fn drop(&mut self) {
        let _ = unsafe { VariantClear(&mut self.data) };
    }
}
impl Value {
    fn get(object: &IWbemClassObject, name: &str) -> Result<Self> {
        let name: Vec<_> = name.encode_utf16().chain(Some(0)).collect();
        let mut value = Self {
            data: VARIANT::default(),
            kind: 0,
        };
        unsafe {
            object.Get(
                PCWSTR(name.as_ptr()),
                0,
                &mut value.data,
                Some(&mut value.kind),
                None,
            )
        }
        .context("read typed storage property")?;
        Ok(value)
    }
    fn empty(&self) -> bool {
        let vt = unsafe { self.data.Anonymous.Anonymous.vt };
        vt == VT_EMPTY || vt == VT_NULL
    }
    fn text(&self) -> Result<Option<String>> {
        ensure!(self.kind == 8, "storage property is not CIM_STRING");
        if self.empty() {
            return Ok(None);
        }
        ensure!(
            unsafe { self.data.Anonymous.Anonymous.vt } == VT_BSTR,
            "storage string has an unexpected variant type"
        );
        let text = unsafe { &self.data.Anonymous.Anonymous.Anonymous.bstrVal };
        ensure!(text.len() <= 4096, "storage string exceeds bound");
        let text = String::from_utf16(text).context("storage string is not valid Unicode")?;
        ensure!(
            !text.chars().any(char::is_control),
            "storage string contains control characters"
        );
        Ok(Some(text))
    }
    fn number(&self, kind: i32) -> Result<Option<u64>> {
        ensure!(
            self.kind == kind,
            "storage integer CIM type differs from schema"
        );
        if self.empty() {
            return Ok(None);
        }
        let value = unsafe { &self.data.Anonymous.Anonymous };
        let n = unsafe {
            if value.vt == VT_I4 {
                u64::try_from(value.Anonymous.lVal).context("negative storage number")?
            } else if value.vt == VT_UI4 {
                value.Anonymous.ulVal as u64
            } else if value.vt == VT_BSTR && kind == 21 {
                let text = &value.Anonymous.bstrVal;
                ensure!(text.len() <= 20, "storage size exceeds numeric bound");
                let text = String::from_utf16(text)?;
                ensure!(
                    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()),
                    "invalid storage size string"
                );
                text.parse()?
            } else {
                bail!("unexpected storage integer variant type")
            }
        };
        Ok(Some(n))
    }
    fn boolean(&self) -> Result<Option<bool>> {
        ensure!(self.kind == 11, "storage flag is not CIM_BOOLEAN");
        if self.empty() {
            return Ok(None);
        }
        ensure!(
            unsafe { self.data.Anonymous.Anonymous.vt } == VT_BOOL,
            "storage flag has an unexpected variant type"
        );
        match unsafe { self.data.Anonymous.Anonymous.Anonymous.boolVal.0 } {
            0 => Ok(Some(false)),
            -1 => Ok(Some(true)),
            _ => bail!("invalid storage boolean"),
        }
    }
}
struct Apartment;
impl Apartment {
    fn new() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .context("initialize storage query COM thread")?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
fn connect() -> Result<IWbemServices> {
    let locator: IWbemLocator =
        unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) }
            .context("create native WMI locator")?;
    let service = unsafe {
        locator.ConnectServer(
            &BSTR::from("ROOT\\Microsoft\\Windows\\Storage"),
            &BSTR::new(),
            &BSTR::new(),
            &BSTR::new(),
            WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
            &BSTR::new(),
            None,
        )
    }
    .context("connect local storage provider")?;
    unsafe {
        CoSetProxyBlanket(
            &service,
            10,
            0,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
    }
    .context("set local storage provider authentication")?;
    Ok(service)
}
fn rows(
    service: &IWbemServices,
    query: &str,
    max: usize,
    cancel: &crate::cancel::Token,
) -> Result<Vec<IWbemClassObject>> {
    let enumerator = unsafe {
        service.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(query),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )
    }
    .context("query fixed storage schema")?;
    let until = Instant::now() + Duration::from_secs(30);
    let mut result = Vec::new();
    loop {
        cancel.check()?;
        ensure!(Instant::now() < until, "storage enumeration timed out");
        let mut object = [None];
        let mut count = 0;
        let status = unsafe { enumerator.Next(500, &mut object, &mut count) };
        status.ok().context("enumerate storage objects")?;
        ensure!(count <= 1, "unexpected storage enumeration count");
        if count == 1 {
            ensure!(result.len() < max, "storage object count exceeds bound");
            result.push(object[0].take().context("missing storage object")?);
        } else if status.0 == WBEM_S_FALSE.0 {
            break;
        } else {
            ensure!(
                status.0 == WBEM_S_TIMEDOUT.0,
                "unexpected storage enumeration status"
            );
        }
    }
    Ok(result)
}
fn query(cancel: &crate::cancel::Token) -> Result<Snapshot> {
    cancel.check()?;
    let _apartment = Apartment::new()?;
    let service = connect()?;
    cancel.check()?;
    const DISKS: &str = "SELECT Number,Path,UniqueId,SerialNumber,Size,BusType,IsBoot,IsSystem,BootFromDisk,IsClustered,IsOffline,IsReadOnly FROM MSFT_Disk";
    const PARTITIONS: &str = "SELECT DiskNumber,IsBoot,IsSystem FROM MSFT_Partition";
    let mut disks = Vec::new();
    let mut ids = HashSet::new();
    let mut paths = HashSet::new();
    for object in rows(&service, DISKS, 256, cancel)? {
        let number = u32::try_from(
            Value::get(&object, "Number")?
                .number(19)?
                .context("disk number missing")?,
        )?;
        let path = Value::get(&object, "Path")?
            .text()?
            .context("disk interface path missing")?;
        ensure!(
            path.starts_with(r"\\?\")
                && path[4..].contains('#')
                && !path[4..].contains(['\\', '/']),
            "invalid disk interface path"
        );
        ensure!(
            ids.insert(number) && paths.insert(path.to_ascii_lowercase()),
            "duplicate native disk identity"
        );
        let size = Value::get(&object, "Size")?
            .number(21)?
            .context("disk capacity missing")?;
        ensure!(
            size > 0 && size.is_multiple_of(512),
            "invalid disk capacity"
        );
        disks.push(Disk {
            number,
            path,
            unique_id: Value::get(&object, "UniqueId")?.text()?,
            serial: Value::get(&object, "SerialNumber")?.text()?,
            size,
            bus_type: Value::get(&object, "BusType")?
                .number(18)?
                .map(u16::try_from)
                .transpose()?,
            is_boot: Value::get(&object, "IsBoot")?.boolean()?,
            is_system: Value::get(&object, "IsSystem")?.boolean()?,
            boot_from_disk: Value::get(&object, "BootFromDisk")?.boolean()?,
            is_clustered: Value::get(&object, "IsClustered")?.boolean()?,
            is_offline: Value::get(&object, "IsOffline")?.boolean()?,
            is_read_only: Value::get(&object, "IsReadOnly")?.boolean()?,
        });
    }
    ensure!(!disks.is_empty(), "storage provider returned no disks");
    let mut partitions = Vec::new();
    for object in rows(&service, PARTITIONS, 4096, cancel)? {
        partitions.push(Partition {
            disk_number: u32::try_from(
                Value::get(&object, "DiskNumber")?
                    .number(19)?
                    .context("partition disk number missing")?,
            )?,
            is_boot: Value::get(&object, "IsBoot")?.boolean()?,
            is_system: Value::get(&object, "IsSystem")?.boolean()?,
        });
    }
    cancel.check()?;
    Ok(Snapshot { disks, partitions })
}
/// COM interfaces and apartment state stay on one fresh native thread. The caller
/// receives only owned Rust data; inherited COM apartment state is never reused.
pub fn collect(cancel: &crate::cancel::Token) -> Result<Snapshot> {
    let cancel = cancel.clone();
    std::thread::Builder::new()
        .name("nibos-storage".into())
        .spawn(move || query(&cancel))?
        .join()
        .map_err(|_| anyhow::anyhow!("storage query thread failed"))?
}

#[cfg(test)]
pub(crate) fn snapshot_for_test(disks: Vec<Disk>, partitions: Vec<Partition>) -> Snapshot {
    Snapshot { disks, partitions }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_variant_types_are_not_coerced_into_safety_flags() {
        let mut value = Value {
            data: VARIANT::default(),
            kind: 11,
        };
        assert_eq!(value.boolean().unwrap(), None);
        unsafe {
            (*value.data.Anonymous.Anonymous).vt = VT_BOOL;
            (*value.data.Anonymous.Anonymous).Anonymous.boolVal.0 = 1;
        }
        assert!(value.boolean().is_err());
        unsafe {
            (*value.data.Anonymous.Anonymous).Anonymous.boolVal.0 = -1;
        }
        assert_eq!(value.boolean().unwrap(), Some(true));
        value.kind = 19;
        assert!(value.boolean().is_err());
        assert!(value.number(19).is_err());
    }
}
