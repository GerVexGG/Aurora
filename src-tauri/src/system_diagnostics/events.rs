use super::{contracts::Availability, providers};
use crate::aurora_core::{contracts::Error, operations::Ticket};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const SCRIPT: &str = include_str!("events.ps1");

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Group {
    pub provider: String,
    pub id: u64,
    pub level: u64,
    pub first: String,
    pub last: String,
    pub count: usize,
    pub meaning: String,
}

fn meaning(provider: &str, id: u64) -> Option<&'static str> {
    Some(match (provider, id) {
        ("Microsoft-Windows-WHEA-Logger", 1 | 17..=20 | 46 | 47) => {
            "Windows зарегистрировала аппаратное событие WHEA. Требуется контекст устройства."
        }
        ("disk", 7 | 11 | 51 | 153 | 157) => {
            "Событие дискового стека. Проверьте Storage Health и контекст устройства."
        }
        ("stornvme" | "storahci" | "storport" | "Microsoft-Windows-StorPort", 129 | 153) => {
            "Событие контроллера хранения. Возможны таймаут устройства или проблема соединения."
        }
        ("Service Control Manager", 7000..=7003 | 7009 | 7011 | 7022..=7024 | 7031 | 7034) => {
            "SCM зарегистрировал сбой службы или её зависимости. Подробности доступны в Services Manager."
        }
        ("Application Error", 1000) | ("Windows Error Reporting", 1001) => {
            "Windows зарегистрировала событие приложения. По коду без контекста причина не определяется."
        }
        ("Microsoft-Windows-CodeIntegrity", 3033 | 3034 | 3076 | 3077) => {
            "Событие целостности кода. Учитывайте режим политики и сведения о конкретном файле."
        }
        ("Microsoft-Windows-Kernel-Power", 41) => {
            "Предыдущая сессия завершилась некорректно. Причина по одному событию не определяется."
        }
        _ => return None,
    })
}

fn group(rows: impl Iterator<Item = serde_json::Value>) -> Vec<Group> {
    let mut groups = BTreeMap::new();
    for row in rows {
        let Some(provider) = row["ProviderName"].as_str() else {
            continue;
        };
        let Some(id) = providers::uint(&row, "Id") else {
            continue;
        };
        let Some(meaning) = meaning(provider, id) else {
            continue;
        };
        let Some(level) = providers::uint(&row, "Level").filter(|v| *v <= 5) else {
            continue;
        };
        let Some(time) = row["Time"].as_str().filter(|v| {
            v.len() <= 30
                && v.bytes()
                    .all(|b| b.is_ascii_digit() || b"-T:Z.".contains(&b))
        }) else {
            continue;
        };
        let entry = groups
            .entry((provider.to_owned(), id, level))
            .or_insert_with(|| Group {
                provider: provider.into(),
                id,
                level,
                first: time.into(),
                last: time.into(),
                count: 0,
                meaning: meaning.into(),
            });
        entry.count += 1;
        if time < entry.first.as_str() {
            entry.first = time.into();
        }
        if time > entry.last.as_str() {
            entry.last = time.into();
        }
    }
    let mut result: Vec<_> = groups.into_values().collect();
    result.sort_by(|a, b| b.last.cmp(&a.last).then_with(|| a.id.cmp(&b.id)));
    result
}

pub(super) fn collect(ticket: &Ticket) -> Result<(Vec<Group>, usize, usize), Error> {
    let output = providers::powershell(SCRIPT, ticket, 10, None)?;
    let keys = [
        "system_hardware",
        "system_scm",
        "application",
        "code_integrity",
    ];
    let missing = keys
        .iter()
        .filter(|key| output.status(key) != Availability::Available)
        .count();
    let capped = keys
        .iter()
        .filter(|key| output.rows(key).len() >= 161)
        .count();
    let groups = group(
        keys.iter()
            .flat_map(|key| output.rows(key).iter().take(160).cloned()),
    );
    Ok((groups, missing, capped))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn groups_by_provider_id_and_level_without_using_payload() {
        let row = |name, time| serde_json::json!({"ProviderName":name,"Level":2,"Id":41,"Time":time,"Message":"SECRET"});
        let rows = [
            row("Microsoft-Windows-Kernel-Power", "2026-12-02T00:00:00Z"),
            row("Microsoft-Windows-Kernel-Power", "2026-12-01T00:00:00Z"),
            row("Other", "2026-12-01T00:00:00Z"),
        ];
        let result = group(rows.into_iter());
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].count, 2);
        assert!(result[0].first < result[0].last);
        assert!(!serde_json::to_string(&result).unwrap().contains("SECRET"));
    }
}
