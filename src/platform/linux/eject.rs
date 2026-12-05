//! Explicit, unprivileged UDisks safe removal after a verified write.
//! Never unmount, force removal, or fall back to a different device.
use crate::target::{self, Target};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::process::Command;

const SERVICE: &str = "org.freedesktop.UDisks2";
const ROOT: &str = "/org/freedesktop/UDisks2";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";
const PARTITION: &str = "org.freedesktop.UDisks2.Partition";

fn bus(
    destination: &str,
    path: &str,
    interface: &str,
    method: &str,
    args: &[&str],
) -> Result<Value> {
    let mut command = Command::new("busctl");
    command
        .args([
            "--system",
            "--json=short",
            "--timeout=30s",
            "--allow-interactive-authorization=no",
            "call",
            destination,
            path,
            interface,
            method,
        ])
        .args(args);
    run_bus(&mut command, method)
}

fn run_bus(command: &mut Command, method: &str) -> Result<Value> {
    let output = command
        .output()
        .context("run busctl (systemd/UDisks safe removal is required)")?;
    ensure!(
        output.status.success(),
        "UDisks {method} failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    // Methods with no return value produce no JSON.
    if output.stdout.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&output.stdout).context("invalid busctl JSON")
}

fn property<'a>(object: &'a Value, name: &str, signature: &str) -> Result<&'a Value> {
    let value = object.get(name).context(format!("UDisks omitted {name}"))?;
    ensure!(value["type"] == signature, "unexpected UDisks {name} type");
    value.get("data").context("UDisks property omitted data")
}

fn text<'a>(object: &'a Value, name: &str, signature: &str) -> Result<&'a str> {
    property(object, name, signature)?
        .as_str()
        .context("UDisks property is not text")
}

// Select a daemon object, not a mutable /dev/sdX command argument. Reject
// collateral power-off of other slots/drives, even when those slots are empty.
fn drive_for(snapshot: &Value, expected: &Target) -> Result<String> {
    ensure!(
        snapshot["type"] == "a{oa{sa{sv}}}",
        "unexpected UDisks object list type"
    );
    let objects = snapshot["data"]
        .as_array()
        .filter(|a| a.len() == 1)
        .and_then(|a| a[0].as_object())
        .context("invalid UDisks object list")?;
    let (major, minor) = expected
        .major_minor
        .split_once(':')
        .context("invalid device number")?;
    let device_number = libc::makedev(major.parse()?, minor.parse()?);
    let mut matching = Vec::new();
    for interfaces in objects.values() {
        if let Some(block) = interfaces.get(BLOCK)
            && property(block, "DeviceNumber", "t")?.as_u64() == Some(device_number)
        {
            ensure!(
                interfaces.get(PARTITION).is_none(),
                "eject target is a partition"
            );
            ensure!(
                property(block, "Size", "t")?.as_u64() == Some(expected.size),
                "UDisks card capacity changed"
            );
            let bytes = property(block, "Device", "ay")?
                .as_array()
                .context("invalid UDisks device path")?
                .iter()
                .map(|v| {
                    v.as_u64()
                        .filter(|n| *n <= 255)
                        .map(|n| n as u8)
                        .context("invalid device byte")
                })
                .collect::<Result<Vec<_>>>()?;
            ensure!(bytes.last() == Some(&0), "unterminated UDisks device path");
            ensure!(
                std::str::from_utf8(&bytes[..bytes.len() - 1])?
                    == expected
                        .device_path
                        .to_str()
                        .context("non-UTF8 card path")?,
                "UDisks device path changed"
            );
            matching.push(text(block, "Drive", "o")?.to_owned());
        }
    }
    ensure!(
        matching.len() == 1,
        "card is missing or ambiguous in UDisks"
    );
    let drive_path = matching.pop().unwrap();
    ensure!(
        drive_path.starts_with("/org/freedesktop/UDisks2/drives/"),
        "invalid UDisks drive path"
    );
    let drive = objects
        .get(&drive_path)
        .and_then(|v| v.get(DRIVE))
        .context("card drive is missing")?;
    ensure!(
        property(drive, "CanPowerOff", "b")?.as_bool() == Some(true),
        "reader does not support safe power-off; use your desktop file manager"
    );
    ensure!(
        text(drive, "ConnectionBus", "s")? == "usb",
        "safe removal currently supports USB readers only; use your desktop file manager"
    );
    let sibling = text(drive, "SiblingId", "s")?;
    let mut disks = 0;
    for (path, interfaces) in objects {
        if let Some(other) = interfaces.get(DRIVE)
            && path != &drive_path
            && !sibling.is_empty()
        {
            ensure!(
                text(other, "SiblingId", "s")? != sibling,
                "shared multi-drive reader: use your desktop file manager to eject safely"
            );
        }
        if let Some(block) = interfaces.get(BLOCK)
            && text(block, "Drive", "o")? == drive_path
            && interfaces.get(PARTITION).is_none()
        {
            disks += 1;
        }
    }
    ensure!(
        disks == 1,
        "shared reader exposes multiple whole disks; use your desktop file manager"
    );
    Ok(drive_path)
}

trait Backend {
    fn revalidate(&mut self, expected: &Target) -> Result<()>;
    fn snapshot(&mut self) -> Result<Value>;
    fn power_off(&mut self, path: &str) -> Result<()>;
}

fn eject_with(expected: &Target, backend: &mut impl Backend) -> Result<()> {
    backend.revalidate(expected)?;
    let drive = drive_for(&backend.snapshot()?, expected)?;
    // Recheck occupancy, diskseq and stable link after daemon lookup, then
    // recheck daemon topology before addressing the original daemon object.
    backend.revalidate(expected)?;
    ensure!(
        drive_for(&backend.snapshot()?, expected)? == drive,
        "UDisks drive changed before ejection"
    );
    backend.revalidate(expected)?;
    backend.power_off(&drive)
}

struct UDisks {
    owner: String,
}
impl Backend for UDisks {
    fn revalidate(&mut self, expected: &Target) -> Result<()> {
        target::revalidate(expected).map(|_| ())
    }
    fn snapshot(&mut self) -> Result<Value> {
        bus(
            &self.owner,
            ROOT,
            "org.freedesktop.DBus.ObjectManager",
            "GetManagedObjects",
            &[],
        )
    }
    fn power_off(&mut self, path: &str) -> Result<()> {
        bus(
            &self.owner,
            path,
            DRIVE,
            "PowerOff",
            &["a{sv}", "1", "auth.no_user_interaction", "b", "true"],
        )
        .map(|_| ())
    }
}

pub fn eject(expected: &Target) -> Result<()> {
    // Pin the daemon connection. A service restart cannot silently redirect
    // the eventual method call to a replacement daemon/object generation.
    let owner = bus(
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "GetNameOwner",
        &["s", SERVICE],
    )?;
    ensure!(owner["type"] == "s", "invalid UDisks daemon identity");
    let owner = owner["data"][0]
        .as_str()
        .filter(|s| s.starts_with(':'))
        .context("UDisks is unavailable")?
        .to_owned();
    eject_with(expected, &mut UDisks { owner })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn target() -> Target {
        Target {
            stable_path: "/dev/disk/by-id/usb-EXAMPLE".into(),
            device_path: "/dev/sdz".into(),
            major_minor: "8:240".into(),
            diskseq: 123,
            size: 64_000_000_000,
            model: "Example reader".into(),
            serial: "EXAMPLE".into(),
        }
    }
    fn snapshot() -> Value {
        json!({"type":"a{oa{sa{sv}}}", "data":[{
            "/org/freedesktop/UDisks2/block_devices/sdz": {
                BLOCK: {
                    "DeviceNumber":{"type":"t","data":libc::makedev(8,240)},
                    "Device":{"type":"ay","data":b"/dev/sdz\0".to_vec()},
                    "Size":{"type":"t","data":64_000_000_000_u64},
                    "Drive":{"type":"o","data":"/org/freedesktop/UDisks2/drives/EXAMPLE"}
                }
            },
            "/org/freedesktop/UDisks2/drives/EXAMPLE": {
                DRIVE: {
                    "CanPowerOff":{"type":"b","data":true},
                    "ConnectionBus":{"type":"s","data":"usb"},
                    "SiblingId":{"type":"s","data":"reader-one"}
                }
            }
        }]})
    }
    struct Fake {
        snapshots: Vec<Value>,
        validations: usize,
        fail_validation: usize,
        fail_power: bool,
        powered: Vec<String>,
    }
    impl Fake {
        fn new() -> Self {
            Self {
                snapshots: vec![snapshot(), snapshot()],
                validations: 0,
                fail_validation: 0,
                fail_power: false,
                powered: vec![],
            }
        }
    }
    impl Backend for Fake {
        fn revalidate(&mut self, _: &Target) -> Result<()> {
            self.validations += 1;
            ensure!(
                self.validations != self.fail_validation,
                "card changed, mounted, busy or removed"
            );
            Ok(())
        }
        fn snapshot(&mut self) -> Result<Value> {
            Ok(self.snapshots.remove(0))
        }
        fn power_off(&mut self, path: &str) -> Result<()> {
            self.powered.push(path.to_owned());
            ensure!(!self.fail_power, "UDisks denied removal or timed out");
            Ok(())
        }
    }
    #[test]
    fn safe_removal_only_addresses_the_verified_drive_object() {
        let mut fake = Fake::new();
        eject_with(&target(), &mut fake).unwrap();
        assert_eq!(fake.validations, 3);
        assert_eq!(fake.powered, ["/org/freedesktop/UDisks2/drives/EXAMPLE"]);
    }
    #[test]
    fn changed_busy_or_removed_card_at_any_identity_check_never_powers_off() {
        for phase in 1..=3 {
            let mut fake = Fake::new();
            fake.fail_validation = phase;
            assert!(eject_with(&target(), &mut fake).is_err());
            assert!(fake.powered.is_empty());
        }
    }
    #[test]
    fn power_off_failure_is_not_success() {
        let mut fake = Fake::new();
        fake.fail_power = true;
        assert!(eject_with(&target(), &mut fake).is_err());
        assert_eq!(fake.powered.len(), 1);
    }
    #[test]
    fn shared_reader_is_rejected_even_with_an_empty_sibling_slot() {
        let mut s = snapshot();
        s["data"][0]["/org/freedesktop/UDisks2/drives/OTHER"] =
            s["data"][0]["/org/freedesktop/UDisks2/drives/EXAMPLE"].clone();
        assert!(
            drive_for(&s, &target())
                .unwrap_err()
                .to_string()
                .contains("shared")
        );
        let mut s = snapshot();
        let mut other = s["data"][0]["/org/freedesktop/UDisks2/block_devices/sdz"].clone();
        other[BLOCK]["DeviceNumber"]["data"] = json!(libc::makedev(8, 224));
        s["data"][0]["/org/freedesktop/UDisks2/block_devices/sdy"] = other;
        assert!(
            drive_for(&s, &target())
                .unwrap_err()
                .to_string()
                .contains("multiple whole disks")
        );
    }
    #[test]
    fn unrelated_drive_is_never_selected_or_powered_off() {
        let mut fake = Fake::new();
        for s in &mut fake.snapshots {
            let mut other = s["data"][0]["/org/freedesktop/UDisks2/drives/EXAMPLE"].clone();
            other[DRIVE]["SiblingId"]["data"] = json!("different-usb-device");
            s["data"][0]["/org/freedesktop/UDisks2/drives/CRITICAL_DATA"] = other;
        }
        eject_with(&target(), &mut fake).unwrap();
        assert_eq!(fake.powered, ["/org/freedesktop/UDisks2/drives/EXAMPLE"]);
    }
    #[test]
    fn malformed_unsupported_or_wrong_daemon_device_is_rejected() {
        let mut bad = vec![Value::Null];
        for (key, value) in [
            ("CanPowerOff", json!(false)),
            ("ConnectionBus", json!("sdio")),
            ("SiblingId", Value::Null),
        ] {
            let mut s = snapshot();
            s["data"][0]["/org/freedesktop/UDisks2/drives/EXAMPLE"][DRIVE][key]["data"] = value;
            bad.push(s);
        }
        for (key, value) in [
            ("DeviceNumber", json!(99)),
            ("Size", json!(123)),
            ("Device", json!(b"/dev/sda\0".to_vec())),
        ] {
            let mut s = snapshot();
            s["data"][0]["/org/freedesktop/UDisks2/block_devices/sdz"][BLOCK][key]["data"] = value;
            bad.push(s);
        }
        let mut partition = snapshot();
        partition["data"][0]["/org/freedesktop/UDisks2/block_devices/sdz"][PARTITION] = json!({});
        bad.push(partition);
        for s in bad {
            let mut fake = Fake::new();
            fake.snapshots[0] = s;
            assert!(eject_with(&target(), &mut fake).is_err());
            assert!(fake.powered.is_empty());
        }
    }
    #[test]
    fn topology_change_during_preflight_never_powers_off() {
        let mut fake = Fake::new();
        let second = &mut fake.snapshots[1];
        let objects = second["data"][0].as_object_mut().unwrap();
        let original = objects
            .remove("/org/freedesktop/UDisks2/drives/EXAMPLE")
            .unwrap();
        objects.insert(
            "/org/freedesktop/UDisks2/drives/REPLACEMENT".into(),
            original,
        );
        objects
            .get_mut("/org/freedesktop/UDisks2/block_devices/sdz")
            .unwrap()[BLOCK]["Drive"]["data"] =
            json!("/org/freedesktop/UDisks2/drives/REPLACEMENT");
        assert!(eject_with(&target(), &mut fake).is_err());
        assert!(fake.powered.is_empty());
    }
    #[test]
    fn daemon_process_failure_or_invalid_reply_is_not_success() {
        for script in ["printf '{}'; exit 1", "printf not-json"] {
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            assert!(run_bus(&mut command, "PowerOff").is_err());
        }
        let mut missing = Command::new("/nonexistent/nibos-eject-test-busctl");
        assert!(run_bus(&mut missing, "PowerOff").is_err());
    }
    #[test]
    fn daemon_void_and_json_replies_are_parsed_from_real_child_processes() {
        let mut command = Command::new("sh");
        command.args(["-c", "exit 0"]);
        assert_eq!(run_bus(&mut command, "PowerOff").unwrap(), Value::Null);
        let mut command = Command::new("sh");
        command.args(["-c", r#"printf '%s' '{"type":"s","data":[":1.123"]}'"#]);
        let value = run_bus(&mut command, "GetNameOwner").unwrap();
        assert_eq!(value["data"][0], ":1.123");
    }
}
