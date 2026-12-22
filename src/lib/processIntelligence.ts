export interface ExactProcess {
  pid: number;
  creation_filetime: string;
}

export interface ProcessChoice extends ExactProcess {
  name: string;
}

export type ProcessPane = "processes" | "background" | "recordings" | "compare";

export interface HistoryWindow {
  recording_id?: string;
  seconds: number;
  end_at?: number;
}

export interface Statistics {
  current: number | null;
  average: number | null;
  min: number | null;
  max: number | null;
  median: number | null;
  p95: number | null;
  samples: number;
  missing: number;
  covered_ms: number;
}

export const metrics = {
  cpu: { label: "ЦП процесса (% мощности системы)", unit: "%" },
  working_set: { label: "Рабочий набор", unit: "bytes" },
  private_bytes: { label: "Частная память / Commit Size", unit: "bytes" },
  read_rate: { label: "Чтение I/O", unit: "rate" },
  write_rate: { label: "Запись I/O", unit: "rate" },
  handles: { label: "Дескрипторы", unit: "count" },
  threads: { label: "Потоки", unit: "count" },
} as const;

export type Metric = keyof typeof metrics;
type Metrics = Record<Metric, number | null> & { read_total: number | null; write_total: number | null };

export type Series = Record<Metric, Statistics> & {
  points: { at: number; gap: boolean; values: Metrics | null }[];
  duration_ms: number;
};

export interface Totals {
  cpu_average: number | null;
  cpu_peak: number | null;
  cpu_seconds: number | null;
  ram_average: number | null;
  ram_peak: number | null;
  io_bytes: number | null;
  io_average: number | null;
  io_peak: number | null;
  active_ms: number;
  observations: number;
  cpu_covered_ms: number;
  ram_covered_ms: number;
  io_covered_ms: number;
}

export interface Finding {
  kind: string;
  description: string;
  evidence: number;
  unit: string;
  duration_ms: number;
  confidence: string;
  explanations: string;
  limits: string;
  recommendation: string;
}

export interface ObservedProcess {
  id: ExactProcess;
  name: string;
  parent: ExactProcess | null;
  created_at: number;
  first_seen: number;
  last_seen: number;
  exit_at: number | null;
  missing_since: number | null;
  status: string;
  totals: Totals;
  diagnostics: Finding[];
}

export interface ProcessHistoryData {
  timeline: Series;
  process: ObservedProcess | null;
}

export interface TimelinePoint {
  at: number;
  gap: boolean;
  system: {
    cpu: number | null; ram_used: number | null; gpu: number | null; gpu_at: number | null;
    network_rx: number | null; network_tx: number | null; network_at: number | null;
  };
  io: number | null;
  io_contributors: number;
  starts: number;
  disappeared: number;
  exited: number;
  spike: boolean;
}

export interface Overview {
  frames: TimelinePoint[];
  rows: ObservedProcess[];
  total: number;
  duration_ms: number;
  missing: number;
  omitted: number;
  offset: number;
}

export interface RecordMetadata {
  id: string;
  scope: "processes" | "application" | "all";
  status: "completed" | "stopped" | "partial" | "stopped_partial";
  started_at: number;
  duration_ms: number;
  frames: number;
  samples: number;
  missing: number;
  dropped_frames: number;
}

export interface RecordingLibrary {
  records: RecordMetadata[];
  retention_days: number;
  unreadable: number;
}

export interface ActiveRecording {
  id: string;
  started_at: number;
  duration_ms: number;
  samples: number;
  missing: number;
  frames: number;
  stopping: boolean;
}

export interface ComparisonSelection {
  window: HistoryWindow;
  targets: ExactProcess[];
}

export interface ComparisonResult {
  totals: Totals;
  duration_ms: number;
}

export interface PlotPoint {
  at: number;
  value: number | null;
  gap: boolean;
  note?: string;
  marker?: boolean;
}

export function exactProcess(item: { pid: number; creation_filetime?: string | null }): ExactProcess | null {
  return Number.isInteger(item.pid) && item.pid > 0 && item.creation_filetime && /^[1-9]\d{0,19}$/.test(item.creation_filetime)
    ? { pid: item.pid, creation_filetime: item.creation_filetime } : null;
}

export function exactKey(item: ExactProcess) {
  return item.pid + ":" + item.creation_filetime;
}

export function choices(items: readonly { pid: number; name: string; creation_filetime?: string | null }[]): ProcessChoice[] {
  const unique = new Map<string, ProcessChoice>();
  for (const item of items) {
    const id = exactProcess(item);
    if (id) unique.set(exactKey(id), { ...id, name: item.name });
  }
  return [...unique.values()].sort((a, b) => a.name.localeCompare(b.name, "ru") || a.pid - b.pid);
}

export function lineSegments(points: readonly PlotPoint[]) {
  const segments: (PlotPoint & { value: number })[][] = [];
  let active: (PlotPoint & { value: number })[] | undefined;
  for (const point of points) {
    if (point.gap) active = undefined;
    if (point.value === null || !Number.isFinite(point.value)) {
      active = undefined;
      continue;
    }
    if (!active) {
      active = [];
      segments.push(active);
    }
    active.push({ ...point, value: point.value });
  }
  return segments;
}

export function nearestPoint(points: readonly PlotPoint[], at: number): number {
  if (!points.length) return -1;
  let left = 0;
  let right = points.length - 1;
  while (left < right) {
    const middle = Math.floor((left + right) / 2);
    if (points[middle].at < at) left = middle + 1;
    else right = middle;
  }
  return left > 0 && at - points[left - 1].at <= points[left].at - at ? left - 1 : left;
}

export function perMinute(amount: number | null, coveredMs: number) {
  return amount === null || coveredMs <= 0 ? null : amount * 60_000 / coveredMs;
}
