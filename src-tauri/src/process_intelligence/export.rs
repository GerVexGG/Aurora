use super::{ProcessIntelligence, Window, history::Identity};
use crate::{
    AppState,
    aurora_core::{
        self, CoreState,
        contracts::{Error, Kind, Outcome, ReportFormat},
        operations::Done,
    },
};
use std::{path::PathBuf, sync::Arc};
use tauri::{AppHandle, State};

const COLUMNS: &[&str] = &[
    "Unix ms",
    "PID",
    "Creation FILETIME",
    "Process",
    "Working set (bytes)",
    "Private Bytes / Commit Size",
    "Execution time (100 ns)",
    "CPU (%)",
    "Process read (B/s)",
    "Process write (B/s)",
    "Process read total (bytes)",
    "Process write total (bytes)",
    "Process I/O counter status",
    "Threads",
    "Handles",
    "Confirmed exit (Unix ms)",
];

#[tauri::command]
pub(crate) async fn process_measurements_export(
    app: AppHandle,
    core: State<'_, CoreState>,
    state: State<'_, AppState>,
    window: Window,
    target: Option<Identity>,
    directory: PathBuf,
    format: ReportFormat,
) -> Result<PathBuf, Error> {
    if target.is_none() && window.recording_id.is_none() {
        return Err(Error::invalid(
            super::SOURCE,
            "Для экспорта выберите процесс или сохранённую запись.",
        ));
    }
    let pi: Arc<ProcessIntelligence> = Arc::clone(&state.process_intelligence);
    aurora_core::run(
        app,
        core.0.clone(),
        Kind::ProcessExport,
        true,
        move |ticket| {
            let extract = |frames: &[&super::Frame]| {
                let frame_limit = target.is_some();
                frames
                    .iter()
                    .map(|f| {
                        let mut out = f.header();
                        out.rows.extend(
                            f.rows
                                .iter()
                                .filter(|row| target.is_none_or(|id| id == row.id))
                                .cloned(),
                        );
                        if frame_limit {
                            out.expected = 1;
                            out.unavailable = usize::from(out.rows.is_empty());
                            out.omitted = 0;
                        }
                        out
                    })
                    .collect::<Vec<_>>()
            };
            let frames = pi.with_frames(&window, extract)?;
            if frames.is_empty() {
                return Err(Error::invalid(
                    super::SOURCE,
                    "На выбранном интервале пока нет снимков.",
                )
                .into());
            }
            let count = frames.iter().map(|f| f.rows.len()).sum::<usize>();
            let path = aurora_core::reports::export_stream(
                &directory,
                "process-measurements",
                "Измерения процессов AURORA",
                ticket,
                format,
                COLUMNS,
                |writer, render| {
                    let mut previous: Option<&super::Frame> = None;
                    for frame in &frames {
                        if ticket.cancelled() {
                            return Err(Error::cancelled(super::SOURCE));
                        }
                        if matches!(format, ReportFormat::Json) {
                            if previous.is_some() {
                                writer
                                    .write_all(b",")
                                    .map_err(|e| Error::io(super::SOURCE, &e))?;
                            }
                            serde_json::to_writer(&mut *writer, frame)
                                .map_err(|e| Error::io(super::SOURCE, &e.into()))?;
                            writer
                                .write_all(b"\n")
                                .map_err(|e| Error::io(super::SOURCE, &e))?;
                        } else {
                            let map = previous.map(|p| {
                                p.rows
                                    .iter()
                                    .map(|row| (row.id, row))
                                    .collect::<std::collections::HashMap<_, _>>()
                            });
                            if frame.rows.is_empty() {
                                let mut values = vec![String::new(); COLUMNS.len()];
                                values[0] = frame.at.to_string();
                                if let Some(target) = target {
                                    values[1] = target.pid.to_string();
                                    values[2] = target.creation_filetime.to_string();
                                }
                                values[12] = "missing".into();
                                render(writer, &values)?;
                            }
                            for row in &frame.rows {
                                let interval = super::background_load::Interval::new(
                                    frame,
                                    row,
                                    previous
                                        .zip(map.as_ref().and_then(|m| m.get(&row.id).copied())),
                                );
                                let measured = interval.values;
                                let values = &row.values;
                                let status = match row.io_status {
                                    crate::process_io::Status::Ready => "ready",
                                    crate::process_io::Status::Pending => "pending",
                                    crate::process_io::Status::Unavailable => "unavailable",
                                    crate::process_io::Status::Error => "error",
                                };
                                let integer =
                                    |n: Option<u64>| n.map(|v| v.to_string()).unwrap_or_default();
                                let decimal = |n: Option<f64>| {
                                    n.map(|v| format!("{v:.4}")).unwrap_or_default()
                                };
                                render(
                                    writer,
                                    &[
                                        frame.at.to_string(),
                                        row.id.pid.to_string(),
                                        row.id.creation_filetime.to_string(),
                                        row.name.clone(),
                                        integer(values.working_set),
                                        integer(values.private_bytes),
                                        integer(values.execution_ticks),
                                        decimal(measured.cpu),
                                        decimal(measured.read_rate),
                                        decimal(measured.write_rate),
                                        integer(values.read_total),
                                        integer(values.write_total),
                                        status.into(),
                                        integer(values.threads.map(u64::from)),
                                        integer(values.handles.map(u64::from)),
                                        integer(values.exit_at),
                                    ],
                                )?;
                            }
                        }
                        previous = Some(frame);
                    }
                    Ok(())
                },
            )?;
            Ok(Done::new(
                path,
                Outcome::counts("Измерения экспортированы.", count as u64, 0, None),
            ))
        },
    )
    .await
    .map_err(|e| e.error)
}
