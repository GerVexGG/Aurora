use super::{contracts::*, history::History};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub(crate) struct Preview {
    pub state: RollbackState,
    pub current: Option<u64>,
    pub restore: Option<u64>,
}

pub(crate) fn compare(state: RollbackState, current: u64, expected: u64) -> RollbackState {
    if state == RollbackState::Available && current != expected {
        RollbackState::Conflict
    } else {
        state
    }
}

pub(crate) fn preview(history: &History, id: &str) -> Result<Preview, Error> {
    let record = history.get(id)?;
    let Some(Undo::PollingRate { before, after }) = record.undo else {
        return Ok(Preview {
            state: RollbackState::Unavailable,
            current: None,
            restore: None,
        });
    };
    let current = crate::settings::core_polling_rate().map_err(|_| unreadable())?;
    Ok(Preview {
        state: compare(record.operation.rollback, current, after),
        current: Some(current),
        restore: Some(before),
    })
}

fn unreadable() -> Error {
    Error::new(
        "settings_unreadable",
        Category::DependencyUnavailable,
        "rollback",
        "Не удалось прочитать актуальные настройки.",
    )
}
fn conflict() -> Error {
    Error::new(
        "rollback_conflict",
        Category::Conflict,
        "rollback",
        "Настройки изменились после создания снимка. Восстановление остановлено.",
    )
}

pub(crate) fn restore(history: &History, id: &str, expected: u64) -> Result<u64, Error> {
    let record = history.get(id)?;
    let Some(Undo::PollingRate { before, after }) = record.undo else {
        return Err(Error::new(
            "rollback_unavailable",
            Category::Unsupported,
            "rollback",
            "У операции нет поддерживаемого восстановления.",
        ));
    };
    if record.operation.rollback != RollbackState::Available
        || !record.operation.status.terminal()
        || expected != after
    {
        return Err(conflict());
    }
    let result = crate::settings::core_replace_polling_rate(after, before, || {
        history.rollback_state(id, RollbackState::InProgress)
    });
    match result {
        Ok(()) => {
            history
                .rollback_state(id, RollbackState::Restored)
                .map_err(|_| {
                    Error::new(
                        "rollback_journal_failed",
                        Category::PartialFailure,
                        "rollback",
                        "Настройка восстановлена, но запись истории не обновилась.",
                    )
                })?;
            Ok(before)
        }
        Err(error) => {
            let state = if error.category == Category::Conflict {
                RollbackState::Conflict
            } else {
                RollbackState::Failed
            };
            let _ = history.rollback_state(id, state);
            Err(error)
        }
    }
}

#[test]
fn external_change_stops_rollback() {
    assert_eq!(
        compare(RollbackState::Available, 5000, 2000),
        RollbackState::Conflict
    );
    assert_eq!(
        compare(RollbackState::Available, 2000, 2000),
        RollbackState::Available
    );
    assert_eq!(
        compare(RollbackState::Restored, 1000, 2000),
        RollbackState::Restored
    );
}
