import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { NexusController } from "../../hooks/useNexusController";
import { filterTime, isActive, message, operationLabels, operationModules, rollbackLabels, type AutoExport, type HistoryPage, type OperationStatus, type ReportFormat, type RollbackPreview } from "../../lib/auroraCore";
import { UtilityConfirmDialog } from "../ui/UtilityConfirmDialog";
import { OperationDetails } from "./OperationsModule";

const size = 25;
const dateFormat = new Intl.DateTimeFormat("ru", { dateStyle: "medium", timeStyle: "short" });
const field = "nexus-button min-w-0 bg-[#101b2c] text-left";
const formats: ReportFormat[] = ["json", "csv", "html"];
type Confirmation =
  | { type: "clear" }
  | { type: "replace"; directory: string; ids: string[]; format: ReportFormat }
  | { type: "restore"; id: string; preview: RollbackPreview };

async function chooseDirectory(title: string) {
  return invoke<string | null>("archive_pick_folder", { title });
}

export function HistoryModule({ c }: { c: NexusController }) {
  const [page, setPage] = useState<HistoryPage | null>(null);
  const [query, setQuery] = useState("");
  const [module, setModule] = useState("");
  const [status, setStatus] = useState<OperationStatus | "">("");
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [offset, setOffset] = useState(0);
  const [revision, setRevision] = useState(0);
  const [focused, setFocused] = useState("");
  const [selected, setSelected] = useState<string[]>([]);
  const [format, setFormat] = useState<ReportFormat>("json");
  const [autoFormat, setAutoFormat] = useState<ReportFormat>("json");
  const [days, setDays] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [feedback, setFeedback] = useState("");
  const [busy, setBusy] = useState(false);
  const [confirmation, setConfirmation] = useState<Confirmation | null>(null);
  const [preview, setPreview] = useState<{ id: string; data: RollbackPreview } | null>(null);
  const item = page?.items.find(op => op.id === focused);
  const filterStatus = Object.keys(operationLabels).filter(key => !isActive(key as OperationStatus)) as OperationStatus[];

  useEffect(() => {
    const subscription = listen("aurora-core:history", () => setRevision(value => value + 1));
    void subscription.catch(error => setError(message(error)));
    return () => { void subscription.then(stop => stop()).catch(() => {}); };
  }, []);

  useEffect(() => {
    let live = true;
    const timer = window.setTimeout(() => {
      void invoke<HistoryPage>("core_history", { filter: {
        query: query.trim(), module: module || null, status: status || null,
        from: filterTime(from, false) ?? null, to: filterTime(to, true) ?? null,
        offset, limit: size,
      } }).then(next => {
        if (!live) return;
        if (offset >= next.total && offset > 0) {
          setOffset(Math.max(0, Math.floor((next.total - 1) / size) * size));
        }
        setPage(next);
      }).catch(error => { if (live) { setPage(null); setError(message(error)); } });
    }, 180);
    return () => { live = false; window.clearTimeout(timer); };
  }, [query, module, status, from, to, offset, revision]);

  function changeFilter(action: () => void) {
    setOffset(0);
    setError("");
    action();
  }

  function select(id: string, checked: boolean) {
    setSelected(previous => checked ? previous.includes(id) || previous.length === 50 ? previous : [...previous, id] : previous.filter(value => value !== id));
  }

  async function action(work: () => Promise<void>) {
    if (busy) return;
    setBusy(true);
    setError("");
    setFeedback("");
    try { await work(); }
    catch (error) { setError(message(error)); }
    finally { setBusy(false); }
  }

  async function exportReport(directory: string, ids: string[], format: ReportFormat, replace = false) {
    try {
      const destination = await invoke<string>("core_export", { ids, directory, format, replace });
      setFeedback("Отчёт сохранён в " + destination.replace(/^\\\\\?\\/, ""));
    } catch (error) {
      if (!replace && typeof error === "object" && error !== null && "code" in error && error.code === "destination_exists") {
        setConfirmation({ type: "replace", directory, ids, format });
      } else {
        throw error;
      }
    }
  }

  function preferences(next: AutoExport | null) {
    return invoke("core_history_preferences", { retentionDays: Number(days ?? page?.retention_days ?? 30), auto: next });
  }

  function confirm() {
    const pending = confirmation;
    setConfirmation(null);
    if (!pending) return;
    void action(async () => {
      if (pending.type === "clear") {
        await invoke("core_history_clear", { confirmed: true });
        setFocused("");
        setSelected([]);
        setPreview(null);
        setOffset(0);
        setFeedback("История очищена.");
      } else if (pending.type === "replace") {
        await exportReport(pending.directory, pending.ids, pending.format, true);
      } else {
        const value = await invoke<number>("core_rollback_apply", { id: pending.id, expected: pending.preview.current, confirmed: true });
        c.setPollingRateMs(value);
        setPreview(null);
        setFeedback("Интервал опроса восстановлен.");
      }
      setRevision(value => value + 1);
    });
  }

  return <div className="space-y-4">
    <h1 className="text-2xl font-semibold">История операций</h1>
    {page?.notice && <p role="status" className="nexus-panel p-3 text-sm text-amber-200">{page.notice}</p>}
    {error && <p role="alert" className="text-sm text-rose-200">{error}</p>}
    {feedback && <p role="status" className="text-sm text-cyan-200 break-all">{feedback}</p>}
    <div className="nexus-panel p-3 flex flex-wrap gap-2 items-end">
      <label className="flex flex-col gap-1 text-xs">Поиск<input className={field} value={query} maxLength={120} onChange={e => changeFilter(() => setQuery(e.target.value))} /></label>
      <label className="flex flex-col gap-1 text-xs">Модуль<select className={field} value={module} onChange={e => changeFilter(() => setModule(e.target.value))}>
        <option value="">Все модули</option>{Object.entries(operationModules).map(([key, name]) => <option key={key} value={key}>{name}</option>)}
      </select></label>
      <label className="flex flex-col gap-1 text-xs">Статус<select className={field} value={status} onChange={e => changeFilter(() => setStatus(e.target.value as OperationStatus | ""))}>
        <option value="">Все статусы</option>{filterStatus.map(key => <option key={key} value={key}>{operationLabels[key]}</option>)}
      </select></label>
      <label className="flex flex-col gap-1 text-xs">С<input className={field} type="date" value={from} onChange={e => changeFilter(() => setFrom(e.target.value))}/></label>
      <label className="flex flex-col gap-1 text-xs">По<input className={field} type="date" value={to} onChange={e => changeFilter(() => setTo(e.target.value))}/></label>
    </div>
    <div className="nexus-panel p-3 flex flex-wrap items-center gap-2">
      <label className="flex items-center gap-2 text-sm">Формат отчёта<select className={field} value={format} onChange={e => setFormat(e.target.value as ReportFormat)}>
        {formats.map(value => <option key={value} value={value}>{value.toUpperCase()}</option>)}
      </select></label>
      <button type="button" disabled={busy || !selected.length} className="nexus-button" onClick={() => void action(async () => {
        const directory = await chooseDirectory("Куда сохранить отчёт");
        if (directory) await exportReport(directory, selected, format);
      })}>Экспортировать ({selected.length})</button>
      {selected.length > 0 && <button type="button" className="nexus-button" onClick={() => setSelected([])}>Снять выбор</button>}
      <button type="button" disabled={busy || !page} className="nexus-button nexus-button--danger ml-auto" onClick={() => setConfirmation({ type: "clear" })}>Очистить историю</button>
    </div>
    <div className="grid gap-4 xl:grid-cols-2 items-start">
      <div className="nexus-panel p-3 space-y-2">
        {page?.items.length ? <ul className="space-y-1">{page.items.map(op => <li className="flex items-center gap-2" key={op.id}>
          <input type="checkbox" aria-label={"Выбрать " + op.title} checked={selected.includes(op.id)}
            disabled={selected.length >= 50 && !selected.includes(op.id)} onChange={e => select(op.id, e.target.checked)}/>
          <button className="nexus-button grow text-left" type="button" aria-pressed={focused === op.id} onClick={() => { setFocused(op.id); setPreview(null); }}>
            <span className="flex grow flex-col gap-1"><b>{op.title}</b><small>{dateFormat.format(op.created_at)} · {operationLabels[op.status]}</small></span>
            <small>{op.rollback === "available" ? "Можно восстановить" : ""}</small>
          </button>
        </li>)}</ul> : <p className="p-2 text-sm text-[var(--nexus-muted)]">{page ? "Записей по этому запросу нет." : error ? "История недоступна." : "Чтение истории…"}</p>}
        {page && <nav className="flex flex-wrap items-center gap-2 text-xs" aria-label="Страницы истории">
          <button type="button" className="nexus-button" disabled={offset === 0} onClick={() => setOffset(value => Math.max(0, value - size))}>Назад</button>
          <span>{page.total ? offset + 1 : 0}–{Math.min(offset + size, page.total)} из {page.total}</span>
          <button type="button" className="nexus-button" disabled={offset + size >= page.total} onClick={() => setOffset(value => value + size)}>Далее</button>
        </nav>}
      </div>
      {item && <div className="space-y-2">
        <OperationDetails operation={item} time={item.finished_at ?? item.created_at}/>
        {item.rollback === "available" && <button type="button" className="nexus-button" disabled={busy} onClick={() => void action(async () => {
          const data = await invoke<RollbackPreview>("core_rollback_preview", { id: item.id });
          setPreview({ id: item.id, data });
          if (data.state === "available") setConfirmation({ type: "restore", id: item.id, preview: data });
        })}>Предпросмотр восстановления</button>}
        {preview?.id === item.id && preview.data.state !== "available" && <p className="text-amber-200 text-sm" role="status">{rollbackLabels[preview.data.state]}</p>}
      </div>}
    </div>
    {page && <details className="nexus-panel p-3 space-y-3">
      <summary className="cursor-pointer text-sm font-medium">Хранение и автоматический экспорт</summary>
      <div className="flex flex-wrap items-end gap-2">
        <label className="flex flex-col gap-1 text-xs">Срок хранения, дней<input className={field} type="number" min={1} max={365} value={days ?? page.retention_days} onChange={e => setDays(e.target.value)}/></label>
        <button type="button" className="nexus-button" disabled={busy || days === null} onClick={() => void action(async () => { await preferences(page.auto_export); setDays(null); })}>Сохранить срок</button>
      </div>
      <p className="text-xs text-[var(--nexus-muted)]">Автоэкспорт {page.auto_export ? "включён (" + page.auto_export.format.toUpperCase() + ")" : "выключен"}.</p>
      <div className="flex flex-wrap gap-2 items-end">
        <label className="flex flex-col gap-1 text-xs">Формат автоэкспорта<select className={field} value={autoFormat} onChange={e => setAutoFormat(e.target.value as ReportFormat)}>
          {formats.map(value => <option key={value} value={value}>{value.toUpperCase()}</option>)}
        </select></label>
        <button type="button" className="nexus-button" disabled={busy} onClick={() => void action(async () => {
          const directory = await chooseDirectory("Папка для автоматических отчётов");
          if (directory) await preferences({ directory, format: autoFormat });
        })}>Выбрать папку и включить</button>
        {page.auto_export && <button type="button" className="nexus-button" disabled={busy} onClick={() => void action(async () => { await preferences(null); })}>Выключить</button>}
      </div>
    </details>}
    {confirmation && <UtilityConfirmDialog
      title={confirmation.type === "clear" ? "Очистить историю?" : confirmation.type === "replace" ? "Заменить существующий отчёт?" : "Восстановить интервал опроса?"}
      confirmLabel={confirmation.type === "clear" ? "Очистить" : confirmation.type === "replace" ? "Заменить" : "Восстановить"}
      onCancel={() => setConfirmation(null)} onConfirm={confirm}>
      {confirmation.type === "clear" ? "Завершённые записи и связанные снимки восстановления будут удалены." :
        confirmation.type === "replace" ? "Файл с этим именем будет заменён." :
        "Текущий интервал " + confirmation.preview.current + " мс. Будет восстановлено " + confirmation.preview.restore + " мс."}
    </UtilityConfirmDialog>}
  </div>;
}

