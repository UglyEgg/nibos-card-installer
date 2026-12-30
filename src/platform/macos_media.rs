//! Selection intents and fresh native facts, not a device lease or writer.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub bsd_name: String,
    pub registry_id: u64,
    pub capacity: u64,
}
fn whole_name(name: &str) -> bool {
    name.len() <= 32
        && name
            .strip_prefix("disk")
            .is_some_and(|suffix| suffix.parse::<u32>().is_ok_and(|n| n.to_string() == suffix))
}
impl Choice {
    pub fn validate(&self) -> Result<()> {
        ensure!(whole_name(&self.bsd_name), "invalid whole-device selection");
        ensure!(self.registry_id != 0, "missing selected registry identity");
        ensure!(
            (15_000_000_000..=2_000_000_000_000).contains(&self.capacity)
                && self.capacity.is_multiple_of(512),
            "unsupported selected card capacity"
        );
        Ok(())
    }
}

/// Not deserializable: only native collection constructs facts outside tests.
/// None stays unknown; it never becomes a permissive false value.
pub struct Description {
    choice: Choice,
    whole: Option<bool>,
    removable: Option<bool>,
    writable: Option<bool>,
    internal: Option<bool>,
    protocol: Option<String>,
}
impl Description {
    /// Creates a reviewable intent only. The producer still needs fresh system
    /// protection, volume ownership, remount prevention and an opened data lease.
    pub fn selection_intent(&self) -> Result<Choice> {
        self.choice.validate()?;
        ensure!(
            self.whole == Some(true),
            "whole-device status is unknown or false"
        );
        ensure!(
            self.removable == Some(true),
            "media are fixed or removability is unknown"
        );
        ensure!(
            self.writable == Some(true),
            "media are read-only or writability is unknown"
        );
        ensure!(
            match self.protocol.as_deref() {
                Some("USB") => self.internal == Some(false),
                // Built-in SD readers can be internal while their card is removable.
                Some("Secure Digital") => self.internal.is_some(),
                _ => false,
            },
            "unsupported, internal or unknown device transport"
        );
        Ok(self.choice.clone())
    }
    /// A wire intent is compared with freshly collected kernel facts. Neither
    /// source can substitute a path, flags, capacity or a different registry
    /// object. Registry identity alone is not a physical insertion proof.
    pub fn verify_facts(&self, selected: &Choice, minimum: u64, large_ack: bool) -> Result<()> {
        selected.validate()?;
        ensure!(
            self.selection_intent()? == *selected,
            "selected media changed"
        );
        ensure!(
            selected.capacity >= minimum,
            "selected card is smaller than the validated image"
        );
        ensure!(
            selected.capacity <= crate::media_policy::LARGE_TARGET_BYTES || large_ack,
            "large-drive acknowledgement is required"
        );
        Ok(())
    }
}

#[cfg(target_os = "macos")]
#[path = "macos_media/native.rs"]
mod native;
#[cfg(target_os = "macos")]
pub fn describe(bsd_name: &str) -> Result<Description> {
    ensure!(whole_name(bsd_name), "invalid whole-device selection");
    native::describe(bsd_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn card() -> Description {
        Description {
            choice: Choice {
                bsd_name: "disk9".into(),
                registry_id: 42,
                capacity: 32 * 1024 * 1024 * 1024,
            },
            whole: Some(true),
            removable: Some(true),
            writable: Some(true),
            internal: Some(false),
            protocol: Some("USB".into()),
        }
    }
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires the owned 64 MiB stdin capability on a hosted Mac"]
    fn owned_native_facts_match_without_admitting_virtual_media() -> Result<()> {
        use anyhow::Context;
        use std::os::fd::AsFd;
        ensure!(
            std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
                && std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted"),
            "owned control requires a disposable hosted runner"
        );
        let file = std::fs::File::from(std::io::stdin().as_fd().try_clone_to_owned()?);
        let capacity = 64 * 1024 * 1024;
        let (name, registry_id) =
            super::super::native_io::macos_binding::identity(&file, capacity, None)?;
        let facts = describe(&name)?;
        ensure!(
            facts.choice.registry_id == registry_id
                && facts.choice.capacity == capacity
                && facts.choice.bsd_name == name
                && facts.whole == Some(true),
            "Disk Arbitration facts differ from independent opened IOMedia binding"
        );
        ensure!(
            !matches!(facts.protocol.as_deref(), Some("USB" | "Secure Digital")),
            "owned virtual image unexpectedly reports a physical card protocol"
        );
        ensure!(
            facts.selection_intent().is_err(),
            "virtual test medium became a production intent"
        );
        let factory_error = crate::platform::macos_lease::Lease::prepare(
            &facts.choice,
            8192,
            true,
            true,
            crate::platform::macos_claimed_io::DataAccess::ReadWrite,
            &crate::cancel::Token::default(),
        )
        .err()
        .context("production factory admitted the tiny virtual fixture")?;
        ensure!(
            factory_error.to_string().contains("capacity"),
            "factory did not reject the fixture at its pure capacity gate"
        );
        println!("NIBOS_MAC_FACTS_CONTROL=identity-matched,capacity-matched,virtual-not-admitted");
        Ok(())
    }
    #[test]
    fn review_intent_requires_known_native_facts_and_selection_agreement() {
        let current = card();
        let choice = current.selection_intent().unwrap();
        current
            .verify_facts(&choice, choice.capacity, false)
            .unwrap();
        for changed in [
            Choice {
                registry_id: 43,
                ..choice.clone()
            },
            Choice {
                bsd_name: "disk10".into(),
                ..choice.clone()
            },
            Choice {
                capacity: choice.capacity + 512,
                ..choice.clone()
            },
        ] {
            assert!(current.verify_facts(&changed, 8192, false).is_err());
        }
        assert!(
            current
                .verify_facts(&choice, choice.capacity + 1, false)
                .is_err()
        );
    }
    #[test]
    fn fixed_readonly_partition_internal_virtual_and_unknown_facts_reject() {
        for flag in [None, Some(false)] {
            let mut value = card();
            value.whole = flag;
            assert!(value.selection_intent().is_err());
            let mut value = card();
            value.removable = flag;
            assert!(value.selection_intent().is_err());
            let mut value = card();
            value.writable = flag;
            assert!(value.selection_intent().is_err());
        }
        for flag in [None, Some(true)] {
            let mut value = card();
            value.internal = flag;
            assert!(value.selection_intent().is_err());
        }
        for protocol in [
            None,
            Some("Disk Image"),
            Some("PCI-Express"),
            Some("Thunderbolt"),
            Some("usb"),
        ] {
            let mut value = card();
            value.protocol = protocol.map(str::to_owned);
            assert!(value.selection_intent().is_err());
        }
        let mut sd = card();
        sd.protocol = Some("Secure Digital".into());
        sd.internal = Some(true);
        sd.selection_intent().unwrap();
        sd.internal = None;
        assert!(sd.selection_intent().is_err());
    }
    #[test]
    fn no_path_or_large_ack_can_bypass_shape_capacity_and_identity() {
        for name in [
            "disk09",
            "disk0s1",
            "/dev/disk9",
            "../disk9",
            "disk4294967296",
            "disk9\0",
        ] {
            assert!(
                Choice {
                    bsd_name: name.into(),
                    ..card().choice
                }
                .validate()
                .is_err()
            );
        }
        for capacity in [64 * 1024 * 1024, 15_000_000_001, 2_000_000_000_512] {
            assert!(
                Choice {
                    capacity,
                    ..card().choice
                }
                .validate()
                .is_err()
            );
        }
        let mut large = card();
        large.choice.capacity = 128 * 1024 * 1024 * 1024;
        let choice = large.selection_intent().unwrap();
        assert!(large.verify_facts(&choice, 8192, false).is_err());
        large.verify_facts(&choice, 8192, true).unwrap();
        large.writable = None;
        assert!(large.verify_facts(&choice, 8192, true).is_err());
        assert!(
            Choice {
                registry_id: 0,
                ..card().choice
            }
            .validate()
            .is_err()
        );
        assert!(serde_json::from_str::<Choice>(r#"{"bsd_name":"disk9","registry_id":42,"capacity":34359738368,"allow_any_disk":true}"#).is_err());
    }
}
