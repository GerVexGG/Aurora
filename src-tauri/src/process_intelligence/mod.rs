mod background_load;
mod diagnostics;
mod history;
mod recording;
mod sampler;

mod statistics;

pub(crate) use history::Identity;
use history::SystemSample;
use history::{Frame, History, LIVE_MS};
use recording::{Active, Library, LibraryPage, Metadata, Progress, Scope};

use crate::aurora_core::{
    self, CoreState,
    contracts::{Category, Error, Kind, Outcome},
    operations::Done,
};
use crate::{AppState, ProcessItem, ProcessReading};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, State};

const SOURCE: &str = "process_intelligence";
const REUSE: Duration = Duration::from_millis(1_200);

fn fail(code: &str, category: Category, message: &str) -> Error {
    Error::new(code, category, SOURCE, message)
}

fn busy() -> Error {
    fail(
        "process_history_busy",
        Category::InternalError,
        "Состояние наблюдения недоступно.",
    )
}

#[derive(Default)]
struct Session {
    live: History,
    active: Option<Active>,
    priority: Option<Identity>,
}

#[derive(Default)]
struct Sampling {
    latest: Option<(Instant, Arc<Vec<ProcessItem>>, Arc<Frame>)>,
    system_cpu: Option<(u64, u64)>,
}

pub(crate) struct DiagnosticCoverage {
    pub at: u64,
    pub duration_ms: u64,
    pub rows: usize,
    pub unidentified: usize,
    pub unsampled: usize,
    pub missing_frames: usize,
    pub unavailable_fields: usize,
    pub exits: usize,
    pub findings: Vec<(
        &'static str,
        &'static str,
        f64,
        &'static str,
        &'static str,
        &'static str,
    )>,
}

impl ProcessIntelligence {
    pub(crate) fn diagnostic_recording() -> Result<Option<DiagnosticCoverage>, Error> {
        let library = Self::library()?;
        let Some(latest) = library
            .list()?
            .records
            .into_iter()
            .max_by_key(|meta| meta.started_at)
        else {
            return Ok(None);
        };
        let frames = library.read(&latest.id)?;
        let refs: Vec<_> = frames.iter().collect();
        let data = background_load::analyze(&refs);
        let mut findings = std::collections::BTreeMap::new();
        for item in &data {
            for row in &item.diagnostics {
                findings.entry(row.kind).or_insert((
                    row.kind,
                    row.description,
                    row.evidence,
                    row.unit,
                    row.limits,
                    row.recommendation,
                ));
            }
        }
        let missing_frames = frames
            .windows(2)
            .map(|pair| {
                let gap = pair[1].mono_ms.saturating_sub(pair[0].mono_ms);
                recording::estimated_missing_frames(gap)
            })
            .sum::<usize>()
            .saturating_add(latest.dropped_frames);
        let rows = frames.iter().flat_map(|f| &f.rows);
        let unavailable_fields = rows
            .clone()
            .map(|r| {
                [
                    r.values.execution_ticks.is_none(),
                    r.values.private_bytes.is_none(),
                    r.values.read_total.is_none() || r.values.write_total.is_none(),
                    r.values.threads.is_none(),
                    r.values.handles.is_none(),
                ]
                .into_iter()
                .filter(|missing| *missing)
                .count()
            })
            .sum();
        Ok(Some(DiagnosticCoverage {
            at: frames.last().map_or(latest.started_at, |frame| frame.at),
            duration_ms: latest.duration_ms,
            rows: rows.count(),
            unidentified: frames.iter().map(|f| f.unverified_pids.len()).sum(),
            unsampled: frames
                .iter()
                .map(|f| f.unavailable.saturating_sub(f.unverified_pids.len()) + f.omitted)
                .sum(),
            missing_frames,
            unavailable_fields,
            exits: data.iter().filter(|entry| entry.exit_at.is_some()).count(),
            findings: findings.into_values().collect(),
        }))
    }
}

#[derive(Default)]
pub(crate) struct ProcessIntelligence {
    clock: sampler::Clock,
    session: Mutex<Session>,
    sampling: Mutex<Sampling>,
    overview: Mutex<OverviewCache>,
}

impl ProcessIntelligence {
    pub(crate) fn refresh(
        &self,
        state: &AppState,
        keep_live: bool,
        force: bool,
    ) -> Result<Arc<Vec<ProcessItem>>, String> {
        let mut guard = self.sampling.lock().map_err(|_| busy().message)?;
        if let Some((at, list, frame)) = &guard.latest
            && !force
            && at.elapsed() < REUSE
        {
            if keep_live {
                self.session
                    .lock()
                    .map_err(|_| busy().message)?
                    .live
                    .push(Arc::clone(frame), true);
            }
            return Ok(Arc::clone(list));
        }
        let preferred = {
            let session = self.session.lock().map_err(|_| busy().message)?;
            let mut keys = session
                .active
                .as_ref()
                .and_then(|active| active.targets.clone())
                .unwrap_or_default();
            keys.extend(session.priority);
            keys
        };
        let snapshot = crate::sample_process_list(state)?;
        let instant = snapshot.instant;
        let frame = Arc::new(self.frame(state, &mut guard, &snapshot, &preferred));
        let mut session = self.session.lock().map_err(|_| busy().message)?;
        if let Some(active) = &mut session.active
            && instant >= active.origin
        {
            active.push(&frame);
        }
        if keep_live {
            session.live.push(Arc::clone(&frame), true);
        } else {
            session.live.prune(frame.mono_ms.saturating_sub(LIVE_MS));
        }
        let list = Arc::new(snapshot.list);
        guard.latest = Some((instant, Arc::clone(&list), frame));
        Ok(list)
    }

    fn frame(
        &self,
        state: &AppState,
        guard: &mut Sampling,
        snapshot: &ProcessReading,
        preferred: &HashSet<Identity>,
    ) -> Frame {
        let (mono_ms, at) = self.clock.stamp(snapshot.instant);
        let wall = aurora_core::contracts::now();
        let cpu = sampler::system_cpu_ticks(snapshot.logical_cpus).and_then(|(total, idle)| {
            let (last_total, last_idle) = guard.system_cpu.replace((total, idle))?;
            let elapsed = total.checked_sub(last_total)?;
            let inactive = idle.checked_sub(last_idle)?;
            (elapsed > 0 && elapsed >= inactive)
                .then(|| (elapsed - inactive) as f64 / elapsed as f64 * 100.0)
        });
        let (gpu, gpu_at) = state
            .hwmon_watchdog
            .lock()
            .ok()
            .and_then(|wd| {
                let (live, _) = crate::check_sidecar_child_live(&state.hw_sidecar_child, false);
                if !live || crate::compute_hwmon_staleness(&wd, live, Instant::now()).0 {
                    return None;
                }
                let sample = crate::hwmon_current_generation(&wd, &state.hw_telemetry)?;
                let age = wall.checked_sub(sample.timestamp_ms)?;
                if age > 4_500 || sample.telemetry_stale {
                    return None;
                }
                let load = sample
                    .gpus
                    .first()?
                    .load_percent
                    .filter(|n| n.is_finite() && (0.0..=100.0).contains(n))?;
                Some((Some(load), Some(at.saturating_sub(age))))
            })
            .unwrap_or_default();
        let (network_rx, network_tx, network_at) = state
            .net_monitor
            .try_lock()
            .ok()
            .and_then(|mut source| source.read_system_throughput().ok().flatten())
            .map(|(rx, tx)| (Some(rx), Some(tx), Some(at)))
            .unwrap_or_default();
        let system = SystemSample {
            cpu,
            ram_used: snapshot.ram_used,
            gpu,
            gpu_at,
            network_rx,
            network_tx,
            network_at,
        };
        sampler::frame(mono_ms, at, system, snapshot, preferred)
    }

    fn library() -> Result<Library, Error> {
        Library::open(crate::profile::file("process-recordings").map_err(|_| {
            fail(
                "recording_profile",
                Category::DependencyUnavailable,
                "Папка профиля AURORA недоступна.",
            )
        })?)
    }

    fn with_frames<T>(
        &self,
        query: &Window,
        action: impl FnOnce(&[&Frame]) -> T,
    ) -> Result<T, Error> {
        if query.seconds == 0 || query.seconds > 900 {
            return Err(Error::invalid(
                SOURCE,
                "Выберите интервал от 1 до 900 секунд.",
            ));
        }
        let selected = |frames: Vec<&Frame>, default_end: u64| {
            let end = query.end_at.unwrap_or(default_end);
            let start = end.saturating_sub(u64::from(query.seconds) * 1_000);
            action(
                &frames
                    .into_iter()
                    .filter(|frame| (start..=end).contains(&frame.at))
                    .collect::<Vec<_>>(),
            )
        };
        if let Some(id) = &query.recording_id {
            let frames = Self::library()?.read(id)?;
            return Ok(selected(
                frames.iter().collect(),
                frames.last().map_or(0, |f| f.at),
            ));
        }
        let (mono_ms, now) = self.clock.stamp(Instant::now());
        let snapshot = {
            let mut session = self.session.lock().map_err(|_| busy())?;
            session.live.prune(mono_ms.saturating_sub(LIVE_MS));
            session.live.frames.iter().cloned().collect::<Vec<_>>()
        };
        Ok(selected(snapshot.iter().map(Arc::as_ref).collect(), now))
    }
}

#[derive(Clone, Deserialize, Eq, PartialEq)]
pub(crate) struct Window {
    recording_id: Option<String>,
    seconds: u32,
    end_at: Option<u64>,
}

#[derive(Serialize)]
pub(crate) struct ProcessSeries {
    timeline: background_load::Series,
    process: Option<background_load::Entry>,
}

#[tauri::command]
pub(crate) async fn process_history(
    state: State<'_, AppState>,
    window: Window,
    target: Identity,
) -> Result<ProcessSeries, Error> {
    let pi = Arc::clone(&state.process_intelligence);
    aurora_core::background(move || {
        if window.recording_id.is_none() {
            pi.session.lock().map_err(|_| busy())?.priority = Some(target);
        }
        pi.with_frames(&window, |frames| {
            let timeline = background_load::series(frames, target);
            let process = background_load::single(frames, target);
            ProcessSeries { timeline, process }
        })
    })
    .await
}

#[derive(Serialize)]
pub(crate) struct Overview {
    frames: Vec<TimelinePoint>,
    rows: Vec<background_load::Entry>,
    total: usize,
    duration_ms: u64,
    missing: usize,
    omitted: usize,
    offset: usize,
}

#[derive(Clone, Copy, Serialize)]
struct TimelinePoint {
    at: u64,
    gap: bool,
    system: SystemSample,
    io: Option<f64>,
    io_contributors: usize,
    starts: usize,
    disappeared: usize,
    exited: usize,
    spike: bool,
}

#[derive(Deserialize)]
pub(crate) struct OverviewQuery {
    window: Window,
    sort: Option<String>,
    category: Option<String>,
    offset: usize,
    #[serde(default)]
    refresh: bool,
}

#[tauri::command]
pub(crate) async fn process_overview(
    app: AppHandle,
    state: State<'_, AppState>,
    query: OverviewQuery,
) -> Result<Overview, Error> {
    let pi = Arc::clone(&state.process_intelligence);
    aurora_core::background(move || {
        if query.refresh && query.window.recording_id.is_none() {
            pi.refresh(&app.state::<AppState>(), true, false)
                .map_err(|_| busy())?;
        }
        if let Some(id) = &query.window.recording_id {
            let library = ProcessIntelligence::library()?;
            let revision = library.revision(id)?;
            let mut cache = pi.overview.lock().map_err(|_| busy())?;
            let key = (query.window.clone(), revision);
            let data = cache.get_or_load(key, || {
                let data = pi.with_frames(&query.window, summarize_overview)?;
                if library.revision(id)? != revision {
                    return Err(fail(
                        "recording_changed",
                        Category::Conflict,
                        "Файл записи изменился во время чтения.",
                    ));
                }
                Ok(data)
            })?;
            return Ok(data.page(&query));
        }
        pi.with_frames(&query.window, |frames| {
            summarize_overview(frames).page(&query)
        })
    })
    .await
}

type OverviewKey = (Window, (u64, std::time::SystemTime, std::time::SystemTime));

#[derive(Default)]
struct OverviewCache {
    entry: Option<(OverviewKey, OverviewData)>,
}

impl OverviewCache {
    fn get_or_load(
        &mut self,
        key: OverviewKey,
        load: impl FnOnce() -> Result<OverviewData, Error>,
    ) -> Result<&mut OverviewData, Error> {
        if self.entry.as_ref().is_none_or(|(cached, _)| cached != &key) {
            self.entry = None;
            self.entry = Some((key, load()?));
        }
        Ok(&mut self.entry.as_mut().ok_or_else(busy)?.1)
    }
}

struct OverviewData {
    frames: Vec<TimelinePoint>,
    entries: Vec<background_load::Entry>,
    duration_ms: u64,
    missing: usize,
    omitted: usize,
    ranked: Option<(Option<String>, Option<String>, Vec<usize>)>,
}

fn summarize_overview(frames: &[&Frame]) -> OverviewData {
    let entries = background_load::analyze(frames);
    let duration_ms = background_load::duration(frames);
    let mut started = HashMap::<u64, usize>::new();
    let mut gone = HashMap::<u64, usize>::new();
    let mut exited = HashMap::<u64, usize>::new();
    let mark_at = |at| {
        frames
            .get(frames.partition_point(|frame| frame.at < at))
            .map(|frame| frame.at)
    };
    let first = frames.first().map_or(0, |f| f.at);
    for entry in &entries {
        if (first..=entry.first_seen).contains(&entry.created_at)
            && let Some(at) = mark_at(entry.created_at)
        {
            *started.entry(at).or_default() += 1;
        }
        if let Some(at) = entry.exit_at.filter(|&at| at >= first).and_then(mark_at) {
            *exited.entry(at).or_default() += 1;
        } else if let Some(at) = entry.missing_since {
            *gone.entry(at).or_default() += 1;
        }
    }
    let mut previous: Option<&Frame> = None;
    let points = frames
        .iter()
        .map(|&frame| {
            let gap = previous
                .is_some_and(|p| frame.mono_ms.saturating_sub(p.mono_ms) > history::MAX_GAP_MS);
            let (io, io_contributors) = background_load::timeline_io(frame, previous);
            previous = Some(frame);
            TimelinePoint {
                at: frame.at,
                gap,
                system: frame.system,
                io,
                io_contributors,
                starts: started.get(&frame.at).copied().unwrap_or(0),
                disappeared: gone.get(&frame.at).copied().unwrap_or(0),
                exited: exited.get(&frame.at).copied().unwrap_or(0),
                spike: frame.system.cpu.is_some_and(|n| n >= 85.0),
            }
        })
        .collect();
    OverviewData {
        frames: points,
        entries,
        duration_ms,
        missing: frames.iter().map(|f| f.unavailable).sum(),
        omitted: frames.iter().map(|f| f.omitted).sum(),
        ranked: None,
    }
}

impl OverviewData {
    fn page(&mut self, query: &OverviewQuery) -> Overview {
        let first = self.frames.first().map_or(0, |frame| frame.at);
        if self
            .ranked
            .as_ref()
            .is_none_or(|(sort, category, _)| sort != &query.sort || category != &query.category)
        {
            let mut ranked: Vec<_> = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| match query.category.as_deref() {
                    Some("sustained") => {
                        entry.diagnostics.iter().any(|f| f.kind == "sustained_cpu")
                    }
                    Some("spikes") => entry.diagnostics.iter().any(|f| f.kind == "cpu_spikes"),
                    Some("started") => {
                        entry.created_at >= first && entry.created_at <= entry.last_seen
                    }
                    Some("exited") => entry.exit_at.is_some() || entry.missing_since.is_some(),
                    _ => true,
                })
                .map(|(index, _)| index)
                .collect();
            let metric = |e: &background_load::Entry| {
                let n = e.totals;
                match query.sort.as_deref() {
                    Some("cpu_peak") => n.cpu_peak,
                    Some("cpu_seconds") => n.cpu_seconds,
                    Some("ram_average") => n.ram_average,
                    Some("ram_peak") => n.ram_peak.map(|v| v as f64),
                    Some("io_bytes") => n.io_bytes.map(|v| v as f64),
                    Some("io_average") => n.io_average,
                    Some("io_peak") => n.io_peak,
                    Some("active_ms") => Some(n.active_ms as f64),
                    Some("observations") => Some(n.observations as f64),
                    _ => n.cpu_average,
                }
            };
            ranked.sort_unstable_by(|&a, &b| {
                let (a, b) = (&self.entries[a], &self.entries[b]);
                sort_value(metric(b))
                    .total_cmp(&sort_value(metric(a)))
                    .then_with(|| a.id.cmp(&b.id))
            });
            self.ranked = Some((query.sort.clone(), query.category.clone(), ranked));
        }
        let ranked = self
            .ranked
            .as_ref()
            .map_or(&[][..], |(_, _, ranks)| ranks.as_slice());
        let last_page = ranked.len().saturating_sub(1) / 50 * 50;
        let offset = query.offset.min(last_page);
        Overview {
            frames: self.frames.clone(),
            total: ranked.len(),
            rows: ranked
                .iter()
                .skip(offset)
                .take(50)
                .map(|&index| self.entries[index].clone())
                .collect(),
            duration_ms: self.duration_ms,
            missing: self.missing,
            omitted: self.omitted,
            offset,
        }
    }
}

fn sort_value(value: Option<f64>) -> f64 {
    value.unwrap_or(-1.0)
}

#[derive(Deserialize)]
pub(crate) struct CompareSelection {
    window: Window,
    targets: Vec<Identity>,
}

#[derive(Serialize)]
pub(crate) struct Comparison {
    totals: background_load::Totals,
    duration_ms: u64,
}

#[tauri::command]
pub(crate) async fn process_compare(
    state: State<'_, AppState>,
    left: CompareSelection,
    right: CompareSelection,
) -> Result<[Comparison; 2], Error> {
    let pi = Arc::clone(&state.process_intelligence);
    aurora_core::background(move || {
        let compare = |s: CompareSelection| {
            if s.targets.len() > history::PROCESS_LIMIT
                || (s.targets.is_empty() && s.window.recording_id.is_none())
            {
                return Err(Error::invalid(
                    SOURCE,
                    "Укажите запись или подтверждённые процессы.",
                ));
            }
            let targets = s.targets.into_iter().collect::<HashSet<_>>();
            pi.with_frames(&s.window, |frames| Comparison {
                totals: background_load::compare(frames, &targets),
                duration_ms: background_load::duration(frames),
            })
        };
        Ok([compare(left)?, compare(right)?])
    })
    .await
}

#[tauri::command]
pub(crate) async fn process_group_summary(
    state: State<'_, AppState>,
    window: Window,
    targets: Vec<Identity>,
) -> Result<Comparison, Error> {
    if targets.is_empty() || targets.len() > history::PROCESS_LIMIT {
        return Err(Error::invalid(
            SOURCE,
            "Выберите подтверждённые процессы приложения.",
        ));
    }
    let pi = Arc::clone(&state.process_intelligence);
    let targets = targets.into_iter().collect();
    aurora_core::background(move || {
        pi.with_frames(&window, |frames| Comparison {
            totals: background_load::compare(frames, &targets),
            duration_ms: background_load::duration(frames),
        })
    })
    .await
}

#[derive(Serialize)]
pub(crate) struct Recordings {
    library: LibraryPage,
    active: Option<Progress>,
}

#[tauri::command]
pub(crate) async fn process_recordings(state: State<'_, AppState>) -> Result<Recordings, Error> {
    let pi = Arc::clone(&state.process_intelligence);
    aurora_core::background(move || {
        let active = pi
            .session
            .lock()
            .map_err(|_| busy())?
            .active
            .as_ref()
            .map(|a| a.progress.clone());
        Ok(Recordings {
            library: ProcessIntelligence::library()?.list()?,
            active,
        })
    })
    .await
}

#[tauri::command]
pub(crate) fn process_record_stop(state: State<'_, AppState>, id: String) -> Result<(), Error> {
    let mut session = state
        .process_intelligence
        .session
        .lock()
        .map_err(|_| busy())?;
    let Some(active) = session.active.as_mut().filter(|a| a.progress.id == id) else {
        return Err(fail(
            "recording_not_running",
            Category::Conflict,
            "Запись уже завершена или не запущена.",
        ));
    };
    active.progress.stopping = true;
    Ok(())
}

#[tauri::command]
pub(crate) async fn process_record_manage(
    id: Option<String>,
    days: Option<u32>,
) -> Result<LibraryPage, Error> {
    aurora_core::background(move || {
        let library = ProcessIntelligence::library()?;
        match (id, days) {
            (Some(id), None) => {
                library.remove(&id)?;
                library.list()
            }
            (None, Some(days)) => library.settings(days),
            _ => Err(Error::invalid(
                SOURCE,
                "Укажите одну операцию над хранилищем.",
            )),
        }
    })
    .await
}

#[tauri::command]
pub(crate) async fn process_record(
    app: AppHandle,
    core: State<'_, CoreState>,
    scope: Scope,
    seconds: u32,
) -> Result<Metadata, Error> {
    if !(10..=900).contains(&seconds) {
        return Err(Error::invalid(
            SOURCE,
            "Длительность записи должна быть от 10 до 900 секунд.",
        ));
    }
    let targets = scope.targets()?;
    let handle = app.clone();
    aurora_core::run(
        app,
        core.0.clone(),
        Kind::ProcessRecording,
        true,
        move |ticket| {
            let library = ProcessIntelligence::library()?;
            let state = handle.state::<AppState>();
            let pi = &state.process_intelligence;
            let origin = Instant::now();
            let (_, started_at) = pi.clock.stamp(origin);
            let duration_ms = u64::from(seconds) * 1_000;
            {
                let mut session = pi.session.lock().map_err(|_| busy())?;
                session.active = Some(Active {
                    origin,
                    cancelled: ticket.token(),
                    scope,
                    targets,
                    history: History::default(),
                    progress: Progress {
                        id: ticket.id().to_owned(),
                        started_at,
                        duration_ms,
                        samples: 0,
                        missing: 0,
                        frames: 0,
                        stopping: false,
                    },
                });
            }
            let mut next = origin;
            let (stopped, cancelled) = loop {
                let cancelled = ticket.cancelled();
                let stopped = pi
                    .session
                    .lock()
                    .map_err(|_| busy())?
                    .active
                    .as_ref()
                    .is_some_and(|a| a.progress.stopping);
                let elapsed = origin.elapsed().as_millis() as u64;
                if cancelled || stopped || elapsed >= duration_ms {
                    break (stopped, cancelled);
                }
                if Instant::now() >= next {
                    let sampled = pi.refresh(&state, false, false).is_ok();
                    let mut session = pi.session.lock().map_err(|_| busy())?;
                    if let Some(active) = &mut session.active {
                        if !sampled {
                            active.progress.missing = active
                                .progress
                                .missing
                                .saturating_add(active.targets.as_ref().map_or(1, HashSet::len));
                        }
                        ticket.progress(
                            &format!(
                                "Измерений {}, пропусков {}",
                                active.progress.samples, active.progress.missing
                            ),
                            Some((elapsed * 100 / duration_ms).min(99) as u8),
                        );
                    }
                    next = Instant::now() + Duration::from_millis(1_500);
                }
                std::thread::sleep(Duration::from_millis(100));
            };
            let active = pi
                .session
                .lock()
                .map_err(|_| busy())?
                .active
                .take()
                .ok_or_else(busy)?;
            if cancelled {
                return Err(Error::cancelled(SOURCE).into());
            }
            let (meta, data) = active.finish(
                (origin.elapsed().as_millis() as u64).min(duration_ms),
                stopped,
            );
            ticket.freeze("Сохранение записи")?;
            let retention_notice = library.save(&meta, &data)?;
            let warnings = [
                (meta.missing > 0 || meta.dropped_frames > 0 || meta.samples == 0)
                    .then_some("В записи есть пропуски или достигнут предел буфера."),
                retention_notice,
            ]
            .into_iter()
            .flatten()
            .map(str::to_owned)
            .collect();
            let description = if stopped {
                "Запись остановлена и сохранена."
            } else {
                "Запись завершена и сохранена."
            };
            let outcome =
                Outcome::counts(description, meta.samples as u64, meta.missing as u64, None);
            Ok(Done {
                value: meta,
                result: outcome,
                warnings,
            })
        },
    )
    .await
    .map_err(|e| e.error)
}

pub(crate) mod export;

#[cfg(test)]
mod tests;

#[test]
fn recorded_overview_loads_once_per_revision_and_changes_page_safely() {
    let mut cache = OverviewCache::default();
    let time = std::time::UNIX_EPOCH;
    let window = Window {
        recording_id: Some("fixture".into()),
        seconds: 60,
        end_at: None,
    };
    let query = OverviewQuery {
        window: window.clone(),
        sort: None,
        category: None,
        offset: 650,
        refresh: false,
    };
    let key = (window.clone(), (2, time, time));
    let a = cache
        .get_or_load(key.clone(), || Ok(summarize_overview(&[])))
        .unwrap()
        .page(&query);
    assert_eq!((a.offset, a.total), (0, 0));
    let _ = cache
        .get_or_load(key, || panic!("same recording was reparsed"))
        .unwrap()
        .page(&query);
    let mut loaded = false;
    cache
        .get_or_load((window, (3, time, time)), || {
            loaded = true;
            Ok(summarize_overview(&[]))
        })
        .unwrap();
    assert!(loaded);
}
