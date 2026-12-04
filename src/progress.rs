//! Phase-local throughput; the UI owns the live elapsed clock. No guessed ETA.
use std::time::{Duration, Instant};
pub struct Meter {
    start: Instant,
    phase: String,
    phase_start: Duration,
    baseline: u64,
}
impl Default for Meter {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            phase: String::new(),
            phase_start: Duration::ZERO,
            baseline: 0,
        }
    }
}
impl Meter {
    pub fn sample(&mut self, phase: &str, done: u64, total: Option<u64>) -> String {
        self.at(phase, done, total, self.start.elapsed())
    }
    fn at(&mut self, phase: &str, done: u64, total: Option<u64>, elapsed: Duration) -> String {
        if self.phase != phase || done < self.baseline {
            self.phase = phase.into();
            self.phase_start = elapsed;
            self.baseline = done;
        }
        if total.is_none() && done == 0 {
            return phase.into();
        }
        let seconds = elapsed.saturating_sub(self.phase_start).as_secs_f64();
        let rate = if seconds >= 0.1 {
            format!(
                "{:.1} MiB/s",
                done.saturating_sub(self.baseline) as f64 / 1048576.0 / seconds
            )
        } else {
            "measuring rate…".into()
        };
        let bytes = match total {
            Some(total) => format!(
                "{:.1} / {:.1} MiB",
                done as f64 / 1048576.0,
                total as f64 / 1048576.0
            ),
            None => format!("{:.1} MiB", done as f64 / 1048576.0),
        };
        format!("{phase} · {bytes} · {rate}")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rates_reset_per_phase_and_unknown_totals_stay_unknown() {
        let mut m = Meter::default();
        m.at("Download", 0, Some(10485760), Duration::ZERO);
        assert!(
            m.at("Download", 2097152, Some(10485760), Duration::from_secs(2))
                .contains("1.0 MiB/s")
        );
        let first = m.at("Verify", 0, None, Duration::from_secs(4));
        assert_eq!(first, "Verify");
        assert!(!first.contains(" / "));
        let next = m.at("Verify", 4194304, None, Duration::from_secs(6));
        assert!(next.contains("2.0 MiB/s"));
    }
}
