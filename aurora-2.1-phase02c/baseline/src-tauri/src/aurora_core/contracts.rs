use serde::{Deserialize, Serialize};
use std::{
    io,
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Category {
    AccessDenied,
    NotFound,
    Unsupported,
    InvalidInput,
    Timeout,
    Cancelled,
    Conflict,
    ResourceBusy,
    DependencyUnavailable,
    PartialFailure,
    InternalError,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Error {
    pub code: String,
    pub message: String,
    pub source: String,
    pub category: Category,
    pub retryable: bool,
    pub os_code: Option<i32>,
}

impl Error {
    pub fn new(code: &str, category: Category, source: &str, message: &str) -> Self {
        let retryable = matches!(
            category,
            Category::ResourceBusy | Category::Timeout | Category::DependencyUnavailable
        );
        Self {
            code: code.into(),
            message: message.into(),
            source: source.into(),
            category,
            retryable,
            os_code: None,
        }
    }

    pub fn io(source: &str, error: &io::Error) -> Self {
        let (code, category, message) = match (error.kind(), error.raw_os_error()) {
            (_, Some(32 | 33)) => (
                "file_busy",
                Category::ResourceBusy,
                "Файл занят другим процессом.",
            ),
            (io::ErrorKind::PermissionDenied, _) => (
                "access_denied",
                Category::AccessDenied,
                "Windows отказала в доступе.",
            ),
            (io::ErrorKind::NotFound, _) => (
                "not_found",
                Category::NotFound,
                "Файл или папка отсутствуют.",
            ),
            (io::ErrorKind::AlreadyExists, _) => (
                "destination_exists",
                Category::Conflict,
                "Файл отчёта уже существует.",
            ),
            (io::ErrorKind::TimedOut, _) => (
                "io_timeout",
                Category::Timeout,
                "Операция ввода-вывода превысила время ожидания.",
            ),
            (io::ErrorKind::InvalidInput, _) => (
                "invalid_input",
                Category::InvalidInput,
                "Неверный путь или параметр.",
            ),
            _ => (
                "io_failed",
                Category::InternalError,
                "Не удалось завершить файловую операцию.",
            ),
        };
        let mut result = Self::new(code, category, source, message);
        result.os_code = error.raw_os_error();
        result
    }
    pub fn cancelled(source: &str) -> Self {
        Self::new(
            "operation_cancelled",
            Category::Cancelled,
            source,
            "Операция отменена.",
        )
    }
    pub fn invalid(source: &str, message: &str) -> Self {
        Self::new("invalid_input", Category::InvalidInput, source, message)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    StorageScan,
    StorageDuplicates,
    StorageSimilarImages,
    StorageHash,
    StorageExport,
    CleanupPreview,
    ZipCreate,
    PollingChange,
    PollingRollback,
}

impl Kind {
    pub fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::StorageScan => ("storage", "Сканирование накопителя"),
            Self::StorageDuplicates => ("storage", "Поиск точных дубликатов"),
            Self::StorageSimilarImages => ("storage", "Поиск похожих изображений"),
            Self::StorageHash => ("storage", "Вычисление SHA‑256"),
            Self::StorageExport => ("storage", "Экспорт анализа файлов"),
            Self::CleanupPreview => ("cleanup", "Анализ центра очистки"),
            Self::ZipCreate => ("scripts", "Создание ZIP-архива"),
            Self::PollingChange => ("settings", "Изменение частоты опроса"),
            Self::PollingRollback => ("settings", "Восстановление частоты опроса"),
        }
    }
    pub fn heavy(self) -> bool {
        matches!(
            self,
            Self::StorageScan
                | Self::StorageDuplicates
                | Self::StorageSimilarImages
                | Self::StorageHash
                | Self::StorageExport
                | Self::CleanupPreview
                | Self::ZipCreate
        )
    }
    pub fn conflicts(self, other: Self) -> bool {
        self == other || (self.names().0 == "settings" && other.names().0 == "settings")
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Queued,
    Running,
    Cancelling,
    Cancelled,
    Completed,
    CompletedWithWarnings,
    Failed,
    Interrupted,
}

impl Status {
    pub fn terminal(self) -> bool {
        !matches!(self, Self::Queued | Self::Running | Self::Cancelling)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "В очереди",
            Self::Running => "Выполняется",
            Self::Cancelling => "Отмена",
            Self::Cancelled => "Отменена",
            Self::Completed => "Завершена",
            Self::CompletedWithWarnings => "Завершена с предупреждениями",
            Self::Failed => "Ошибка",
            Self::Interrupted => "Прервана",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Outcome {
    pub summary: String,
    pub processed: u64,
    pub errors: u64,
    pub bytes: Option<u64>,
}
impl Outcome {
    pub fn counts(summary: &str, processed: u64, errors: u64, bytes: Option<u64>) -> Self {
        Self {
            summary: summary.into(),
            processed,
            errors,
            bytes,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RollbackState {
    Available,
    #[default]
    Unavailable,
    Conflict,
    InProgress,
    Restored,
    PartiallyRestored,
    Failed,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Undo {
    PollingRate { before: u64, after: u64 },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Operation {
    pub id: String,
    pub module: String,
    pub kind: Kind,
    pub title: String,
    pub status: Status,
    pub created_at: u64,
    pub started_at: Option<u64>,
    pub finished_at: Option<u64>,
    pub progress: Option<u8>,
    pub stage: String,
    pub can_cancel: bool,
    pub result: Option<Outcome>,
    pub error: Option<Error>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub rollback: RollbackState,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Record {
    pub schema: u32,
    pub operation: Operation,
    #[serde(default)]
    pub undo: Option<Undo>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReportFormat {
    Json,
    Csv,
    Html,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct AutoExport {
    pub directory: std::path::PathBuf,
    pub format: ReportFormat,
}
