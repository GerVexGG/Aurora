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
    ServicesInventory,
    ServicesTree,
    ServicesEvents,
    ServicesFile,
    ServicesSnapshot,
    ServicesExport,
    ServicesOpen,
    AppsInventory,
    AppsStorage,
    AppsSecurity,
    AppsSnapshot,
    AppsExport,
    AppsOpen,
    NetworkInterfaces,
    NetworkIp,
    NetworkDns,
    NetworkTls,
    NetworkExport,
    NetworkBenchmark,
    NetworkDiagnostics,
    NetworkLatency,
    ProcessRecording,
    ProcessExport,
    SystemDiagnostics,
    HardwareReport,
    HardwareIds,
    UnifiedDiagnostics,
    UnifiedReport,
    StorageScan,
    StorageDuplicates,
    StorageSimilarImages,
    StorageCompare,
    StorageInsights,
    StorageZipInspect,
    StorageHash,
    ToolboxHash,
    StorageExport,
    CleanupPreview,
    CleanupExecute,
    CleanupComponents,
    CleanupLeftovers,
    CleanupOpen,
    ZipCreate,
    RarCreate,
    PollingChange,
    PollingRollback,
}

impl Kind {
    pub fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::ServicesInventory => ("services", "Инвентаризация служб"),
            Self::ServicesTree => ("services", "Зависимости службы"),
            Self::ServicesEvents => ("services", "Чтение событий SCM"),
            Self::ServicesFile => ("services", "Проверка файла службы"),
            Self::ServicesSnapshot => ("services", "Снимок служб"),
            Self::ServicesExport => ("services", "Экспорт сведений о службах"),
            Self::ServicesOpen => ("services", "Открытие консоли служб"),
            Self::AppsInventory => ("apps", "Инвентаризация приложений"),
            Self::AppsStorage => ("apps", "Измерение каталога приложения"),
            Self::AppsSecurity => ("apps", "Проверка файла приложения"),
            Self::AppsSnapshot => ("apps", "Снимок приложений"),
            Self::AppsExport => ("apps", "Экспорт списка приложений"),
            Self::AppsOpen => ("apps", "Переход в интерфейс Windows"),
            Self::NetworkInterfaces => ("network", "Локальный профиль IP"),
            Self::NetworkIp => ("network", "Публичный профиль IP и оператор"),
            Self::NetworkDns => ("network", "Запрос DNS"),
            Self::NetworkTls => ("network", "Проверка TLS-сертификата"),
            Self::NetworkBenchmark => ("network", "Сравнение DNS-резолверов"),
            Self::NetworkDiagnostics => ("network", "Диагностика подключения"),
            Self::NetworkLatency => ("network", "Монитор задержки"),
            Self::ProcessRecording => ("processes", "Запись нагрузки процессов"),
            Self::ProcessExport => ("processes", "Экспорт измерений процессов"),
            Self::SystemDiagnostics => ("diagnostics", "Аппаратная диагностика"),
            Self::HardwareReport => ("diagnostics", "Экспорт аппаратного отчёта"),
            Self::HardwareIds => ("diagnostics", "Чтение Hardware ID"),
            Self::UnifiedDiagnostics => ("diagnostics", "Комплексная диагностика"),
            Self::UnifiedReport => ("diagnostics", "Экспорт сводной диагностики"),
            Self::NetworkExport => ("network", "Экспорт сетевой проверки"),
            Self::StorageScan => ("storage", "Сканирование накопителя"),
            Self::StorageDuplicates => ("storage", "Поиск точных дубликатов"),
            Self::StorageSimilarImages => ("storage", "Поиск похожих изображений"),
            Self::StorageInsights => ("storage", "Перепроверка пустой папки"),
            Self::StorageCompare => ("storage", "Сравнение файлов"),
            Self::StorageZipInspect => ("storage", "Чтение структуры ZIP"),
            Self::StorageHash => ("storage", "Вычисление SHA‑256"),
            Self::ToolboxHash => ("toolbox", "Хеширование локального файла"),
            Self::StorageExport => ("storage", "Экспорт анализа файлов"),
            Self::CleanupExecute => ("cleanup", "Очистка подтверждённых файлов"),
            Self::CleanupComponents => ("cleanup", "Анализ компонентов Windows"),
            Self::CleanupLeftovers => ("cleanup", "Проверка возможных остатков"),
            Self::CleanupOpen => ("cleanup", "Открытие обслуживания Windows"),
            Self::CleanupPreview => ("cleanup", "Анализ центра очистки"),
            Self::ZipCreate => ("scripts", "Создание ZIP-архива"),
            Self::RarCreate => ("scripts", "Создание RAR-архива"),
            Self::PollingChange => ("settings", "Изменение частоты опроса"),
            Self::PollingRollback => ("settings", "Восстановление частоты опроса"),
        }
    }
    pub fn heavy(self) -> bool {
        matches!(
            self,
            Self::NetworkInterfaces
                | Self::NetworkIp
                | Self::NetworkDns
                | Self::NetworkTls
                | Self::NetworkExport
                | Self::NetworkBenchmark
                | Self::NetworkDiagnostics
                | Self::NetworkLatency
                | Self::ProcessExport
                | Self::SystemDiagnostics
                | Self::HardwareReport
                | Self::HardwareIds
                | Self::UnifiedDiagnostics
                | Self::UnifiedReport
                | Self::StorageScan
                | Self::StorageDuplicates
                | Self::StorageSimilarImages
                | Self::StorageInsights
                | Self::StorageCompare
                | Self::StorageZipInspect
                | Self::StorageHash
                | Self::ToolboxHash
                | Self::StorageExport
                | Self::CleanupPreview
                | Self::ZipCreate
                | Self::RarCreate
        )
    }
    pub fn conflicts(self, other: Self) -> bool {
        self == other
            || matches!(
                (self, other),
                (Self::ZipCreate, Self::RarCreate)
                    | (Self::RarCreate, Self::ZipCreate)
                    | (Self::UnifiedDiagnostics, Self::SystemDiagnostics)
                    | (Self::SystemDiagnostics, Self::UnifiedDiagnostics)
            )
            || (self.names().0 == "settings" && other.names().0 == "settings")
            || matches!(
                (self, other),
                (Self::CleanupPreview, Self::CleanupExecute)
                    | (Self::CleanupExecute, Self::CleanupPreview)
            )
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
    #[serde(default)]
    pub directory_identity: Option<String>,
    pub format: ReportFormat,
    #[serde(default)]
    pub kinds: Option<Vec<Kind>>,
    #[serde(default = "default_auto_files")]
    pub max_files: u32,
    #[serde(default = "default_auto_mib")]
    pub max_total_mib: u32,
}

fn default_auto_files() -> u32 {
    100
}
fn default_auto_mib() -> u32 {
    64
}

impl AutoExport {
    pub fn accepts(&self, kind: Kind) -> bool {
        self.kinds
            .as_ref()
            .is_none_or(|kinds| kinds.contains(&kind))
    }

    pub fn validate(&self) -> Result<(), Error> {
        if !(1..=500).contains(&self.max_files) || !(1..=256).contains(&self.max_total_mib) {
            return Err(Error::invalid(
                "reports",
                "Допустимые лимиты от 1 до 500 файлов и от 1 до 256 МиБ.",
            ));
        }
        if self.kinds.as_ref().is_some_and(|kinds| {
            kinds.is_empty()
                || kinds.len() > 64
                || kinds
                    .iter()
                    .enumerate()
                    .any(|(i, kind)| kinds[..i].contains(kind))
        }) {
            return Err(Error::invalid(
                "reports",
                "Выберите уникальные типы операций для автоэкспорта.",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct AutoExportResult {
    pub at: u64,
    pub path: Option<std::path::PathBuf>,
    pub error: Option<String>,
}
