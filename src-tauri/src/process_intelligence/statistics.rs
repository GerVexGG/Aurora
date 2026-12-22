use serde::Serialize;

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub(super) struct Stats {
    pub current: Option<f64>,
    pub average: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub median: Option<f64>,
    pub p95: Option<f64>,
    pub samples: usize,
    pub missing: usize,
    pub covered_ms: u64,
}

#[derive(Default)]
pub(super) struct Accumulator {
    weighted: Vec<(f64, u64)>,
    stats: Stats,
    integral: f64,
}

impl Accumulator {
    pub fn add(&mut self, value: Option<f64>, ms: u64) {
        self.hold(value, value, ms);
    }

    pub fn hold(&mut self, value: Option<f64>, held: Option<f64>, ms: u64) {
        let value = value.filter(|v| v.is_finite() && *v >= 0.0);
        self.stats.current = value;
        let Some(value) = value else {
            self.stats.missing += 1;
            return;
        };
        self.stats.samples += 1;
        self.stats.min = Some(self.stats.min.map_or(value, |old| old.min(value)));
        self.stats.max = Some(self.stats.max.map_or(value, |old| old.max(value)));
        if let Some(value) = held.filter(|&n| n.is_finite() && n >= 0.0 && ms > 0) {
            self.stats.covered_ms += ms;
            self.integral += value * ms as f64;
            self.weighted.push((value, ms));
        }
    }

    pub fn finish(mut self) -> Stats {
        if self.stats.covered_ms == 0 {
            return self.stats;
        }
        self.stats.average = Some(self.integral / self.stats.covered_ms as f64);
        self.weighted.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let quantile = |percent: u64| {
            let threshold = (self.stats.covered_ms * percent).div_ceil(100);
            let mut weight = 0;
            self.weighted.iter().find_map(|&(value, ms)| {
                weight += ms;
                (weight >= threshold).then_some(value)
            })
        };
        self.stats.median = quantile(50);
        if self.weighted.len() >= 20 {
            self.stats.p95 = quantile(95);
        }
        self.stats
    }
}

pub(super) fn delta(previous: Option<u64>, next: Option<u64>) -> Option<u64> {
    next?.checked_sub(previous?)
}

pub(super) fn rate(amount: Option<u64>, elapsed_ms: u64) -> Option<f64> {
    (elapsed_ms > 0)
        .then(|| amount.map(|amount| amount as f64 * 1_000.0 / elapsed_ms as f64))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_and_missing_values_remain_distinct() {
        assert_eq!(delta(Some(8), Some(3)), None);
        assert_eq!(delta(Some(8), Some(8)), Some(0));
        assert_eq!(rate(None, 2000), None);
        assert_eq!(rate(Some(10), 2000), Some(5.0));
        assert_eq!(rate(Some(10), 0), None);
    }

    #[test]
    fn weights_are_observed_durations_and_percentiles_ignore_gaps() {
        let mut acc = Accumulator::default();
        for _ in 0..19 {
            acc.add(Some(0.0), 100);
        }
        acc.add(Some(10.0), 8100);
        acc.add(None, 5000);
        let stats = acc.finish();
        assert_eq!(stats.average, Some(8.1));
        assert_eq!(stats.median, Some(10.0));
        assert_eq!(stats.p95, Some(10.0));
        assert_eq!(stats.covered_ms, 10_000);
        assert_eq!(stats.current, None);
        assert_eq!(stats.missing, 1);
    }
}
