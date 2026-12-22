import { useEffect, useMemo, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { message, type ReportFormat } from "../../lib/auroraCore";
import { metrics, type ExactProcess, type Finding, type HistoryWindow, type Metric, type ProcessHistoryData } from "../../lib/processIntelligence";
import { ProcessResourceGraph } from "./ProcessResourceGraph";
import "./ProcessIntelligence.css";

const presets = [[30, "30 с"], [60, "1 мин"], [300, "5 мин"], [900, "15 мин"]] as const;
const decimal = new Intl.NumberFormat("ru", { maximumFractionDigits: 2 });
const time = new Intl.DateTimeFormat("ru", { dateStyle: "short", timeStyle: "medium" });

export function useProcessQuery<T>(command: string, args: object, repeat = 0, revision = 0, enabled = true) {
  const key = JSON.stringify(args);
  const [response, setResponse] = useState<{ key: string; command: string; revision: number; data?: T; error?: string }>();
  useEffect(() => {
    if (!enabled) return;
    let active = true;
    let pending = false;
    async function read() {
      if (pending) return;
      pending = true;
      try {
        const data = await invoke<T>(command, JSON.parse(key));
        if (active) setResponse({ key, command, revision, data });
      } catch (error) {
        if (active) setResponse({ key, command, revision, error: message(error) });
      } finally { pending = false; }
    }
    void read();
    const timer = repeat > 0 ? window.setInterval(() => void read(), repeat) : undefined;
    return () => { active = false; window.clearInterval(timer); };
  }, [command, key, repeat, revision, enabled]);
  return response?.key === key && response.command === command && response.revision === revision ? response : undefined;
}

export function displayMetric(value: number | null, unit: string = "") {
  if (value === null || !Number.isFinite(value)) return "Н/Д";
  if (unit === "bytes" || unit === "rate") {
    const units = ["Б", "КиБ", "МиБ", "ГиБ", "ТиБ"];
    const power = value <= 1 ? 0 : Math.min(units.length - 1, Math.floor(Math.log(value) / Math.log(1024)));
    return decimal.format(value / (1024 ** power)) + " " + units[power] + (unit === "rate" ? "/с" : "");
  }
  return decimal.format(value) + (unit === "count" || !unit ? "" : " " + unit);
}

export const seconds = (value: number) => displayMetric(value / 1_000, "с");
export const timestamp = (value: number | null) => value == null ? "Н/Д" : time.format(value);

export function Fields({ entries }: { entries: [string, ReactNode][] }) {
  return <dl className="pi-fields">{entries.map(([label, value]) => <div key={label}><dt>{label}</dt><dd>{value}</dd></div>)}</dl>;
}

export function IntervalControl({ value, onChange, recording = false }: { value: number; onChange: (seconds: number) => void; recording?: boolean }) {
  const [custom, setCustom] = useState(false);
  return <div className="pi-range process-segment" role="group" aria-label="Интервал наблюдения">
    {presets.map(([n, label]) => <button key={n} type="button" aria-pressed={!custom && value === n} onClick={() => { setCustom(false); onChange(n); }}>{label}</button>)}
    <button type="button" aria-pressed={custom} onClick={() => setCustom(!custom)}>Свой</button>
    {custom && <label>Секунды <input type="number" min={recording ? 10 : 1} max={900} defaultValue={value}
      onChange={event => { if (event.currentTarget.validity.valid && event.currentTarget.value) onChange(event.currentTarget.valueAsNumber); }} /></label>}
  </div>;
}

export function ExportMeasurements({ interval, target, disabled }: { interval: HistoryWindow; target?: ExactProcess; disabled?: boolean }) {
  const [format, setFormat] = useState<ReportFormat>("json");
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState("");
  async function save() {
    setBusy(true);
    setStatus("");
    try {
      const directory = await invoke<string | null>("archive_pick_folder", { title: "Куда сохранить измерения" });
      if (directory) {
        const filename = await invoke<string>("process_measurements_export", { window: interval, target, directory, format });
        setStatus("Сохранено · " + filename);
      }
    } catch (error) { setStatus(message(error)); }
    finally { setBusy(false); }
  }
  return <div className="pi-export">
    <select aria-label="Формат экспорта измерений" value={format} onChange={event => setFormat(event.target.value as ReportFormat)}>
      {["json", "csv", "html"].map(type => <option key={type} value={type}>{type.toUpperCase()}</option>)}
    </select>
    <button type="button" className="nexus-button" disabled={busy || disabled} onClick={() => void save()}>Экспорт измерений</button>
    {status && <small role="status">{status}</small>}
  </div>;
}

export function Findings({ items }: { items: Finding[] }) {
  if (!items.length) return <p className="pi-muted">За выбранный интервал диагностические условия не сработали.</p>;
  return <div className="pi-findings">
    {items.map(item => <details key={item.kind}>
      <summary>{item.description}</summary>
      <Fields entries={[
        ["Наблюдение", displayMetric(item.evidence, item.unit)], ["Длительность", seconds(item.duration_ms)], ["Достоверность", item.confidence],
      ]} />
      <p>{item.explanations}</p><p className="pi-muted">{item.limits}</p><p>{item.recommendation}</p>
    </details>)}
  </div>;
}

export function ProcessHistoryPanel({ target, title, recording, polling, visible }: {
  target: ExactProcess | null; title?: string; recording?: string; polling: boolean; visible: boolean;
}) {
  const [length, setLength] = useState(recording ? 900 : 60);
  const [endAt, setEndAt] = useState<number>();
  const [metric, setMetric] = useState<Metric>("cpu");
  const interval = { recording_id: recording, seconds: length, end_at: endAt };
  const response = useProcessQuery<ProcessHistoryData>("process_history", { window: interval, target }, polling && !recording && !endAt ? 2_500 : 0, 0, visible && target !== null);
  const result = response?.data;
  const stats = result?.timeline[metric];
  const unit = metrics[metric].unit;
  const points = useMemo(() => result?.timeline.points.map(point => ({
    at: point.at, gap: point.gap, value: point.values?.[metric] ?? null,
  })) ?? [], [result, metric]);
  const last = result?.timeline.points[result.timeline.points.length - 1]?.values;
  const process = result?.process;
  if (!target) return <p className="pi-muted">Точный момент создания недоступен. История для этого PID не связывается.</p>;
  return <div className="pi-panel pi-history">
    {title && <h3>{title} · PID {target.pid}</h3>}
    <IntervalControl value={length} onChange={setLength} />
    <div className="pi-controls">
      <select aria-label="Показатель истории" value={metric} onChange={event => setMetric(event.target.value as Metric)}>
        {Object.entries(metrics).map(([key, item]) => <option value={key} key={key}>{item.label}</option>)}
      </select>
      {endAt ? <button className="nexus-button" onClick={() => setEndAt(undefined)}>К последнему снимку</button>
        : <button className="nexus-button" disabled={!points.length} onClick={() => setEndAt(points[points.length - 1]?.at)}>Закрепить интервал</button>}
      {endAt && <label>Конец интервала <input type="datetime-local" value={localDate(endAt)}
        onChange={event => { const at = new Date(event.target.value).getTime(); if (Number.isFinite(at)) setEndAt(at); }} /></label>}
    </div>
    {response?.error && <p role="alert">{response.error}</p>}
    <ProcessResourceGraph points={points} label={metrics[metric].label} describe={value => displayMetric(value, unit)} percent={metric === "cpu"} />
    {stats && result && <Fields entries={[
      ["Текущее", displayMetric(stats.current, unit)], ["Среднее", displayMetric(stats.average, unit)],
      ["Минимум", displayMetric(stats.min, unit)], ["Максимум", displayMetric(stats.max, unit)],
      ["Медиана", displayMetric(stats.median, unit)], ["P95", displayMetric(stats.p95, unit)],
      ["Измерений", stats.samples], ["Пропусков", stats.missing], ["Покрытие", seconds(stats.covered_ms)],
      ["Период", seconds(result.timeline.duration_ms)],
      ["Чтение с запуска", displayMetric(last?.read_total ?? null, "bytes")], ["Запись с запуска", displayMetric(last?.write_total ?? null, "bytes")],
    ]} />}
    {process && <>
      <h4>Жизненный цикл</h4>
      <Fields entries={[
        ["Создан", timestamp(process.created_at)], ["Первый снимок", timestamp(process.first_seen)], ["Последний снимок", timestamp(process.last_seen)],
        ["Подтверждённое завершение", timestamp(process.exit_at)], ["Исчез из снимка", timestamp(process.missing_since)],
        ["Состояние", process.status], ["Родитель", process.parent ? "PID " + process.parent.pid : "Н/Д"],
      ]} />
      <Findings items={process.diagnostics} />
    </>}
    <ExportMeasurements interval={interval} target={target} disabled={!points.length} />
  </div>;
}

function localDate(at: number) {
  const date = new Date(at);
  return new Date(at - date.getTimezoneOffset() * 60_000).toISOString().slice(0, 16);
}
