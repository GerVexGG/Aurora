use super::history::{Counters, Frame, Identity, PROCESS_LIMIT, Sample, SystemSample};
use crate::{ProcessReading, process_io};
use std::collections::{HashMap, HashSet};
use std::time::Instant;

pub(super) fn frame(
    mono_ms: u64,
    at: u64,
    system: SystemSample,
    snapshot: &ProcessReading,
    preferred: &HashSet<Identity>,
) -> Frame {
    let list = &snapshot.list;
    let identities: HashMap<_, _> = list
        .iter()
        .filter_map(|item| {
            let identity = Identity::from_item(item)?;
            (identity.creation_filetime <= snapshot.history_cutoff).then_some((item.pid, identity))
        })
        .collect();
    let mut confirmed = list
        .iter()
        .filter_map(|item| Some((*identities.get(&item.pid)?, item)))
        .collect::<Vec<_>>();
    confirmed.sort_unstable_by_key(|(id, _)| (!preferred.contains(id), *id));
    let unverified_pids = list
        .iter()
        .filter(|item| !identities.contains_key(&item.pid))
        .map(|item| item.pid)
        .collect::<Vec<_>>();
    let unavailable = unverified_pids.len();
    let omitted = confirmed.len().saturating_sub(PROCESS_LIMIT);
    let rows = confirmed
        .into_iter()
        .take(PROCESS_LIMIT)
        .filter_map(|(id, item)| {
            let raw = snapshot.native.get(&id.pid)?;
            #[cfg(windows)]
            let execution_ticks = raw.execution_ticks;
            #[cfg(not(windows))]
            let execution_ticks = None;
            let io = raw
                .io
                .and_then(Result::ok)
                .filter(|io| io.creation_ticks == id.creation_filetime);
            let parent = item
                .parent_pid
                .and_then(|pid| identities.get(&pid).copied())
                .filter(|parent| {
                    parent.pid != id.pid && parent.creation_filetime < id.creation_filetime
                });
            Some(Sample {
                id,
                name: item
                    .name
                    .chars()
                    .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
                    .take(120)
                    .collect(),
                parent,
                state: item.status.chars().take(40).collect(),
                values: Counters {
                    execution_ticks,
                    working_set: raw.memory.map(|m| m.0),
                    private_bytes: raw.memory.map(|m| m.1),
                    read_total: io.map(|io| io.read_bytes),
                    write_total: io.map(|io| io.written_bytes),
                    threads: raw.history_threads,
                    handles: raw.handles,
                    exit_at: raw.exit_at,
                },
                io_status: if io.is_some() {
                    process_io::Status::Ready
                } else {
                    item.disk_status
                },
            })
        })
        .collect();
    Frame {
        mono_ms,
        at,
        logical_cpus: snapshot.logical_cpus.max(1) as u32,
        system,
        rows,
        unavailable,
        unverified_pids,
        omitted,
        expected: list.len(),
        fixed_scope: false,
    }
}

#[cfg(windows)]
pub(super) fn system_cpu_ticks(logical_cpus: usize) -> Option<(u64, u64)> {
    use crate::win_process_ffi::{FILETIME, filetime_ticks};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemTimes(idle: *mut FILETIME, kernel: *mut FILETIME, user: *mut FILETIME) -> i32;
    }
    if logical_cpus > 64 {
        return None;
    }
    let [mut idle, mut kernel, mut user] = [FILETIME::default(); 3];
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return None;
    }
    Some((
        filetime_ticks(kernel).checked_add(filetime_ticks(user))?,
        filetime_ticks(idle),
    ))
}

#[cfg(not(windows))]
pub(super) fn system_cpu_ticks(_logical_cpus: usize) -> Option<(u64, u64)> {
    None
}

pub(crate) struct Clock {
    anchor: Instant,
    wall: u64,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            anchor: Instant::now(),
            wall: crate::aurora_core::contracts::now(),
        }
    }
}

impl Clock {
    pub(super) fn stamp(&self, now: Instant) -> (u64, u64) {
        let mono = now.saturating_duration_since(self.anchor).as_millis() as u64;
        (mono, self.wall.saturating_add(mono))
    }
}
