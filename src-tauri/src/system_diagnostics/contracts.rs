use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Availability {
    Available,
    Stale,
    AccessDenied,
    DriverMissing,
    DriverBlocked,
    Unsupported,
    InitializationFailed,
    ServiceUnavailable,
    Timeout,
    Unknown,
}

impl Availability {
    pub fn label(self) -> &'static str {
        match self {
            Self::Available => "Доступно",
            Self::Stale => "Устарело",
            Self::AccessDenied => "Отказано в доступе",
            Self::DriverMissing => "Драйвер отсутствует",
            Self::DriverBlocked => "Драйвер заблокирован",
            Self::Unsupported => "Источник не поддерживается",
            Self::InitializationFailed => "Ошибка инициализации",
            Self::ServiceUnavailable => "Источник недоступен",
            Self::Timeout => "Истекло время ожидания",
            Self::Unknown => "Причина не установлена",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Metric {
    pub label: String,
    pub value: Option<String>,
    pub unit: Option<&'static str>,
    pub source: &'static str,
    pub status: Availability,
    pub reason: Option<String>,
    pub measured_at: Option<u64>,
    #[serde(skip)]
    pub local_only: bool,
}

impl Metric {
    pub fn text(label: &str, value: Option<impl ToString>, source: &'static str) -> Self {
        let value = value.and_then(|v| safe_text(&v.to_string()));
        let status = if value.is_some() {
            Availability::Available
        } else {
            Availability::Unknown
        };
        Self {
            label: label.into(),
            value,
            unit: None,
            source,
            status,
            reason: (status != Availability::Available)
                .then(|| "Источник не вернул значение.".into()),
            measured_at: None,
            local_only: false,
        }
    }

    pub fn number(
        label: &str,
        value: Option<impl ToString>,
        unit: &'static str,
        source: &'static str,
    ) -> Self {
        Self {
            unit: Some(unit),
            ..Self::text(label, value, source)
        }
    }

    pub fn flag(label: &str, value: Option<bool>, source: &'static str) -> Self {
        Self::text(label, value.map(|on| if on { "Да" } else { "Нет" }), source)
    }

    pub fn provider(mut self, status: Availability) -> Self {
        if self.value.is_none()
            && status != Availability::Available
            && status != Availability::Unknown
        {
            self.status = status;
            self.reason = Some(status.label().into());
        }
        self
    }

    pub fn local_only(mut self) -> Self {
        self.local_only = true;
        self
    }

    pub fn unavailable(
        label: &str,
        source: &'static str,
        status: Availability,
        reason: &str,
    ) -> Self {
        Self {
            label: label.into(),
            value: None,
            unit: None,
            source,
            status,
            reason: Some(reason.into()),
            measured_at: None,
            local_only: false,
        }
    }
}

pub(super) fn safe_text(value: &str) -> Option<String> {
    let clean: String = value
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(192)
        .collect();
    let invalid = [
        "",
        "unknown",
        "not specified",
        "to be filled by o.e.m.",
        "default string",
        "system product name",
        "none",
        "n/a",
    ];
    (!invalid.iter().any(|s| clean.eq_ignore_ascii_case(s))).then_some(clean)
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Device {
    #[serde(skip)]
    pub(super) comparison_id: Option<String>,
    pub title: String,
    pub metrics: Vec<Metric>,
}

impl Device {
    pub fn new(title: impl Into<String>, metrics: Vec<Metric>) -> Self {
        Self {
            comparison_id: None,
            title: title.into(),
            metrics,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Severity {
    Healthy,
    Warning,
    Critical,
    Information,
    Unavailable,
    Inconclusive,
    NotTested,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Healthy => "В норме",
            Self::Warning => "Внимание",
            Self::Critical => "Критично",
            Self::Information => "Информация",
            Self::Unavailable => "Данные недоступны",
            Self::Inconclusive => "Недостаточно данных",
            Self::NotTested => "Проверка не выполнялась",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Finding {
    pub title: String,
    pub category: &'static str,
    pub status: Severity,
    pub source: &'static str,
    pub evidence: String,
    pub explanation: &'static str,
    pub confidence: &'static str,
    pub limitations: &'static str,
    pub recommendation: &'static str,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub(crate) struct Timing {
    pub source: &'static str,
    pub duration_ms: u64,
    pub status: Availability,
}
