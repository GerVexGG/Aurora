import { useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { message, operationLabels } from "../../lib/auroraCore";
import { choices, exactKey, perMinute, type ComparisonResult, type ComparisonSelection, type ProcessChoice, type RecordMetadata } from "../../lib/processIntelligence";
import type { ProcessItem } from "../../lib/studio";
import { displayMetric, ExportMeasurements, Fields, IntervalControl, seconds, timestamp, useProcessQuery } from "./ProcessHistoryPanel";
import { scopeLabels, totalCell, totalColumns, useRecordingLibrary } from "./ProcessLoadPanel";

const recordLabels = { completed: "Завершена", stopped: "Остановлена", partial: "Частичная", stopped_partial: "Остановлена с пропусками" };

type Props = { visible: boolean; processes: ProcessItem[]; group: ProcessChoice[]; refreshProcesses: () => void };

function Targets({ list, picked, onChange, label }: {
  list: ProcessChoice[]; picked: string[]; onChange: (ids: string[]) => void; label: string;
}) {
  return <label>{label} <select className="pi-targets" multiple size={5} value={picked}
    onChange={event => onChange(Array.from(event.target.selectedOptions, option => option.value))}>
    {list.map(item => <option key={exactKey(item)} value={exactKey(item)}>{item.name} · PID {item.pid}</option>)}
  </select></label>;
}

export function RecordingsPanel({ visible, processes, group, refreshProcesses, analyze }: Props & { analyze: (id: string) => void }) {
  const { response, operation, recent, refresh } = useRecordingLibrary(visible, true);
  const [mode, setMode] = useState<"application" | "processes" | "all">(group.length ? "application" : "all");
  const [interval, setIntervalValue] = useState(30);
  const [picked, setPicked] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState("");
  const [days, setDays] = useState<number>();
  const [pendingDelete, setPendingDelete] = useState<string>();
  const list = useMemo(() => choices(processes), [processes]);
  const selected = mode === "application" ? group : list.filter(item => picked.includes(exactKey(item)));
  const library = response?.data?.library;
  const running = response?.data?.active;
  const lastRecord = library?.records.find(row => row.id === recent?.id);
  async function start() {
    setNote("");
    setBusy(true);
    try {
      const payload = mode === "all" ? { scope: mode } : {
        scope: mode, targets: selected.map(({ pid, creation_filetime }) => ({ pid, creation_filetime })),
      };
      const record = await invoke<RecordMetadata>("process_record", { scope: payload, seconds: interval });
      setNote(recordLabels[record.status] + " · " + record.samples + " измерений");
    } catch (error) { setNote(message(error)); }
    finally { setBusy(false); refresh(); }
  }
  async function control(command: string, params: Record<string, unknown>) {
    setNote("");
    try { await invoke(command, params); }
    catch (error) { setNote(message(error)); }
    finally { refresh(); }
  }
  return <section className="pi-panel nexus-panel">
    <h3>Запись нагрузки</h3>
    <div className="pi-controls">
      <label>Область <select value={mode} disabled={busy || Boolean(operation)} onChange={event => setMode(event.target.value as typeof mode)}>
        <option value="all">{scopeLabels.all}</option><option value="processes">{scopeLabels.processes}</option>
        {group.length > 0 && <option value="application">{scopeLabels.application}</option>}
      </select></label>
      <IntervalControl value={interval} onChange={setIntervalValue} recording />
      <button type="button" className="nexus-button pi-primary" disabled={busy || Boolean(operation) || (mode !== "all" && !selected.length)}
        onClick={() => void start()}>Начать запись</button>
    </div>
    {mode === "processes" && <div className="pi-controls"><Targets list={list} picked={picked} onChange={setPicked} label="Один или несколько процессов" />
      <button type="button" className="nexus-button" onClick={refreshProcesses}>Обновить список</button></div>}
    {mode === "application" && <p className="pi-muted">{selected.length} связанных экземпляров · {selected.slice(0, 12).map(item => item.name + " · " + item.pid).join(", ")}{selected.length > 12 ? "…" : ""}</p>}
    {(operation || running) && <div className="pi-record-running">
      <progress value={operation?.progress ?? 0} max={100} aria-label="Прогресс записи" />
      <span>{operation?.stage ?? "Запись активна"}</span>
      {running && <Fields entries={[
        ["Прошло", seconds(Math.min(running.duration_ms, Math.max(0, Date.now() - running.started_at)))],
        ["Длительность", seconds(running.duration_ms)], ["Измерений", running.samples], ["Пропусков", running.missing],
      ]} />}
      <div className="pi-controls">
        <button type="button" className="nexus-button" disabled={!running || running.stopping} onClick={() => running && void control("process_record_stop", { id: running.id })}>Остановить и сохранить</button>
        <button type="button" className="nexus-button" disabled={!operation?.can_cancel} onClick={() => operation && void control("core_cancel_operation", { id: operation.id })}>Отменить запись</button>
      </div>
    </div>}
    {note ? <p role="status">{note}</p> : recent && !operation && <p className="pi-muted">{lastRecord ? recordLabels[lastRecord.status] : operationLabels[recent.status]} · {recent.result?.summary ?? recent.error?.message}</p>}
    {response?.error && <p role="alert">{response.error}</p>}
    <div className="pi-controls">
      <h4>Сохранённые записи</h4>
      <label>Хранение, дней <input type="number" min={1} max={365} value={days === undefined || !Number.isFinite(days) ? library?.retention_days ?? 30 : days}
        onChange={event => setDays(event.target.valueAsNumber)} /></label>
      <button type="button" className="nexus-button" disabled={days === undefined || !Number.isInteger(days) || days < 1 || days > 365}
        onClick={() => { void control("process_record_manage", { days }); setDays(undefined); }}>Сохранить срок</button>
    </div>
    {Boolean(library?.unreadable) && <p role="status">Нечитаемых записей в хранилище · {library?.unreadable}</p>}
    {library && !library.records.length && <p className="pi-muted">Сохранённых записей пока нет.</p>}
    <div className="pi-record-list">{library?.records.map(record => <article key={record.id} className="pi-record">
      <div><strong>{timestamp(record.started_at)} · {scopeLabels[record.scope]}</strong><p>{recordLabels[record.status]} · {seconds(record.duration_ms)} · {record.samples} измерений · {record.missing} пропусков{record.dropped_frames > 0 ? " · вытеснено снимков " + record.dropped_frames : ""}</p></div>
      <div className="pi-controls">
        <button type="button" className="nexus-button" onClick={() => analyze(record.id)}>Анализ</button>
        <ExportMeasurements interval={{ recording_id: record.id, seconds: 900 }} disabled={record.frames === 0} />
        {pendingDelete === record.id ? <>
          <button type="button" className="nexus-button nexus-button--danger" onClick={() => { setPendingDelete(undefined); void control("process_record_manage", { id: record.id }); }}>Подтвердить удаление</button>
          <button type="button" className="nexus-button" onClick={() => setPendingDelete(undefined)}>Сохранить запись</button>
        </> : <button type="button" className="nexus-button" onClick={() => setPendingDelete(record.id)}>Удалить</button>}
      </div>
    </article>)}</div>
  </section>;
}

export function ComparePanel({ visible, processes, group, refreshProcesses }: Props) {
  const { response } = useRecordingLibrary(visible);
  const records = response?.data?.library.records ?? [];
  const list = useMemo(() => choices([...processes, ...group]), [processes, group]);
  const [left, setLeft] = useState<string[]>([]);
  const [right, setRight] = useState<string[]>([]);
  const [recordA, setRecordA] = useState("");
  const [recordB, setRecordB] = useState("");
  const [length, setLength] = useState(60);
  const [revision, setRevision] = useState(0);
  const [request, setRequest] = useState<{ left: ComparisonSelection; right: ComparisonSelection }>();
  const reply = useProcessQuery<[ComparisonResult, ComparisonResult]>("process_compare", request ?? {}, 0, revision, visible && Boolean(request));
  function selection(ids: string[], record: string): ComparisonSelection {
    return { window: { recording_id: record || undefined, seconds: record ? 900 : length },
      targets: record ? [] : list.filter(item => ids.includes(exactKey(item))).map(({ pid, creation_filetime }) => ({ pid, creation_filetime })) };
  }
  function change(action: () => void) {
    action();
    setRequest(undefined);
  }
  function side(label: string, record: string, setRecord: (n: string) => void, picked: string[], pick: (n: string[]) => void) {
    return <fieldset className="pi-compare-side"><legend>{label}</legend>
      <label>Источник <select value={record} onChange={event => change(() => setRecord(event.target.value))}>
        <option value="">Процессы текущего сеанса</option>
        {records.map(item => <option key={item.id} value={item.id}>{timestamp(item.started_at)} · {scopeLabels[item.scope]}</option>)}
      </select></label>
      {!record && <Targets list={list} picked={picked} onChange={ids => change(() => pick(ids))} label="Процессы или группа" />}
      {!record && group.length > 0 && <button type="button" className="nexus-button" onClick={() => change(() => pick(group.map(exactKey)))}>Группа приложения</button>}
    </fieldset>;
  }
  return <section className="pi-panel nexus-panel">
    <h3>Сравнение нагрузки</h3>
    <div className="pi-compare">{side("А", recordA, setRecordA, left, setLeft)}{side("Б", recordB, setRecordB, right, setRight)}</div>
    <div className="pi-controls">
      {(!recordA || !recordB) && <><IntervalControl value={length} onChange={n => change(() => setLength(n))} />
        <button type="button" className="nexus-button" onClick={refreshProcesses}>Обновить процессы</button></>}
      <button type="button" className="nexus-button pi-primary" disabled={(!recordA && !left.some(id => list.some(p => exactKey(p) === id))) || (!recordB && !right.some(id => list.some(p => exactKey(p) === id)))}
        onClick={() => { setRequest({ left: selection(left, recordA), right: selection(right, recordB) }); setRevision(n => n + 1); }}>Сравнить</button>
    </div>
    {reply?.error && <p role="alert">{reply.error}</p>}
    {reply?.data && <div className="pi-table-wrap"><table className="pi-table">
      <thead><tr><th>Показатель</th><th>А</th><th>Б</th></tr></thead><tbody>
      {totalColumns.map(column => <tr key={column.key}><th>{column.label}</th>{reply.data?.map((row, i) => <td key={i}>{totalCell(row.totals, column)}</td>)}</tr>)}
      {([
        ["Интервал", (row: ComparisonResult) => seconds(row.duration_ms)],
        ["Покрытие времени ЦП / ОЗУ / I/O", (row: ComparisonResult) => {
          const values = [row.totals.cpu_covered_ms, row.totals.ram_covered_ms, row.totals.io_covered_ms];
          return row.duration_ms ? values.map(n => displayMetric(100 * n / row.duration_ms, "%")).join(" / ") : "Н/Д";
        }],
        ["Охват строк записи", (_row: ComparisonResult, index: number) => {
          const id = index === 0 ? recordA : recordB;
          const record = records.find(item => item.id === id);
          const attempts = record ? record.samples + record.missing : 0;
          return record && attempts ? displayMetric(100 * record.samples / attempts, "%") : "Н/Д";
        }],
        ["Время ЦП за минуту покрытия", (row: ComparisonResult) => displayMetric(perMinute(row.totals.cpu_seconds, row.totals.cpu_covered_ms), "с")],
        ["I/O за минуту покрытия", (row: ComparisonResult) => displayMetric(perMinute(row.totals.io_bytes, row.totals.io_covered_ms), "bytes")],
      ] as const).map(([label, value]) => <tr key={label}><th>{label}</th>{reply.data?.map((row, i) => <td key={i}>{value(row, i)}</td>)}</tr>)}
      </tbody></table><p className="pi-muted">Накопленные значения приведены вместе с покрытием и пересчётом на минуту. Для групп нормализация выполняется по общим непрерывным интервалам. Охват строк показывает долю сохранённых измерений записи.</p></div>}
  </section>;
}
