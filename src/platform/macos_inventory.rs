//! Unprivileged selection intents from fresh Mac metadata. This creates neither
//! a media lease nor permission to open, unmount or write a device.
use super::{
    inventory::{Observation, Report},
    macos_media::Choice,
};
use crate::cancel;
use anyhow::{Result, ensure};

pub struct InventoryEntry {
    pub choice: Option<Choice>,
    pub size: u64,
    pub unavailable_reason: String,
    label: String,
}
impl InventoryEntry {
    pub fn display(&self) -> String {
        if self.choice.is_some() {
            self.label.clone()
        } else {
            format!("{} [Unavailable: {}]", self.label, self.unavailable_reason)
        }
    }
}

fn from_report(
    report: &Report,
    cancel: &cancel::Token,
    mut inspect: impl FnMut(&str) -> Result<Choice>,
    mut protect: impl FnMut(&str) -> Result<()>,
) -> Result<Vec<InventoryEntry>> {
    let mut entries = Vec::new();
    for entry in report.entries() {
        cancel.check()?;
        let Observation::Macos {
            bsd_name,
            registry_entry_id,
            size,
            removable: Some(true),
            writable,
            ..
        } = &entry.observation
        else {
            continue;
        };
        let expected = Choice {
            bsd_name: bsd_name.clone(),
            registry_id: *registry_entry_id,
            capacity: *size,
        };
        let observed = (|| {
            expected.validate()?;
            ensure!(
                *writable == Some(true),
                "media are read-only or writability is unknown"
            );
            let current = inspect(bsd_name)?;
            ensure!(
                current == expected,
                "media identity or capacity changed during discovery"
            );
            protect(bsd_name)?;
            Ok(current)
        })();
        // A cancelled refresh never publishes its partial list of candidates.
        cancel.check()?;
        let (choice, unavailable_reason) = match observed {
            Ok(choice) => (Some(choice), String::new()),
            Err(error) => (None, format!("{error:#}")),
        };
        entries.push(InventoryEntry {
            choice,
            size: *size,
            unavailable_reason,
            label: format!(
                "{bsd_name} — {:.1} GiB — IOMedia {registry_entry_id}",
                *size as f64 / 1024_f64.powi(3)
            ),
        });
    }
    cancel.check()?;
    Ok(entries)
}

#[cfg(target_os = "macos")]
pub fn inventory(cancel: &cancel::Token) -> Result<Vec<InventoryEntry>> {
    cancel.check()?;
    let report = super::inventory::collect(cancel)?;
    let protection = super::topology_source::macos_system_protection(cancel);
    from_report(
        &report,
        cancel,
        |name| super::macos_media::describe(name)?.selection_intent(),
        |name| {
            protection
                .as_ref()
                .map_err(|_| anyhow::anyhow!("running-system backing cannot be established"))?
                .check_target_layout(name)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn choice() -> Choice {
        Choice {
            bsd_name: "disk8".into(),
            registry_id: 88,
            capacity: 32_000_000_000,
        }
    }
    fn observation(choice: &Choice) -> Observation {
        Observation::Macos {
            bsd_name: choice.bsd_name.clone(),
            registry_entry_id: choice.registry_id,
            size: choice.capacity,
            removable: Some(true),
            writable: Some(true),
            open: Some(true),
        }
    }
    fn report(observations: Vec<Observation>) -> Report {
        super::super::inventory::from_observations(observations).unwrap()
    }
    #[test]
    fn mounted_card_is_only_an_intent_and_retains_exact_registry_identity() {
        let expected = choice();
        let entries = from_report(
            &report(vec![observation(&expected)]),
            &cancel::Token::default(),
            |name| {
                assert_eq!(name, "disk8");
                Ok(expected.clone())
            },
            |name| {
                assert_eq!(name, "disk8");
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].choice, Some(expected));
        assert!(entries[0].unavailable_reason.is_empty());
        assert!(entries[0].display().contains("IOMedia 88"));
        // Open/mounted status is not permission to unmount. The helper must
        // acquire its own claim and obtain the explicit non-forced consent.
    }
    #[test]
    fn same_name_replacement_changed_size_and_wrong_name_remain_unselectable() {
        let expected = choice();
        for field in ["registry", "size", "name"] {
            let mut replacement = expected.clone();
            match field {
                "registry" => replacement.registry_id += 1,
                "size" => replacement.capacity += 512,
                _ => replacement.bsd_name = "disk9".into(),
            }
            let entries = from_report(
                &report(vec![observation(&expected)]),
                &cancel::Token::default(),
                |_| Ok(replacement.clone()),
                |_| panic!("changed selection reached system protection"),
            )
            .unwrap();
            assert!(entries[0].choice.is_none());
            assert!(entries[0].unavailable_reason.contains("changed"));
            assert!(entries[0].display().contains("Unavailable"));
        }
    }
    #[test]
    fn unknown_system_backing_readonly_and_capacity_refusal_stay_visible() {
        let expected = choice();
        let entries = from_report(
            &report(vec![observation(&expected)]),
            &cancel::Token::default(),
            |_| Ok(expected.clone()),
            |_| anyhow::bail!("running-system backing cannot be established"),
        )
        .unwrap();
        assert!(entries[0].choice.is_none());
        assert!(entries[0].unavailable_reason.contains("running-system"));
        for size in [64 * 1024 * 1024, 6_000_000_000_000] {
            let mut other = expected.clone();
            other.capacity = size;
            let entries = from_report(
                &report(vec![observation(&other)]),
                &cancel::Token::default(),
                |_| panic!("unsupported capacity reached fresh description"),
                |_| panic!("unsupported capacity reached protection"),
            )
            .unwrap();
            assert!(entries[0].choice.is_none());
            assert_eq!(entries[0].size, size);
        }
        let mut readonly = observation(&expected);
        if let Observation::Macos { writable, .. } = &mut readonly {
            *writable = None;
        }
        let entries = from_report(
            &report(vec![readonly]),
            &cancel::Token::default(),
            |_| panic!("unknown writability reached description"),
            |_| panic!("unknown writability reached protection"),
        )
        .unwrap();
        assert!(entries[0].choice.is_none());
    }
    #[test]
    fn cancellation_discards_the_entire_partial_refresh() {
        let first = choice();
        let mut second = first.clone();
        second.bsd_name = "disk9".into();
        second.registry_id = 99;
        let report = report(vec![observation(&first), observation(&second)]);
        let cancel = cancel::Token::default();
        let mut calls = 0;
        let error = from_report(
            &report,
            &cancel,
            |name| {
                calls += 1;
                if name == "disk9" {
                    cancel.request();
                    Ok(second.clone())
                } else {
                    Ok(first.clone())
                }
            },
            |_| Ok(()),
        )
        .err()
        .unwrap();
        assert!(cancel::is_cancelled(&error));
        assert_eq!(calls, 2);
        assert!(
            from_report(
                &report,
                &cancel,
                |_| panic!("pre-cancelled refresh collected metadata"),
                |_| panic!("pre-cancelled refresh collected protection")
            )
            .is_err()
        );
    }
}
