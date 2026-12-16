use std::{
    fmt,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Duration,
};

const LONGEST: usize = 10_000;
const FREEZE: usize = 100;

pub struct Pauses(Vec<AtomicU64>);

#[derive(Debug, PartialEq, Eq)]
pub struct Summary {
    median: usize,
    p99: usize,
    longest: usize,
    freezes: u64,
}

impl Default for Pauses {
    fn default() -> Self {
        Self((0..=LONGEST).map(|_| AtomicU64::new(0)).collect())
    }
}

impl Pauses {
    pub fn record(&self, pause: Duration) {
        let millis = (pause.as_secs_f64() * 1000.0).round() as usize;
        self.0[millis.min(LONGEST)].fetch_add(1, Relaxed);
    }

    pub fn take(&self) -> Option<Summary> {
        let counts: Vec<u64> = self.0.iter().map(|count| count.swap(0, Relaxed)).collect();
        let total: u64 = counts.iter().sum();
        if total == 0 {
            return None;
        }
        let at = |percent: u64| {
            let mut left = (total * percent).div_ceil(100);
            counts
                .iter()
                .position(|&count| {
                    left = left.saturating_sub(count);
                    left == 0
                })
                .unwrap_or(LONGEST)
        };
        Some(Summary {
            median: at(50),
            p99: at(99),
            longest: at(100),
            freezes: counts[FREEZE..].iter().sum(),
        })
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "pause between updates: median {} ms, p99 {} ms, longest {} ms, {} of {FREEZE} ms or more",
            self.median, self.p99, self.longest, self.freezes,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pauses(millis: impl IntoIterator<Item = u64>) -> Pauses {
        let pauses = Pauses::default();
        for value in millis {
            pauses.record(Duration::from_millis(value));
        }
        pauses
    }

    #[test]
    fn summary_finds_median_p99_longest_and_freezes() {
        let pauses = pauses((1..=200).rev());

        assert_eq!(
            pauses.take(),
            Some(Summary {
                median: 100,
                p99: 198,
                longest: 200,
                freezes: 101,
            })
        );
    }

    #[test]
    fn every_summary_starts_from_scratch() {
        let pauses = pauses([33, 34]);

        pauses.take();

        assert_eq!(pauses.take(), None);
    }

    #[test]
    fn very_long_pause_is_counted_at_the_limit() {
        let pauses = pauses([1_000_000]);

        assert_eq!(pauses.take().unwrap().longest, LONGEST);
    }
}
