//! Shared request contract; Linux v1 wire fields remain unchanged.
use crate::{provision, target, write};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
pub struct WriteRequest {
    pub image_path: PathBuf,
    pub sums_path: PathBuf,
    pub compressed_sha256: String,
    pub raw_sha256: String,
    pub target: target::Target,
    pub mode: write::DataMode,
    #[serde(default)]
    pub provision: Option<provision::Settings>,
    #[serde(default)]
    pub large_target_ack: bool,
}

#[derive(Serialize, Deserialize)]
pub struct BackupRequest {
    pub target: target::Target,
}

pub const PROTOCOL_VERSION: &str = "1";

#[cfg(test)]
mod tests {
    #[test]
    fn linux_v1_wire_format_survives_platform_extraction() {
        let request = serde_json::json!({"image_path":"fixture.img.xz", "sums_path":"SHA256SUMS", "compressed_sha256":"a", "raw_sha256":"b", "target":{"stable_path":"/fixture", "device_path":"/fixture", "major_minor":"0:0", "diskseq":7, "size":16000000000u64, "model":"fixture", "serial":"fixture"}, "mode":"Fresh", "provision":null, "large_target_ack":false});
        let parsed: super::WriteRequest = serde_json::from_value(request.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), request);
        assert_eq!(super::PROTOCOL_VERSION, "1");
    }
}
