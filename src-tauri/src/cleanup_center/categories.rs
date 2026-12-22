use crate::windows_host;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) struct Spec {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub paths_hint: &'static str,
    pub requires_admin: bool,
    pub dirs: Vec<PathBuf>,
}

pub(super) fn specs() -> Vec<Spec> {
    #[cfg(windows)]
    let (local, roaming, windows) = {
        use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_RoamingAppData};
        (
            windows_host::known_folder(&FOLDERID_LocalAppData),
            windows_host::known_folder(&FOLDERID_RoamingAppData),
            windows_host::windows_directory(),
        )
    };
    let local_app_data = local
        .as_ref()
        .map(|p| p.to_string_lossy())
        .unwrap_or_default();
    let user_temp_dirs = local
        .as_ref()
        .map(|root| root.join("Temp"))
        .into_iter()
        .collect();
    let sys_temp_dirs = windows
        .as_ref()
        .map(|root| root.join("Temp"))
        .into_iter()
        .collect();

    // 3. Кэш миниатюр Проводника (thumbcache_*.db)
    let explorer_dir = if !local_app_data.is_empty() {
        vec![PathBuf::from(local_app_data.as_ref()).join(r"Microsoft\Windows\Explorer")]
    } else {
        Vec::new()
    };

    // 4. Кэш шейдеров DirectX и видеокарт (DirectX / NVIDIA / AMD)
    let mut shader_dirs = Vec::new();
    if !local_app_data.is_empty() {
        let base = PathBuf::from(local_app_data.as_ref());
        shader_dirs.push(base.join("D3DSCache"));
        shader_dirs.push(base.join(r"NVIDIA\DXCache"));
        shader_dirs.push(base.join(r"NVIDIA\GLCache"));
        shader_dirs.push(base.join(r"AMD\DxCache"));
        shader_dirs.push(base.join(r"AMD\DxcCache"));
        shader_dirs.push(base.join(r"AMD\GLCache"));
    }

    // 6. Системные дампы памяти и крэш-логи (CrashDumps, Minidump, WER)
    let mut dump_dirs = Vec::new();
    if !local_app_data.is_empty() {
        let base = PathBuf::from(local_app_data.as_ref());
        dump_dirs.push(base.join("CrashDumps"));
        dump_dirs.push(base.join(r"Microsoft\Windows\WER\ReportArchive"));
        dump_dirs.push(base.join(r"Microsoft\Windows\WER\ReportQueue"));
    }
    let system_dump_dirs = windows
        .as_ref()
        .into_iter()
        .flat_map(|root| [root.join("Minidump"), root.join("LiveKernelReports")])
        .collect();

    let browser_dirs = local
        .as_ref()
        .into_iter()
        .flat_map(|base| {
            [
                base.join(r"Google\Chrome\User Data"),
                base.join(r"Microsoft\Edge\User Data"),
                base.join(r"Yandex\YandexBrowser\User Data"),
            ]
        })
        .collect();

    let mut discord_dirs = Vec::new();
    if let Some(appdata) = roaming.as_ref() {
        let discord = appdata.join("discord");
        for leaf in ["Cache", "Code Cache", "GPUCache"] {
            let dir = discord.join(leaf);
            if dir.is_dir() {
                discord_dirs.push(dir);
            }
        }
    }

    vec![
        Spec {
            id: "installer_logs",
            name: "Старые журналы установщиков MSI",
            description: "Файлы MSI*.log в корне пользовательского Temp, изменённые не менее 14 дней назад",
            paths_hint: "%LOCALAPPDATA%\\Temp\\MSI*.log",
            requires_admin: false,
            dirs: local
                .as_ref()
                .map(|root| root.join("Temp"))
                .into_iter()
                .collect(),
        },
        Spec {
            id: "aurora_reports",
            name: "Старые локальные отчёты AURORA",
            description: "Отчёты, сохранённые в выделенном каталоге профиля не менее 30 дней назад",
            paths_hint: "Профиль AURORA → reports",
            requires_admin: false,
            dirs: roaming
                .as_ref()
                .map(|root| root.join("AURORA").join("reports"))
                .into_iter()
                .collect(),
        },
        Spec {
            id: "user_temp",
            name: "Временные файлы пользователя",
            description: "Файлы временного каталога текущего профиля, изменённые более суток назад",
            paths_hint: "%LOCALAPPDATA%\\Temp",
            requires_admin: false,
            dirs: user_temp_dirs,
        },
        Spec {
            id: "system_temp",
            name: "Системный Temp (Windows\\Temp)",
            description: "Временные файлы Windows, изменённые более суток назад",
            paths_hint: "C:\\Windows\\Temp",
            requires_admin: true,
            dirs: sys_temp_dirs,
        },
        Spec {
            id: "thumbnails",
            name: "Кэш миниатюр Проводника (Thumbnails)",
            description: "Базы предпросмотра изображений и эскизов папок Проводника Windows (thumbcache_*.db)",
            paths_hint: "%LOCALAPPDATA%\\Microsoft\\Windows\\Explorer\\thumbcache_*.db",
            requires_admin: false,
            dirs: explorer_dir,
        },
        Spec {
            id: "shader_cache",
            name: "Кэш шейдеров DirectX / NVIDIA / AMD",
            description: "Скомпилированные шейдеры игр и графических API (пересоздаются автоматически при запуске)",
            paths_hint: "D3DSCache • NVIDIA\\DXCache • AMD\\DxCache",
            requires_admin: false,
            dirs: shader_dirs,
        },
        Spec {
            id: "recycle_bin",
            name: "Корзина Windows ($Recycle.Bin)",
            description: "Windows показывает содержимое и правила Корзины для текущего пользователя",
            paths_hint: "Параметры Windows → Память",
            requires_admin: false,
            dirs: Vec::new(),
        },
        Spec {
            id: "crash_dumps",
            name: "Пользовательские дампы и отчёты сбоев",
            description: "Аварийные дампы процессов и отчёты Windows Error Reporting текущего профиля.",
            paths_hint: "%LOCALAPPDATA%\\CrashDumps • WER",
            requires_admin: false,
            dirs: dump_dirs,
        },
        Spec {
            id: "system_crash_dumps",
            name: "Системные дампы памяти",
            description: "Минидампы ядра и отчёты LiveKernelReports.",
            paths_hint: "%SystemRoot%\\Minidump • LiveKernelReports",
            requires_admin: true,
            dirs: system_dump_dirs,
        },
        Spec {
            id: "browser_cache",
            name: "Кэш браузеров (Chrome, Edge, Yandex)",
            description: "Временный кэш картинок, стилей и скриптов. Сессии и пароли сохраняются.",
            paths_hint: "Cache • Code Cache • GPUCache",
            requires_admin: false,
            dirs: browser_dirs,
        },
        Spec {
            id: "windows_update",
            name: "Загрузки Windows Update",
            description: "Состояние загрузок Windows Update. Очистку системного хранилища планирует Windows.",
            paths_hint: "%SystemRoot%\\SoftwareDistribution\\Download",
            requires_admin: true,
            dirs: windows
                .as_ref()
                .map(|root| root.join(r"SoftwareDistribution\Download"))
                .into_iter()
                .collect(),
        },
        Spec {
            id: "discord_cache",
            name: "Кэш Discord и мессенджеров",
            description: "Кэшированные превью медиафайлов и голосовых сообщений.",
            paths_hint: "%APPDATA%\\discord\\Cache • Code Cache • GPUCache",
            requires_admin: false,
            dirs: discord_dirs,
        },
    ]
}

#[derive(Default)]
pub(super) struct BrowserCoverage {
    pub checked: usize,
    pub partial: bool,
    pub skipped: crate::cleanup_fs::Skipped,
}

pub(super) fn browser_caches(
    bases: &[PathBuf],
    mut check: impl FnMut() -> bool,
) -> (Vec<PathBuf>, BrowserCoverage) {
    let mut dirs = Vec::new();
    let mut coverage = BrowserCoverage {
        partial: bases.is_empty(),
        ..Default::default()
    };
    for base in bases {
        if !check() {
            coverage.partial = true;
            break;
        }
        let _base = match crate::cleanup_fs::pin_directories(base, true) {
            Ok(pinned) => pinned,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                coverage.checked += 1;
                continue;
            }
            Err(error) => {
                coverage.partial = true;
                coverage.skipped.record(error);
                continue;
            }
        };
        let entries = match std::fs::read_dir(base) {
            Ok(entries) => entries,
            Err(error) => {
                coverage.partial = true;
                coverage.skipped.record(error);
                continue;
            }
        };
        coverage.checked += 1;
        for (index, entry) in entries.enumerate() {
            if index >= 256 || !check() {
                coverage.partial = true;
                break;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    coverage.partial = true;
                    coverage.skipped.record(error);
                    continue;
                }
            };
            let profile = entry.file_name().to_string_lossy().to_lowercase();
            if profile != "default" && !profile.starts_with("profile ") {
                continue;
            }
            let path = entry.path();
            let _profile = match crate::cleanup_fs::pin_directories(&path, true) {
                Ok(pinned) => pinned,
                Err(error) => {
                    if error.kind() != std::io::ErrorKind::InvalidData {
                        coverage.partial = true;
                    }
                    coverage.skipped.record(error);
                    continue;
                }
            };
            for leaf in ["Cache", "Code Cache", "GPUCache"] {
                dirs.push(path.join(leaf));
            }
        }
    }
    (dirs, coverage)
}

fn is_cache_only_dir(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(|name| {
            let low = name.to_lowercase();
            low == "cache" || low == "code cache" || low == "gpucache"
        })
        .unwrap_or(false)
}

fn is_protected_browser_entry(path: &Path) -> bool {
    path.components().any(|component| {
        let std::path::Component::Normal(name) = component else {
            return false;
        };
        matches!(
            name.to_string_lossy().to_lowercase().as_str(),
            "cookies"
                | "cookies-journal"
                | "history"
                | "history-journal"
                | "login data"
                | "login data-journal"
                | "web data"
                | "web data-journal"
                | "bookmarks"
                | "bookmarks.bak"
                | "preferences"
                | "secure preferences"
                | "sessions"
                | "indexeddb"
                | "local storage"
                | "session storage"
                | "extension cookies"
        )
    })
}

// Проверка, подлежит ли конкретный файл учёту и удалению в рамках категории
fn eligible_name(category_id: &str, file_path: &Path) -> bool {
    let Some(file_name_os) = file_path.file_name() else {
        return false;
    };
    let file_name = file_name_os.to_string_lossy().to_lowercase();

    match category_id {
        "thumbnails" => file_name.starts_with("thumbcache_") && file_name.ends_with(".db"),
        "installer_logs" => installer_log(&file_name),
        "user_temp" | "system_temp" => {
            let extension = file_path
                .extension()
                .and_then(|x| x.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            (!installer_log(&file_name) || category_id != "user_temp")
                && matches!(extension.as_str(), "tmp" | "temp" | "etl" | "log")
        }
        "aurora_reports" => {
            file_name.starts_with("aurora-")
                && [".csv", ".json", ".html"]
                    .iter()
                    .any(|ext| file_name.ends_with(ext))
        }
        _ => true,
    }
}

#[derive(Clone, Copy, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Mode {
    Delete,
    Preview,
    Windows,
}

fn installer_log(name: &str) -> bool {
    name.starts_with("msi") && name.ends_with(".log")
}

impl Spec {
    pub fn mode(&self) -> Mode {
        match self.id {
            "windows_update" | "recycle_bin" => Mode::Windows,
            "user_temp" | "system_temp" | "thumbnails" | "shader_cache" | "crash_dumps"
            | "system_crash_dumps" | "browser_cache" | "discord_cache" => Mode::Delete,
            _ => Mode::Preview,
        }
    }
    pub fn age(&self) -> Duration {
        let days = match self.id {
            "user_temp" | "system_temp" => 1,
            "crash_dumps" | "system_crash_dumps" => 7,
            "installer_logs" => 14,
            "aurora_reports" => 30,
            _ => 0,
        };
        Duration::from_secs(days * 86400)
    }
    pub fn recursive(&self) -> bool {
        !matches!(self.id, "thumbnails" | "installer_logs" | "aurora_reports")
    }
    pub fn kind(&self) -> &'static str {
        match self.id {
            "recycle_bin" => "Пользовательские данные",
            "windows_update" => "Системное обслуживание",
            "crash_dumps" | "system_crash_dumps" | "installer_logs" => "Диагностика",
            "aurora_reports" => "Отчёты AURORA",
            "user_temp" | "system_temp" => "Временные данные",
            _ => "Воспроизводимый кеш",
        }
    }
    pub fn effect(&self) -> &'static str {
        match self.id {
            "recycle_bin" => "Правила удаления и возможность восстановления показывает Windows.",
            "windows_update" => {
                "Windows определяет, какие компоненты и пакеты доступны для очистки."
            }
            "crash_dumps" | "system_crash_dumps" | "installer_logs" => {
                "Материалы могут понадобиться при расследовании сбоев."
            }
            "aurora_reports" => "Старые отчёты могут понадобиться для сравнения или расследования.",
            "shader_cache" => {
                "Первый запуск игры или приложения может занять больше времени из-за пересборки шейдеров."
            }
            "thumbnails" => "Проводник пересоздаст миниатюры при открытии папок.",
            "browser_cache" | "discord_cache" => {
                "Кеш будет пополняться повторно при работе приложения."
            }
            _ => "Открытые или изменившиеся файлы пропускаются. Удаление необратимо.",
        }
    }
    pub fn accepts(&self, root: &Path, path: &Path, directory: bool) -> bool {
        let cache = matches!(self.id, "browser_cache" | "discord_cache");
        path.starts_with(root)
            && (!cache || (is_cache_only_dir(root) && !is_protected_browser_entry(path)))
            && (directory || eligible_name(self.id, path))
    }
}

#[test]
fn only_top_level_installer_logs_are_in_the_dedicated_category() {
    let roots = specs();
    let installer = roots.iter().find(|s| s.id == "installer_logs").unwrap();
    let temp = roots.iter().find(|s| s.id == "user_temp").unwrap();
    let root = Path::new(r"C:\Test\Temp");
    let file = root.join("MSI823.LOG");
    assert!(installer.accepts(root, &file, false));
    assert!(!temp.accepts(root, &file, false));
    assert!(!installer.recursive());
    assert!(installer.mode() == Mode::Preview);
    assert!(
        roots
            .iter()
            .find(|s| s.id == "windows_update")
            .unwrap()
            .mode()
            == Mode::Windows
    );
}

#[test]
fn reports_need_a_known_format_and_cache_rules_exclude_user_data() {
    let roots = specs();
    let reports = roots.iter().find(|s| s.id == "aurora_reports").unwrap();
    let cache = roots.iter().find(|s| s.id == "browser_cache").unwrap();
    let root = Path::new(r"C:\Test\reports");
    assert!(reports.accepts(root, &root.join("Aurora-1.HTML"), false));
    assert!(!reports.accepts(root, &root.join("user-record.json"), false));
    assert!(!reports.accepts(root, &root.join("aurora-content.zip"), false));
    assert_eq!(reports.age(), Duration::from_secs(30 * 86400));
    assert!(!reports.recursive());
    assert!(reports.mode() == Mode::Preview);

    let root = Path::new(r"C:\Test\Cache");
    assert!(cache.accepts(root, &root.join(r"Cache_Data\f_000001"), false));
    assert!(!cache.accepts(root, &root.join("Cookies"), false));
    assert!(!cache.accepts(root, &root.join(r"Sessions\Tabs"), false));
    assert!(!cache.accepts(root, Path::new(r"C:\Test\outside\f_000002"), false));
}

#[test]
fn browser_discovery_distinguishes_empty_excluded_capped_and_cancelled() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("Browser");
    std::fs::create_dir(&base).unwrap();
    let empty = browser_caches(std::slice::from_ref(&base), || true);
    assert!(empty.0.is_empty());
    assert!(!empty.1.partial);
    let cancelled = browser_caches(std::slice::from_ref(&base), || false);
    assert!(cancelled.1.partial);
    assert_eq!(cancelled.1.checked, 0);
    std::fs::write(base.join("Default"), b"not a directory").unwrap();
    let excluded = browser_caches(std::slice::from_ref(&base), || true);
    assert_eq!(excluded.1.skipped.protected, 1);
    for index in 0..256 {
        std::fs::create_dir(base.join(format!("Profile {index}"))).unwrap();
    }
    assert!(browser_caches(&[base], || true).1.partial);
}
