pub(crate) mod contracts;
mod history;
pub(crate) use history::atomic_file;
pub(crate) mod operations;
pub(crate) mod reports;
mod rollback;

use contracts::*;
use history::{Filter, Page};
use operations::{Core, Done, Failure, Ticket, validate_id};
use std::{path::PathBuf, sync::Arc};
use tauri::{AppHandle, Emitter, State};

pub(crate) struct CoreState(pub Arc<Core>);

const CHANGED: &str = "aurora-core:changed";

fn notify(app: &AppHandle) {
    let _ = app.emit(CHANGED, ());
}

fn notify_history(app: &AppHandle) {
    let _ = app.emit("aurora-core:history", ());
}

fn worker_error() -> Error {
    Error::new(
        "worker_join",
        Category::InternalError,
        "operations",
        "Фоновый поток операции завершился с ошибкой.",
    )
}

pub(crate) async fn background<T: Send + 'static>(
    action: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tauri::async_runtime::spawn_blocking(action)
        .await
        .map_err(|_| worker_error())?
}

pub(crate) async fn run<T: Send + 'static>(
    app: AppHandle,
    core: Arc<Core>,
    kind: Kind,
    cancellable: bool,
    action: impl FnOnce(&Ticket) -> Result<Done<T>, Failure> + Send + 'static,
) -> Result<T, Failure> {
    let operation_app = app.clone();
    let event = Arc::new(move || notify(&operation_app));
    let result =
        tauri::async_runtime::spawn_blocking(move || core.run(kind, cancellable, event, action))
            .await
            .map_err(|_| worker_error())?;
    notify_history(&app);
    result
}

#[tauri::command]
pub(crate) fn core_operations(state: State<'_, CoreState>) -> Result<Vec<Operation>, Error> {
    state.0.list()
}

#[tauri::command]
pub(crate) fn core_cancel_operation(
    app: AppHandle,
    state: State<'_, CoreState>,
    id: String,
) -> Result<(), Error> {
    state.0.cancel(&id, &|| notify(&app))
}

#[tauri::command]
pub(crate) async fn core_history(
    state: State<'_, CoreState>,
    filter: Filter,
) -> Result<Page, Error> {
    let core = state.0.clone();
    background(move || core.history()?.page(filter)).await
}

#[tauri::command]
pub(crate) async fn core_history_clear(
    app: AppHandle,
    state: State<'_, CoreState>,
    confirmed: bool,
) -> Result<(), Error> {
    if !confirmed {
        return Err(Error::invalid("history", "Подтвердите очистку истории."));
    }
    let core = state.0.clone();
    background(move || core.history()?.clear()).await?;
    notify_history(&app);
    Ok(())
}

#[tauri::command]
pub(crate) async fn core_history_preferences(
    app: AppHandle,
    state: State<'_, CoreState>,
    retention_days: u32,
    auto: Option<AutoExport>,
    only: Option<String>,
) -> Result<(), Error> {
    let core = state.0.clone();
    background(move || {
        let history = core.history()?;
        if only.as_deref() == Some("retention") {
            return history.update_preferences(Some(retention_days), None);
        }
        let auto = auto
            .map(|mut config| {
                config.validate()?;
                let directory = reports::local_directory(&config.directory)?;
                config.directory_identity =
                    Some(directory.identity().map_err(|e| Error::io("reports", &e))?);
                config.directory = directory.path().to_path_buf();
                Ok::<_, Error>(config)
            })
            .transpose()?;
        match only.as_deref() {
            Some("auto_export") => history.update_preferences(None, Some(auto)),
            None => history.preferences(retention_days, auto),
            _ => Err(Error::invalid("history", "Неизвестная группа настроек.")),
        }
    })
    .await?;
    notify_history(&app);
    Ok(())
}

#[tauri::command]
pub(crate) async fn core_export(
    state: State<'_, CoreState>,
    ids: Vec<String>,
    directory: PathBuf,
    format: ReportFormat,
    replace: bool,
) -> Result<PathBuf, Error> {
    if ids.is_empty() || ids.len() > 50 {
        return Err(Error::invalid("reports", "Выберите от 1 до 50 записей."));
    }
    let core = state.0.clone();
    background(move || {
        let history = core.history()?;
        let mut seen = std::collections::HashSet::with_capacity(ids.len());
        let mut operations = Vec::with_capacity(ids.len());
        for id in ids {
            validate_id(&id)?;
            if seen.insert(id.clone()) {
                operations.push(history.get(&id)?.operation);
            }
        }
        reports::export(&directory, &operations, format, replace)
    })
    .await
}

#[tauri::command]
pub(crate) async fn core_change_polling_rate(
    app: AppHandle,
    state: State<'_, CoreState>,
    expected: u64,
    next: u64,
) -> Result<u64, Error> {
    if expected == next
        || ![1000, 2000, 5000].contains(&expected)
        || ![1000, 2000, 5000].contains(&next)
    {
        return Err(Error::invalid(
            "settings",
            "Укажите два разных допустимых интервала.",
        ));
    }
    run(
        app,
        state.0.clone(),
        Kind::PollingChange,
        false,
        move |ticket| {
            ticket.freeze("Сохранение настроек")?;
            crate::settings::core_replace_polling_rate(expected, next, || {
                ticket.backup(Undo::PollingRate {
                    before: expected,
                    after: next,
                })
            })?;
            Ok(Done::new(
                next,
                Outcome::counts("Интервал опроса обновлён.", 1, 0, None),
            ))
        },
    )
    .await
    .map_err(|failure| failure.error)
}

#[tauri::command]
pub(crate) async fn core_rollback_preview(
    state: State<'_, CoreState>,
    id: String,
) -> Result<rollback::Preview, Error> {
    validate_id(&id)?;
    let core = state.0.clone();
    background(move || rollback::preview(core.history()?, &id)).await
}

#[tauri::command]
pub(crate) async fn core_rollback_apply(
    app: AppHandle,
    state: State<'_, CoreState>,
    id: String,
    expected: u64,
    confirmed: bool,
) -> Result<u64, Error> {
    validate_id(&id)?;
    if !confirmed {
        return Err(Error::invalid(
            "rollback",
            "Подтвердите предварительный просмотр восстановления.",
        ));
    }
    let core = state.0.clone();
    run(
        app,
        state.0.clone(),
        Kind::PollingRollback,
        false,
        move |ticket| {
            ticket.freeze("Восстановление настроек")?;
            let value = rollback::restore(core.history()?, &id, expected)?;
            Ok(Done::new(
                value,
                Outcome::counts("Исходный интервал восстановлен.", 1, 0, None),
            ))
        },
    )
    .await
    .map_err(|failure| failure.error)
}

#[cfg(test)]
mod tests;
