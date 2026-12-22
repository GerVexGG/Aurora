use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::Arc;

pub(super) const PROCESS_LIMIT: usize = 512;
pub(super) const LIVE_MS: u64 = 900_000;
pub(super) const MAX_GAP_MS: u64 = 4_500;
const FRAME_LIMIT: usize = 640;
const ROW_LIMIT: usize = 245_760;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub(crate) struct Identity {
    pub pid: u32,
    #[serde(with = "filetime")]
    pub creation_filetime: u64,
}

mod filetime {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub(super) fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(value)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let value = String::deserialize(deserializer)?;
        value
            .parse()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| D::Error::custom("invalid FILETIME"))
    }
}

impl Identity {
    pub(super) fn created_at(self) -> u64 {
        self.creation_filetime
            .saturating_sub(116_444_736_000_000_000)
            / 10_000
    }

    pub(crate) fn from_item(item: &crate::ProcessItem) -> Option<Self> {
        let creation_filetime = item.creation_filetime.as_deref()?.parse().ok()?;
        (creation_filetime > 0 && item.pid > 0).then_some(Self {
            pid: item.pid,
            creation_filetime,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Counters {
    pub execution_ticks: Option<u64>,
    pub working_set: Option<u64>,
    pub private_bytes: Option<u64>,
    pub read_total: Option<u64>,
    pub write_total: Option<u64>,
    pub threads: Option<u32>,
    pub handles: Option<u32>,
    pub exit_at: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Sample {
    pub id: Identity,
    pub name: String,
    pub parent: Option<Identity>,
    pub state: String,
    pub values: Counters,
    pub io_status: crate::process_io::Status,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub(crate) struct SystemSample {
    pub cpu: Option<f64>,
    pub ram_used: Option<u64>,
    pub gpu: Option<f32>,
    pub gpu_at: Option<u64>,
    pub network_rx: Option<f64>,
    pub network_tx: Option<f64>,
    pub network_at: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Frame {
    pub mono_ms: u64,
    pub at: u64,
    pub logical_cpus: u32,
    pub system: SystemSample,
    pub rows: Vec<Sample>,
    pub unavailable: usize,
    pub unverified_pids: Vec<u32>,
    pub omitted: usize,
    pub expected: usize,
    #[serde(default)]
    pub fixed_scope: bool,
}

impl Frame {
    pub fn header(&self) -> Self {
        Self {
            mono_ms: self.mono_ms,
            at: self.at,
            logical_cpus: self.logical_cpus,
            system: self.system,
            rows: Vec::new(),
            unavailable: self.unavailable,
            unverified_pids: Vec::new(),
            omitted: self.omitted,
            expected: self.expected,
            fixed_scope: self.fixed_scope,
        }
    }
}

#[derive(Default)]
pub(super) struct History {
    pub frames: VecDeque<Arc<Frame>>,
    pub dropped: usize,
    rows: usize,
}

impl History {
    pub fn push(&mut self, frame: Arc<Frame>, rolling: bool) {
        if self
            .frames
            .back()
            .is_some_and(|last| last.mono_ms >= frame.mono_ms)
        {
            return;
        }
        self.rows += frame.rows.len();
        let cutoff = if rolling {
            frame.mono_ms.saturating_sub(LIVE_MS)
        } else {
            0
        };
        self.frames.push_back(frame);
        self.prune(cutoff);
    }

    pub fn prune(&mut self, cutoff: u64) {
        while let Some(first) = self.frames.front() {
            if self.rows <= ROW_LIMIT && self.frames.len() <= FRAME_LIMIT && first.mono_ms >= cutoff
            {
                break;
            }
            if let Some(frame) = self.frames.pop_front() {
                self.rows -= frame.rows.len();
                self.dropped += 1;
            }
        }
    }

    pub fn samples(&self) -> usize {
        self.rows
    }
}
