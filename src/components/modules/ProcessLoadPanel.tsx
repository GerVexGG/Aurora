import { useMemo, useState } from "react";
import { useCoreOperations } from "../../hooks/useCoreOperations";
import { isActive } from "../../lib/auroraCore";
import { exactKey, type ActiveRecording, type ObservedProcess, type Overview, type PlotPoint, type RecordingLibrary, type TimelinePoint, type Totals } from "../../lib/processIntelligence";
import { displayMetric, Findings, IntervalControl, seconds, timestamp, useProcessQuery } from "./ProcessHistoryPanel";
import { ProcessResourceGraph } from "./ProcessResourceGraph";

export const scopeLabels = { processes: "Выбранные процессы", application: "Группа приложения", all: "Все доступные процессы" };
export const totalColumns: { key: keyof Totals; label: string; unit?: string }[] = [
  { key: "cpu_average", label: "ЦП сред.", unit: "%" }, { key: "cpu_peak", label: "ЦП пик", unit: "%" },
  { key: "cpu_seconds", label: "Время ЦП", unit: "с" }, { key: "ram_average", label: "ОЗУ сред.", unit: "bytes" },
  { key: "ram_peak", label: "ОЗУ пик", unit: "bytes" }, { key: "io_bytes", label: "I/O объём", unit: "bytes" },
  { key: "io_average", label: "I/O сред.", unit: "rate" }, { key: "io_peak", label: "I/O пик", unit: "rate" },
  { key: "active_ms", label: "Наблюдался" }, { key: "observations", label: "Снимки" },
];

export function totalCell(totals: Totals, column: typeof totalColumns[number]) {
  const value = totals[column.key];
  return column.key === "active_ms" ? seconds(value ?? 0) : displayMetric(value, column.unit);
}

export function useRecordingLibrary(visible: boolean, watchProgress = false) {
  const { items } = useCoreOperations();
  const operation = items.find(row => row.kind === "process_recording" && isActive(row.status));
  const recent = items.find(row => row.kind === "process_recording");
  const [revision, setRevision] = useState(0);
  const response = useProcessQuery<{ library: RecordingLibrary; active: ActiveRecording | null }>(
    "process_recordings", {}, watchProgress && operation ? 1_500 : 0, revision + (recent?.finished_at ?? 0), visible,
  );
  return { response, operation, recent, refresh: () => setRevision(n => n + 1) };
}

const systemMetrics: Record<string, { label: string; unit: string; get: (point: TimelinePoint) => number | null }> = {
  cpu: { label: "ЦП системы", unit: "%", get: frame => frame.system.cpu },
  ram: { label: "Использование ОЗУ", unit: "bytes", get: frame => frame.system.ram_used },
  io: { label: "I/O наблюдаемых процессов", unit: "rate", get: frame => frame.io },
  gpu: { label: "Загрузка первого GPU · Hardware Sidecar", unit: "%", get: frame => frame.system.gpu },
  rx: { label: "Сеть · приём интерфейсов", unit: "rate", get: frame => frame.system.network_rx },
  tx: { label: "Сеть · передача интерфейсов", unit: "rate", get: frame => frame.system.network_tx },
};

const rankings = [["all", "Все процессы", "cpu_average"], ["cpu", "Лидеры по ЦП", "cpu_average"], ["ram", "Лидеры по памяти", "ram_peak"],
  ["io", "Лидеры по I/O", "io_bytes"], ["sustained", "Длительная нагрузка", "cpu_average"], ["spikes", "Краткие пики", "cpu_peak"],
  ["started", "Недавно запущены", "active_ms"], ["exited", "Недавно исчезли", "active_ms"]] as const;

export function ProcessLoadPanel({ active, visible, initialRecord, open }: {
  active: boolean; visible: boolean; initialRecord?: string; open: (process: ObservedProcess, record?: string) => void;
}) {
  const { response: library } = useRecordingLibrary(visible);
  const [recording, setRecording] = useState(initialRecord ?? "");
  const [length, setLength] = useState(initialRecord ? 900 : 60);
  const [picked, setPicked] = useState<number>();
  const [span, setSpan] = useState(10);
  const [sort, setSort] = useState<keyof Totals>("cpu_average");
  const [category, setCategory] = useState("all");
  const [offset, setOffset] = useState(0);
  const [metric, setMetric] = useState("cpu");
  const [expanded, setExpanded] = useState<string>();
  const interval = { recording_id: recording || undefined, seconds: length };
  const query = { window: interval, sort, category, offset, refresh: active && !recording };
  const response = useProcessQuery<Overview>("process_overview", { query }, active && !recording ? 2_500 : 0, 0, visible);
  const selection = useProcessQuery<Overview>("process_overview",
    { query: { ...query, refresh: false, window: { ...interval, end_at: picked, seconds: span } } }, 0, 0, visible && picked !== undefined);
  const view = response?.data;
  const results = picked === undefined ? view : selection?.data;
  const config = systemMetrics[metric];
  const plot: PlotPoint[] = useMemo(() => view?.frames.map(frame => ({
    at: frame.at, value: config.get(frame), gap: frame.gap,
    note: [
      frame.starts ? "Запуски " + frame.starts : "",
      frame.disappeared ? "Исчезли из снимка " + frame.disappeared : "",
      frame.exited ? "Завершились " + frame.exited : "",
      frame.spike ? "ЦП ≥ 85%" : "",
      metric === "io" && frame.io !== null ? "Источников " + frame.io_contributors : "",
      metric === "gpu" && frame.system.gpu_at ? "Замер GPU " + timestamp(frame.system.gpu_at) : "",
    ].filter(Boolean).join(" · "),
    marker: frame.spike || frame.starts > 0 || frame.disappeared > 0 || frame.exited > 0,
  })) ?? [], [view, config, metric]);
  return <section className="pi-panel nexus-panel">
    <h3>Фоновая нагрузка</h3>
    <div className="pi-controls">
      <label>Наблюдение <select value={recording} onChange={event => {
        setRecording(event.target.value); setLength(event.target.value ? 900 : 60); setOffset(0); setPicked(undefined);
      }}>
        <option value="">Текущий сеанс</option>
        {library?.data?.library.records.map(record => <option key={record.id} value={record.id}>{timestamp(record.started_at)} · {scopeLabels[record.scope]}</option>)}
      </select></label>
      <IntervalControl value={length} onChange={n => { setLength(n); setOffset(0); setPicked(undefined); }} />
      <select aria-label="Показатель общей нагрузки" value={metric} onChange={event => setMetric(event.target.value)}>
        {Object.entries(systemMetrics).map(([key, item]) => <option value={key} key={key}>{item.label}</option>)}
      </select>
    </div>
    <ProcessResourceGraph points={plot} label={config.label} describe={value => displayMetric(value, config.unit)}
      percent={config.unit === "%"} onPick={at => { setPicked(at); setOffset(0); }} />
    <div className="pi-controls">
      {picked !== undefined ? <>
        <span>Участок до {timestamp(picked)}</span>
        <label>Длительность <select value={span} onChange={event => { setSpan(Number(event.target.value)); setOffset(0); }}>
          <option value="5">5 с</option><option value="10">10 с</option><option value="30">30 с</option><option value="60">1 мин</option>
        </select></label>
        <button type="button" className="nexus-button" onClick={() => { setPicked(undefined); setOffset(0); }}>Весь интервал</button>
      </> : <span>Выберите точку графика, чтобы посмотреть нагрузку на участке перед ней.</span>}
      <label>Категория <select value={category} onChange={event => {
        const entry = rankings.find(([key]) => key === event.target.value);
        if (entry) { setCategory(entry[0]); setSort(entry[2]); setOffset(0); }
      }}>{rankings.map(([key, label]) => <option key={key} value={key}>{label}</option>)}</select></label>
    </div>
    {(response?.error || selection?.error) && <p role="alert">{response?.error || selection?.error}</p>}
    {results && <>
      <p className="pi-muted">Интервал {seconds(results.duration_ms)} · Пропуски идентичности или измерения {results.missing} · Сверх лимита {results.omitted}. I/O включает операции процесса с разными устройствами. Исчезновение — результат опроса.</p>
      <div className="pi-table-wrap">
        <table className="pi-table">
          <thead><tr><th>Процесс</th>{totalColumns.map(column => <th key={column.key} aria-sort={sort === column.key ? "descending" : "none"}>
            <button type="button" onClick={() => { setSort(column.key); setOffset(0); }}>{column.label}</button>
          </th>)}</tr></thead>
          <tbody>{results.rows.map(row => {
            const id = exactKey(row.id);
            return <ProcessLoadRow key={id} row={row} open={() => open(row, recording || undefined)} expanded={expanded === id} toggle={() => setExpanded(expanded === id ? undefined : id)} />;
          })}</tbody>
        </table>
      </div>
      {!results.rows.length && <p className="pi-muted">В этой категории пока нет наблюдаемых процессов.</p>}
      {results.total > 50 && <div className="pi-controls">
        <button type="button" className="nexus-button" disabled={results.offset === 0} onClick={() => setOffset(results.offset - 50)}>Назад</button>
        <span>{results.offset + 1}–{Math.min(results.total, results.offset + 50)} из {results.total}</span>
        <button type="button" className="nexus-button" disabled={results.offset + 50 >= results.total} onClick={() => setOffset(results.offset + 50)}>Далее</button>
      </div>}
    </>}
  </section>;
}

function ProcessLoadRow({ row, open, expanded, toggle }: { row: ObservedProcess; open: () => void; expanded: boolean; toggle: () => void }) {
  return <>
    <tr>
      <td><button type="button" className="pi-process-link" onClick={open} title="Открыть историю в инспекторе">{row.name} · {row.id.pid}</button>
        {row.diagnostics.length > 0 && <button type="button" className="pi-process-link" aria-expanded={expanded} onClick={toggle}>Диагностика ({row.diagnostics.length})</button>}</td>
      {totalColumns.map(column => <td key={column.key}>{totalCell(row.totals, column)}</td>)}
    </tr>
    {expanded && <tr><td colSpan={totalColumns.length + 1}><Findings items={row.diagnostics} /></td></tr>}
  </>;
}
