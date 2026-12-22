use super::history::{Counters, Frame, Identity, MAX_GAP_MS, Sample};
use super::statistics::{Accumulator, Stats, delta, rate};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy, Default, Serialize)]
pub(super) struct Metrics {
    pub cpu: Option<f64>,
    pub working_set: Option<f64>,
    pub private_bytes: Option<f64>,
    pub read_rate: Option<f64>,
    pub write_rate: Option<f64>,
    pub read_total: Option<u64>,
    pub write_total: Option<u64>,
    pub handles: Option<f64>,
    pub threads: Option<f64>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Interval {
    duration: u64,
    cpu_ticks: Option<u64>,
    read_bytes: Option<u64>,
    write_bytes: Option<u64>,
    pub values: Metrics,
}

impl Interval {
    pub fn new(frame: &Frame, row: &Sample, previous: Option<(&Frame, &Sample)>) -> Self {
        let duration = previous.map_or(0, |(before, _)| {
            frame.mono_ms.saturating_sub(before.mono_ms)
        });
        let old = previous
            .filter(|_| (1..=MAX_GAP_MS).contains(&duration))
            .map_or_else(Counters::default, |(_, row)| row.values);
        let now = row.values;
        let cpu_ticks = delta(old.execution_ticks, now.execution_ticks);
        let read_bytes = delta(old.read_total, now.read_total);
        let write_bytes = delta(old.write_total, now.write_total);
        Self {
            duration: if duration <= MAX_GAP_MS { duration } else { 0 },
            cpu_ticks,
            read_bytes,
            write_bytes,
            values: Metrics {
                cpu: rate(cpu_ticks, duration).map(|per_sec| {
                    (per_sec / (100_000.0 * frame.logical_cpus.max(1) as f64)).clamp(0.0, 100.0)
                }),
                working_set: now.working_set.map(|n| n as f64),
                private_bytes: now.private_bytes.map(|n| n as f64),
                read_rate: rate(read_bytes, duration),
                write_rate: rate(write_bytes, duration),
                read_total: now.read_total,
                write_total: now.write_total,
                threads: now.threads.map(f64::from),
                handles: now.handles.map(f64::from),
            },
        }
    }

    fn io_bytes(self) -> Option<u64> {
        Some(self.read_bytes?.saturating_add(self.write_bytes?))
    }
}

#[derive(Serialize)]
pub(super) struct Point {
    pub at: u64,
    pub gap: bool,
    pub values: Option<Metrics>,
}

#[derive(Serialize)]
pub(super) struct Series {
    pub points: Vec<Point>,
    pub cpu: Stats,
    pub working_set: Stats,
    pub private_bytes: Stats,
    pub read_rate: Stats,
    pub write_rate: Stats,
    pub threads: Stats,
    pub handles: Stats,
    pub duration_ms: u64,
}

pub(super) fn series(frames: &[&Frame], identity: Identity) -> Series {
    let (
        mut cpu,
        mut working_set,
        mut private_bytes,
        mut read_rate,
        mut write_rate,
        mut threads,
        mut handles,
    ) = (
        Accumulator::default(),
        Accumulator::default(),
        Accumulator::default(),
        Accumulator::default(),
        Accumulator::default(),
        Accumulator::default(),
        Accumulator::default(),
    );
    let mut previous: Option<(&Frame, Option<&Sample>)> = None;
    let points = frames
        .iter()
        .map(|&frame| {
            let row = frame.rows.iter().find(|row| row.id == identity);
            let gap = previous
                .is_some_and(|(last, _)| frame.mono_ms.saturating_sub(last.mono_ms) > MAX_GAP_MS);
            let interval =
                row.map(|row| Interval::new(frame, row, previous.and_then(|(f, r)| Some((f, r?)))));
            let weight = interval.map_or(0, |value| value.duration);
            let values = interval.map(|value| value.values);
            let current = values.unwrap_or_default();
            cpu.add(current.cpu, weight);
            read_rate.add(current.read_rate, weight);
            write_rate.add(current.write_rate, weight);
            // Gauges are held from the previous observation until the next valid observation.
            let held = previous.and_then(|(_, r)| r).zip(row);
            let gauge = |get: fn(Counters) -> Option<u64>| {
                held.and_then(|(a, b)| get(b.values).and_then(|_| get(a.values)))
                    .map(|n| n as f64)
            };
            // Finish the weighted interval separately from the point's instantaneous statistics.
            working_set.hold(current.working_set, gauge(|c| c.working_set), weight);
            private_bytes.hold(current.private_bytes, gauge(|c| c.private_bytes), weight);
            threads.hold(current.threads, gauge(|c| c.threads.map(u64::from)), weight);
            handles.hold(current.handles, gauge(|c| c.handles.map(u64::from)), weight);
            previous = Some((frame, row));
            Point {
                at: frame.at,
                gap,
                values,
            }
        })
        .collect();
    Series {
        points,
        cpu: cpu.finish(),
        working_set: working_set.finish(),
        private_bytes: private_bytes.finish(),
        read_rate: read_rate.finish(),
        write_rate: write_rate.finish(),
        threads: threads.finish(),
        handles: handles.finish(),
        duration_ms: duration(frames),
    }
}

pub(super) fn duration(frames: &[&Frame]) -> u64 {
    frames
        .last()
        .zip(frames.first())
        .map_or(0, |(end, start)| end.mono_ms.saturating_sub(start.mono_ms))
}

#[derive(Clone, Copy, Default, Serialize)]
pub(super) struct Totals {
    pub cpu_average: Option<f64>,
    pub cpu_peak: Option<f64>,
    pub cpu_seconds: Option<f64>,
    pub ram_average: Option<f64>,
    pub ram_peak: Option<u64>,
    pub io_bytes: Option<u64>,
    pub io_average: Option<f64>,
    pub io_peak: Option<f64>,
    pub active_ms: u64,
    pub observations: usize,
    pub cpu_covered_ms: u64,
    pub ram_covered_ms: u64,
    pub io_covered_ms: u64,
}

#[derive(Default)]
struct Load {
    totals: Totals,
    cpu_weighted: f64,
    ram_weighted: f64,
}

fn max<T: PartialOrd + Copy>(old: &mut Option<T>, value: T) {
    if old.is_none_or(|old| value > old) {
        *old = Some(value);
    }
}

impl Load {
    fn observe(&mut self, interval: Interval, previous_ram: Option<u64>, current_ram: Option<u64>) {
        let sum = &mut self.totals;
        let ms = interval.duration;
        sum.observations += 1;
        sum.active_ms += ms;
        if let Some(cpu) = interval.values.cpu {
            sum.cpu_covered_ms += ms;
            self.cpu_weighted += cpu * ms as f64;
            max(&mut sum.cpu_peak, cpu);
            sum.cpu_seconds = Some(
                sum.cpu_seconds.unwrap_or(0.0)
                    + interval.cpu_ticks.unwrap_or(0) as f64 / 10_000_000.0,
            );
        }
        if let Some(ram) = current_ram {
            max(&mut sum.ram_peak, ram);
            if let Some(previous_ram) = previous_ram {
                sum.ram_covered_ms += ms;
                self.ram_weighted += previous_ram as f64 * ms as f64;
            }
        }
        if let Some(bytes) = interval.io_bytes() {
            sum.io_covered_ms += ms;
            sum.io_bytes = Some(sum.io_bytes.unwrap_or(0).saturating_add(bytes));
            if let Some(rate) = rate(Some(bytes), ms) {
                max(&mut sum.io_peak, rate);
            }
        }
    }

    fn finish(mut self) -> Totals {
        let total = &mut self.totals;
        total.cpu_average =
            (total.cpu_covered_ms > 0).then(|| self.cpu_weighted / total.cpu_covered_ms as f64);
        total.ram_average =
            (total.ram_covered_ms > 0).then(|| self.ram_weighted / total.ram_covered_ms as f64);
        total.io_average = rate(total.io_bytes, total.io_covered_ms);
        *total
    }
}

#[derive(Clone, Serialize)]
pub(super) struct Entry {
    pub id: Identity,
    pub name: String,
    pub parent: Option<Identity>,
    pub created_at: u64,
    pub first_seen: u64,
    pub last_seen: u64,
    pub exit_at: Option<u64>,
    pub missing_since: Option<u64>,
    pub status: String,
    pub totals: Totals,
    pub diagnostics: Vec<super::diagnostics::Finding>,
}

struct Observed<'a> {
    first: &'a Frame,
    last: &'a Frame,
    sample: &'a Sample,
    load: Load,
    behavior: super::diagnostics::Behavior,
    observations: usize,
}

pub(super) fn single(frames: &[&Frame], target: Identity) -> Option<Entry> {
    collect_entries(frames, Some(target)).pop()
}

pub(super) fn analyze(frames: &[&Frame]) -> Vec<Entry> {
    collect_entries(frames, None)
}

fn collect_entries(frames: &[&Frame], target: Option<Identity>) -> Vec<Entry> {
    let start = frames.first().map_or(0, |f| f.at);
    let end = frames.last().map_or(0, |f| f.at);
    let mut observed = BTreeMap::<Identity, Observed>::new();
    let mut previous: Option<&Frame> = None;
    for &frame in frames {
        for row in frame
            .rows
            .iter()
            .filter(|row| target.is_none_or(|id| id == row.id))
        {
            let entry = observed.entry(row.id).or_insert_with(|| Observed {
                first: frame,
                last: frame,
                sample: row,
                load: Load::default(),
                behavior: Default::default(),
                observations: 0,
            });
            let contiguous = previous
                .filter(|&p| std::ptr::eq(p, entry.last))
                .map(|previous| (previous, entry.sample));
            let interval = Interval::new(frame, row, contiguous);
            entry.load.observe(
                interval,
                contiguous.and_then(|(_, last)| last.values.working_set),
                row.values.working_set,
            );
            entry
                .behavior
                .observe(frame.at, interval.duration, interval.values);
            entry.last = frame;
            entry.sample = row;
            entry.observations += 1;
        }
        previous = Some(frame);
    }
    let mut occurrences = BTreeMap::<String, usize>::new();
    for (&id, entry) in &observed {
        if id.created_at() >= start && id.created_at() <= end {
            *occurrences
                .entry(entry.sample.name.to_lowercase())
                .or_default() += 1;
        }
    }
    observed
        .into_iter()
        .map(|(id, entry)| {
            let missing_since = frames
                .get(frames.partition_point(|f| f.mono_ms <= entry.last.mono_ms))
                .filter(|f| f.omitted == 0 && !f.unverified_pids.contains(&id.pid))
                .map(|f| f.at);
            let totals = entry.load.finish();
            let coverage = totals
                .cpu_covered_ms
                .max(totals.ram_covered_ms)
                .max(totals.io_covered_ms);
            let diagnostics = entry.behavior.finish(
                end.saturating_sub(entry.first.at),
                coverage,
                occurrences
                    .get(&entry.sample.name.to_lowercase())
                    .copied()
                    .unwrap_or(0),
            );
            Entry {
                id,
                name: entry.sample.name.clone(),
                parent: entry.sample.parent,
                created_at: id.created_at(),
                first_seen: entry.first.at,
                last_seen: entry.last.at,
                exit_at: entry.sample.values.exit_at,
                missing_since,
                status: if entry.sample.values.exit_at.is_some() {
                    "Завершение подтверждено".into()
                } else if missing_since.is_some() {
                    "Исчез из снимка".into()
                } else if entry.last.at < end {
                    "Наблюдение недоступно".into()
                } else {
                    entry.sample.state.clone()
                },
                totals,
                diagnostics,
            }
        })
        .collect()
}

pub(super) fn timeline_io(frame: &Frame, previous: Option<&Frame>) -> (Option<f64>, usize) {
    let Some(previous) = previous.filter(|p| frame.mono_ms.saturating_sub(p.mono_ms) <= MAX_GAP_MS)
    else {
        return (None, 0);
    };
    let identities: std::collections::HashMap<_, _> =
        previous.rows.iter().map(|row| (row.id, row)).collect();
    let mut bytes = 0_u64;
    let mut contributors = 0;
    for row in &frame.rows {
        let interval = Interval::new(frame, row, identities.get(&row.id).map(|&r| (previous, r)));
        if let Some(n) = interval.io_bytes() {
            bytes = bytes.saturating_add(n);
            contributors += 1;
        }
    }
    let total = (contributors > 0).then_some(bytes);
    (
        rate(total, frame.mono_ms.saturating_sub(previous.mono_ms)),
        contributors,
    )
}

pub(super) fn compare(frames: &[&Frame], targets: &HashSet<Identity>) -> Totals {
    let mut load = Load::default();
    let mut prior: Option<(&Frame, BTreeMap<Identity, &Sample>)> = None;
    for &frame in frames {
        let rows: Vec<_> = frame
            .rows
            .iter()
            .filter(|row| targets.is_empty() || targets.contains(&row.id))
            .collect();
        let expected = if targets.is_empty() {
            if frame.fixed_scope {
                frame.expected
            } else {
                rows.len()
            }
        } else {
            targets.len()
        };
        let current: BTreeMap<_, _> = rows.iter().map(|&row| (row.id, row)).collect();
        let Some((before, previous)) = prior.replace((frame, current)) else {
            if let Some(ram) = (rows.len() == expected)
                .then(|| aggregate(&rows, |r| r.values.working_set))
                .flatten()
            {
                max(&mut load.totals.ram_peak, ram);
            }
            if !rows.is_empty() {
                load.totals.observations += 1;
            }
            continue;
        };
        if rows.is_empty() {
            continue;
        }
        let duration = frame.mono_ms.saturating_sub(before.mono_ms);
        let complete = rows.len() == expected && !rows.is_empty();
        let same_identity_set =
            rows.len() == previous.len() && rows.iter().all(|row| previous.contains_key(&row.id));
        let continuous = (1..=MAX_GAP_MS).contains(&duration) && complete && same_identity_set;
        let intervals = if continuous {
            rows.iter()
                .map(|row| Interval::new(frame, row, previous.get(&row.id).map(|&r| (before, r))))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let collect = |select: fn(&Interval) -> Option<u64>| {
            (!intervals.is_empty())
                .then(|| {
                    intervals
                        .iter()
                        .try_fold(0_u64, |sum, x| Some(sum.saturating_add(select(x)?)))
                })
                .flatten()
        };
        let ticks = collect(|i| i.cpu_ticks);
        let complete_ram = complete
            .then(|| aggregate(&rows, |r| r.values.working_set))
            .flatten();
        let old_ram = continuous
            .then(|| {
                aggregate(&previous.values().copied().collect::<Vec<_>>(), |r| {
                    r.values.working_set
                })
            })
            .flatten();
        load.observe(
            Interval {
                duration: if continuous { duration } else { 0 },
                cpu_ticks: ticks,
                read_bytes: collect(|i| i.read_bytes),
                write_bytes: collect(|i| i.write_bytes),
                values: Metrics {
                    cpu: rate(ticks, duration).map(|r| {
                        (r / (100_000.0 * frame.logical_cpus.max(1) as f64)).clamp(0.0, 100.0)
                    }),
                    ..Default::default()
                },
            },
            old_ram,
            complete_ram,
        );
    }
    load.finish()
}

fn aggregate(rows: &[&Sample], value: fn(&Sample) -> Option<u64>) -> Option<u64> {
    if rows.is_empty() {
        return None;
    }
    rows.iter()
        .try_fold(0_u64, |sum, row| Some(sum.saturating_add(value(row)?)))
}
