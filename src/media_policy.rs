//! Shared reviewed-card capacity policy; small file/transport fixtures are not
//! production media admission and deliberately do not call this validator.
pub const LARGE_TARGET_BYTES: u64 = 64 * 1024 * 1024 * 1024;
pub fn validate_card_capacity(bytes: u64) -> anyhow::Result<()> {
    anyhow::ensure!(
        (15_000_000_000..=2_000_000_000_000).contains(&bytes) && bytes.is_multiple_of(512),
        "unsupported selected card capacity"
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    #[test]
    fn reviewed_card_range_is_aligned_and_never_admits_component_fixtures() {
        for bytes in [
            15_000_000_000,
            16_000_000_000,
            64 * 1024 * 1024 * 1024,
            2_000_000_000_000,
        ] {
            assert!(super::validate_card_capacity(bytes).is_ok());
        }
        for bytes in [
            0,
            64 * 1024 * 1024,
            15_000_000_000 - 512,
            16_000_000_001,
            2_000_000_000_000 + 512,
            u64::MAX,
        ] {
            assert!(super::validate_card_capacity(bytes).is_err());
        }
    }
}
