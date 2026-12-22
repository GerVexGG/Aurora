use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Failure {
    pub stage: &'static str,
    pub reason: &'static str,
    pub code: Option<u32>,
    pub permanent: bool,
    pub driver_blocked: bool,
}

impl Failure {
    pub fn new(stage: &'static str, reason: &'static str) -> Self {
        Self {
            stage,
            reason,
            code: None,
            permanent: false,
            driver_blocked: false,
        }
    }

    pub fn from_code(stage: &'static str, code: Option<i32>, ready: bool) -> Self {
        let code = code.map(|code| code as u32);
        let (reason, permanent, driver_blocked) = match code {
            Some(0x80008096) => (
                "Не найден совместимый рантайм .NET 10 x64. Пересоберите или восстановите комплект hwmon",
                true,
                false,
            ),
            Some(0x80008082..=0x80008085) => (
                "Компоненты поставляемого рантайма .NET недоступны или повреждены",
                true,
                false,
            ),
            Some(225 | 226) if stage == "spawn" => (
                "Windows сообщила о блокировке файла средством защиты",
                true,
                false,
            ),
            Some(577 | 1275 | 0xC0000428) => {
                ("Windows отклонила загрузку драйвера или образа", true, true)
            }
            Some(75) if stage != "spawn" => (
                "Служба датчиков уже занята другим экземпляром AURORA в этой сессии",
                false,
                false,
            ),
            _ if stage == "spawn" => ("Не удалось запустить службу датчиков", false, false),
            _ if ready => ("Служба датчиков неожиданно завершилась", false, false),
            _ => (
                "Служба датчиков завершилась до первого корректного снимка",
                false,
                false,
            ),
        };
        Self {
            stage,
            reason,
            code,
            permanent,
            driver_blocked,
        }
    }

    pub fn message(self) -> String {
        match self.code {
            Some(code) => format!("{} (0x{code:08X})", self.reason),
            None => self.reason.to_string(),
        }
    }
}

/// Accept only fixed stage names and a hex HResult from the managed sidecar.
/// Loader errors may include local paths. Never persist raw process output.
pub(crate) fn managed_diagnostic(line: &str) -> Option<(&'static str, u32)> {
    let (stage, code) = line.strip_prefix("hwmon:")?.split_once(':')?;
    let stage = match stage {
        "open" => "managed_open",
        "cpu" => "sensor_cpu",
        "gpu" => "sensor_gpu",
        "motherboard" => "sensor_motherboard",
        "memory" => "sensor_memory",
        "storage" => "sensor_storage",
        "controller" => "sensor_controller",
        "sample" => "managed_sample",
        "close" => "managed_close",
        _ => return None,
    };
    (code.len() == 8).then_some(())?;
    Some((stage, u32::from_str_radix(code, 16).ok()?))
}

pub(crate) fn record(
    stage: &'static str,
    state: &str,
    generation: u64,
    attempt: u32,
    code: Option<u32>,
) {
    let Some(root) = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty()) else {
        return;
    };
    let folder = PathBuf::from(root).join("AURORA");
    let path = folder.join("hwmon.log");
    if fs::create_dir_all(&folder).is_err() {
        return;
    }
    if path.metadata().is_ok_and(|meta| meta.len() >= 128 * 1024) {
        let _ = fs::rename(&path, folder.join("hwmon.log.1"));
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let code = code
            .map(|code| format!("0x{code:08X}"))
            .unwrap_or_else(|| "-".to_string());
        let _ = writeln!(
            file,
            "{time} stage={stage} state={state} generation={generation} attempt={attempt} code={code}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framework_and_fatal_driver_failures_are_distinct() {
        let runtime = Failure::from_code("startup_exit", Some(0x80008096u32 as i32), false);
        assert!(runtime.permanent && !runtime.driver_blocked);
        let driver = Failure::from_code("startup_exit", Some(1275), false);
        assert!(driver.permanent && driver.driver_blocked);
        assert!(!Failure::from_code("startup_exit", Some(75), false).permanent);
        assert!(!Failure::from_code("heartbeat_exit", Some(1), true).permanent);
    }

    #[test]
    fn accepts_only_whitelisted_stage_and_numeric_error() {
        assert_eq!(
            managed_diagnostic("hwmon:cpu:80070005"),
            Some(("sensor_cpu", 0x80070005))
        );
        assert_eq!(managed_diagnostic("hwmon:cpu:C:\\Users"), None);
        assert_eq!(managed_diagnostic("raw exception: private path"), None);
        assert_eq!(managed_diagnostic("hwmon:private:80070005"), None);
    }
}
