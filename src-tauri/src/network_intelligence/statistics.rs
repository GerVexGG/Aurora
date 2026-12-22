use serde::Serialize;

#[derive(Clone, Copy, Default, Serialize)]
pub(super) struct Stats {
    pub min: Option<f64>,
    pub mean: Option<f64>,
    pub median: Option<f64>,
    pub p95: Option<f64>,
    pub max: Option<f64>,
    pub spread: Option<f64>,
}

pub(super) fn summarize(values: impl IntoIterator<Item = f64>) -> Stats {
    let mut values: Vec<_> = values
        .into_iter()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .collect();
    if values.is_empty() {
        return Stats::default();
    }
    values.sort_unstable_by(f64::total_cmp);
    let n = values.len();
    let middle = n / 2;
    let median = if n % 2 == 0 {
        (values[middle - 1] + values[middle]) / 2.0
    } else {
        values[middle]
    };
    Stats {
        min: Some(values[0]),
        mean: Some(values.iter().sum::<f64>() / n as f64),
        median: Some(median),
        p95: Some(values[(n * 95).div_ceil(100) - 1]),
        max: Some(values[n - 1]),
        spread: Some(values[n - 1] - values[0]),
    }
}

#[test]
fn quantiles_preserve_submillisecond_measurements_and_require_successes() {
    let stats = summarize([8., 0.2, 3., 1.]);
    assert_eq!(stats.median, Some(2.));
    assert_eq!(stats.p95, Some(8.));
    assert_eq!(stats.spread, Some(7.8));
    assert!(summarize([]).p95.is_none());
}
