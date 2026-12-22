use super::check_registry::Check;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Critical,
    Warning,
    Healthy,
    Information,
    Unavailable,
    Inconclusive,
    NotTested,
}
impl Status {
    pub(super) fn observed(self) -> bool {
        matches!(
            self,
            Self::Critical | Self::Warning | Self::Healthy | Self::Information
        )
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct Finding {
    pub key: String,
    pub status: Status,
    pub title: String,
    pub evidence: String,
    pub source: String,
    pub at: u64,
    pub explanation: String,
    pub confidence: String,
    pub limits: String,
    pub action: String,
}

pub(super) fn finding(
    check: Check,
    key: &str,
    status: Status,
    title: &str,
    evidence: impl Into<String>,
    at: u64,
    reason: (&str, &str, &str),
) -> Finding {
    Finding {
        key: key.into(),
        status,
        title: title.into(),
        evidence: evidence.into(),
        source: check.descriptor().source.into(),
        at,
        explanation: reason.0.into(),
        limits: reason.1.into(),
        action: reason.2.into(),
        confidence: if status.observed() {
            "Подтверждено источником"
        } else {
            "Ограничена доступными данными"
        }
        .into(),
    }
}

pub(super) fn unknown(
    check: Check,
    code: &str,
    at: u64,
    explanation: &str,
    action: &str,
) -> Finding {
    finding(
        check,
        code,
        Status::Unavailable,
        check.descriptor().title,
        "Данные не получены",
        at,
        (
            explanation,
            "Остальные независимые проверки выполняются отдельно.",
            action,
        ),
    )
}

pub(super) fn low_free(available: u64, total: u64) -> Option<bool> {
    (total > 0 && available <= total)
        .then(|| available < 10 * 1024_u64.pow(3) && available <= total / 10)
}

pub(super) fn fresh(at: u64, current: u64, max_age_ms: u64) -> bool {
    at > 0 && current.checked_sub(at).is_some_and(|age| age <= max_age_ms)
}

pub(super) fn device_error(code: u64) -> Status {
    match code {
        0 => Status::Healthy,
        22 => Status::Information,
        _ => Status::Warning,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn free_space_requires_two_thresholds_and_consistent_input() {
        let gib = 1024_u64.pow(3);
        assert_eq!(low_free(5 * gib, 100 * gib), Some(true));
        assert_eq!(low_free(5 * gib, 20 * gib), Some(false));
        assert_eq!(low_free(2 * gib, gib), None);
        assert_eq!(low_free(0, 0), None);
        assert!(!fresh(10, 8, 200));
        assert!(!fresh(10, 100, 50));
        assert_eq!(device_error(22), Status::Information);
        assert_eq!(device_error(28), Status::Warning);
    }
}
