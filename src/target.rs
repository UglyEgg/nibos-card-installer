//! Reviewed target wire model. Linux identity fields are not native identities on other OSes.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const LARGE_TARGET_BYTES: u64 = 64 * 1024 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub stable_path: PathBuf,
    pub device_path: PathBuf,
    pub major_minor: String,
    pub diskseq: u64,
    pub size: u64,
    pub model: String,
    pub serial: String,
}

impl Target {
    pub fn display(&self) -> String {
        format!(
            "{} — {:.1} GiB — {} — {}",
            self.model,
            self.size as f64 / 1024_f64.powi(3),
            self.serial,
            self.stable_path.display()
        )
    }

    pub fn identity_matches(&self, other: &Self) -> bool {
        self.stable_path == other.stable_path
            && self.device_path == other.device_path
            && self.major_minor == other.major_minor
            && self.diskseq == other.diskseq
            && self.size == other.size
            && self.serial == other.serial
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InventoryEntry {
    pub device_path: PathBuf,
    pub size: u64,
    pub model: String,
    pub serial: String,
    pub target: Option<Target>,
    pub unavailable_reason: String,
}

impl InventoryEntry {
    pub fn display(&self) -> String {
        if let Some(target) = &self.target {
            return target.display();
        }
        format!(
            "{} — {:.1} GiB — {} — {} [Unavailable: {}]",
            self.model,
            self.size as f64 / 1024_f64.powi(3),
            self.serial,
            self.device_path.display(),
            self.unavailable_reason
        )
    }
}

pub use crate::platform::target_backend::{discover, inventory, revalidate};
