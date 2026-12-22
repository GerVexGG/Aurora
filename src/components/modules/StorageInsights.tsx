import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { formatBytes } from "../../lib/studio";
import type { ScanResult } from "../../lib/studio";
import type { ScanAttempt } from "../../hooks/useStorageScanner";
import { settleStoragePage, sizeBounds, type Preset } from "../../lib/storageInsights";
import { csvExport } from "./StorageFileDetails";
import { Pagination, Running, type ToolFile } from "./StorageIntelligence";

type View = "largest" | "empty" | "coverage" | "extensions";
type Page<T> = { rows: T[]; total: number };
type Large = ToolFile & { bytes: number; extension: string; modified_ms: number | null; allocated: number | null; links: number | null };
type EmptyStatus = "empty" | "empty_tree" | "access_denied" | "partial" | "changed";
type Empty = { id: string; path: string; status: EmptyStatus; modified_ms: number | null };
type Extension = { extension: string; files: number; bytes: number };
type Reason = "policy" | "reparse" | "cloud" | "access" | "read" | "metadata" | "budget";
type Coverage = {
  target: string; started_ms: number; ended_ms: number; elapsed_ms: number; age_ms: number;
  state: "complete" | "partial" | "stale"; partial: boolean; files: number; folders: number; bytes: number;
  counts: [Reason, number][]; page: Page<[string, Reason]>;
};
type Result =
  | { view: "largest"; scope_bytes: number; scope_path: string; partial: boolean; page: Page<Large> }
  | { view: "empty"; page: Page<Empty> }
  | { view: "extensions"; page: Page<Extension> }
  | { view: "coverage"; value: Coverage };
type Filters = { query: string; extension: string; min: number | null; max: number | null; sort: string; status: string };
type Duplicate = { groups: number; copies: number; reclaimable_bytes: number; limited: number; index_partial: boolean };

const DEFAULTS: Filters = { query: "", extension: "", min: null, max: null, sort: "size_desc", status: "" };
const VIEWS: [View, string][] = [["largest", "Крупные файлы"], ["empty", "Пустые папки"], ["coverage", "Покрытие сканирования"], ["extensions", "Распределение"]];
const STATUS: Record<EmptyStatus, string> = {
  empty: "Подтверждённо пустая", empty_tree: "Только пустые подпапки",
  access_denied: "Доступ запрещён", partial: "Данные неполны", changed: "Изменилась после индексации",
};
const REASON: Record<Reason, string> = {
  policy: "Исключено по правилам", reparse: "Точки повторной обработки", cloud: "Offline / облачные заглушки",
  access: "Отказ в доступе", read: "Ошибка чтения", metadata: "Ошибка метаданных", budget: "Достигнут предел индекса",
};
const INDEX_STATE = { complete: "Полный в рамках правил", partial: "Частичный", stale: "Устарел" };
const date = (ms: number | null | undefined) => ms == null ? "Н/Д" : new Date(ms).toLocaleString("ru-RU");
const errorText = (error: unknown) => typeof error === "object" && error && "message" in error ? String(error.message) : String(error);
const number = (value: number) => value.toLocaleString("ru-RU");

export function StorageInsights({ scan, folder, attempt, reveal, locate, inspect }: {
  scan: ScanResult | null; folder: string; attempt: ScanAttempt | null;
  reveal: (path: string) => Promise<void>; locate: (path: string) => void; inspect: (file: ToolFile) => void;
}) {
  const [view, setView] = useState<View>("largest");
  const [useFolder, setUseFolder] = useState(false);
  const [draft, setDraft] = useState(DEFAULTS);
  const [filter, setFilter] = useState(DEFAULTS);
  const [offset, setOffset] = useState(0);
  const [preset, setPreset] = useState<Preset>("0");
  const [minText, setMinText] = useState("");
  const [maxText, setMaxText] = useState("");
  const [result, setResult] = useState<Result>();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [exporting, setExporting] = useState(false);
  const [checking, setChecking] = useState<string | null>(null);
  const [verified, setVerified] = useState<Record<string, Empty>>({});
  const [duplicate, setDuplicate] = useState<Duplicate | null>(null);
  const scanId = scan?.scan_id;
  const scope = view === "coverage" || !useFolder ? "" : folder;

  useEffect(() => {
    if (scanId == null) return;
    const pendingPage = new AbortController();
    setPending(true);
    setResult(undefined);
    setError("");
    const request = invoke<Result>("storage_insights_page", { scanId, view, filter: { ...filter, folder: scope, offset } });
    void settleStoragePage(request, pendingPage.signal).then(reply => {
      if (!reply || pendingPage.signal.aborted) return;
      if ("data" in reply) setResult(reply.data);
      else setError(errorText(reply.error));
      setPending(false);
    });
    return () => pendingPage.abort();
  }, [scanId, view, filter, offset, scope]);

  useEffect(() => {
    if (scanId == null || view !== "extensions") return;
    let active = true;
    void invoke<Duplicate | null>("storage_duplicate_summary", { scanId })
      .then(value => { if (active) setDuplicate(value); }).catch(() => {});
    return () => { active = false; };
  }, [scanId, view]);

  function changeView(next: View) {
    if (view === next) return;
    setView(next);
    setOffset(0);
    setDraft(DEFAULTS);
    setFilter(DEFAULTS);
    setPreset("0");
    setError("");
    setNotice("");
    setResult(undefined);
  }

  function apply() {
    const bounds = sizeBounds(preset, minText, maxText);
    if (view === "largest" && !bounds) {
      setError("Укажите допустимый диапазон в МиБ.");
      return;
    }
    setOffset(0);
    setFilter(view === "largest" ? { ...draft, ...bounds } : draft);
  }

  async function recheck(id: string) {
    setChecking(id);
    setError("");
    try {
      const value = await invoke<Empty>("storage_insights_recheck", { scanId, id });
      setVerified(previous => ({ ...previous, [id]: value }));
    } catch (error) { setError(errorText(error)); }
    finally { setChecking(null); }
  }

  async function save() {
    setExporting(true);
    setNotice("");
    try {
      const path = await csvExport("storage_insights_export", { scanId, view, filter: { ...filter, folder: scope, offset: 0 } });
      if (path) setNotice(path);
    } catch (error) { setError(errorText(error)); }
    finally { setExporting(false); }
  }

  const current = result?.view === view ? result : undefined;
  const total = current?.view === "coverage" ? current.value.page.total : current?.page.total;
  return <section className="nexus-panel avs-tool-panel" aria-label="Аналитика накопителей">
    <div className="avs-workspace-tabs" role="group" aria-label="Инструменты аналитики">
      {VIEWS.map(([key, label]) => <button type="button" key={key} aria-pressed={view === key} onClick={() => changeView(key)}>{label}</button>)}
    </div>
    {attempt && view === "coverage" && <div className="avs-tool-warning" role="status">
      {attempt.status === "cancelled" ? "Последняя попытка отменена" : "Последняя попытка завершилась ошибкой"} · {attempt.target}
      <p>{date(attempt.started)} → {date(attempt.ended)} · {number(attempt.ended - attempt.started)} мс</p>
      {attempt.detail && <p>{attempt.detail}</p>}
      {scan && <p>Ниже показан предыдущий сохранённый снимок.</p>}
    </div>}
    {scanId == null && <p className="nexus-empty">Откройте «Дерево и файлы» и просканируйте том или папку для аналитики.</p>}
    {scanId != null && <>
      <header>
        <div>
          <strong>{VIEWS.find(([key]) => key === view)?.[1]}</strong>
          <p title={scan?.target_path}>{scan?.target_path}</p>
        </div>
        <button type="button" className="nexus-button" onClick={() => void save()} disabled={!current || exporting}>Экспорт CSV</button>
      </header>
      {!!folder && view !== "coverage" && <label className="avs-tool-actions">
        <input type="checkbox" checked={useFolder} onChange={event => { setUseFolder(event.target.checked); setOffset(0); }} />
        Только папка, открытая в дереве
      </label>}
      {(view === "largest" || view === "empty") && <form className="avs-tool-actions" onSubmit={event => { event.preventDefault(); apply(); }}>
        <input aria-label="Поиск по пути" placeholder="Имя или путь" maxLength={170} value={draft.query}
          onChange={event => setDraft({ ...draft, query: event.target.value })} />
        {view === "largest" ? <>
          <input aria-label="Расширение файла" placeholder="Расширение" maxLength={32} value={draft.extension}
            onChange={event => setDraft({ ...draft, extension: event.target.value })} />
          <select aria-label="Фильтр размера" value={preset} onChange={event => setPreset(event.target.value as Preset)}>
            <option value="0">Все размеры</option><option value="100">Более 100 МиБ</option>
            <option value="500">Более 500 МиБ</option><option value="1024">Более 1 ГиБ</option>
            <option value="5120">Более 5 ГиБ</option><option value="range">Свой диапазон</option>
          </select>
          {preset === "range" && <>
            <input type="number" min="0" step="any" aria-label="Размер от, МиБ" placeholder="От, МиБ" value={minText} onChange={event => setMinText(event.target.value)} />
            <input type="number" min="0" step="any" aria-label="Размер до, МиБ" placeholder="До, МиБ" value={maxText} onChange={event => setMaxText(event.target.value)} />
          </>}
          <select aria-label="Сортировка крупных файлов" value={draft.sort} onChange={event => setDraft({ ...draft, sort: event.target.value })}>
            <option value="size_desc">Крупнее сначала</option><option value="size_asc">Меньше сначала</option>
            <option value="modified">По изменению</option><option value="path">По пути</option>
          </select>
        </> : <select aria-label="Статус пустой папки" value={draft.status} onChange={event => setDraft({ ...draft, status: event.target.value })}>
          <option value="">Все статусы снимка</option>
          {(["empty", "empty_tree", "access_denied", "partial", "changed"] as const).map(key => <option key={key} value={key}>{STATUS[key]}</option>)}
        </select>}
        <button type="submit" className="nexus-button">Применить</button>
      </form>}
      <Running kind="storage_insights" /><Running kind="storage_export" />
      {pending && <p role="status">Читаем снимок индекса…</p>}
      {current?.view === "largest" && <>
        {current.partial && <p role="status">Крупнейшие файлы среди обследованных объектов в частичном индексе.</p>}
        <p title={current.scope_path}>Доля от {formatBytes(current.scope_bytes)} логических данных области. Hard links могут указывать на общие данные.</p>
        <div className="avs-file-table"><table><thead><tr><th>Файл и путь</th><th>Размер / доля</th><th>На диске</th><th>Изменён</th><th>Действия</th></tr></thead>
          <tbody>{current.page.rows.map(row => <tr key={row.id}>
            <td title={row.path}><strong>{row.name}</strong><br /><small>{row.path}</small><br /><small>{row.extension ? "." + row.extension : "Без расширения"}</small></td>
            <td>{formatBytes(row.bytes)}{current.scope_bytes > 0 && <><br />{(100 * row.bytes / current.scope_bytes).toLocaleString("ru-RU", { maximumFractionDigits: 2 })}%</>}</td>
            <td>{row.allocated == null ? "Н/Д" : formatBytes(row.allocated)}{row.links != null && row.links > 1 && <><br />{row.links} ссылок</>}</td>
            <td>{date(row.modified_ms)}</td>
            <td><div className="avs-tool-actions"><button type="button" className="nexus-button" onClick={() => inspect(row)}>Свойства</button>
              <button type="button" className="nexus-button" onClick={() => locate(row.path)}>В дереве</button>
              <button type="button" className="nexus-button" onClick={() => void reveal(row.path)}>Проводник</button></div></td>
          </tr>)}</tbody></table></div>
      </>}
      {current?.view === "empty" && <>
        <p>Статус относится к моменту сканирования. Перепроверка читает папку повторно. CSV включает последние проверки в этом снимке.</p>
        <div className="avs-file-table"><table><thead><tr><th>Папка</th><th>Изменена</th><th>Статус</th><th>Действия</th></tr></thead>
          <tbody>{current.page.rows.map(row => {
            const live = verified[row.id];
            return <tr key={row.id}><td title={row.path}>{row.path}</td><td>{date(live?.modified_ms ?? row.modified_ms)}</td>
              <td>{STATUS[live?.status ?? row.status]}{live && <small> · проверено</small>}</td>
              <td><div className="avs-tool-actions">
                <button type="button" className="nexus-button" disabled={checking !== null} onClick={() => void recheck(row.id)}>Перепроверить</button>
                <button type="button" className="nexus-button" onClick={() => void reveal(row.path)}>Расположение</button>
              </div></td></tr>;
          })}</tbody></table></div>
      </>}
      {current?.view === "coverage" && <CoverageView value={current.value} />}
      {current?.view === "extensions" && <>
        <p>Категории всего снимка</p>
        <div className="avs-tool-actions">{scan?.category_sizes.filter(([, bytes]) => bytes > 0).map(([name, bytes]) => <span key={name}>{name} · {formatBytes(bytes)}</span>)}</div>
        <p>{duplicate ? "Дубликаты по всему снимку · " + number(duplicate.groups) + " групп · " + number(duplicate.copies) +
          " файлов · " + formatBytes(duplicate.reclaimable_bytes) + " потенциального логического объёма" +
          (duplicate.limited || duplicate.index_partial ? " · частичный результат" : "") :
          "Сводка дубликатов появится после поиска на этом снимке."}</p>
        <div className="avs-file-table"><table><thead><tr><th>Расширение</th><th>Файлов</th><th>Логический размер</th></tr></thead>
          <tbody>{current.page.rows.map(row => <tr key={row.extension}>
            <td>{row.extension ? "." + row.extension : "Без расширения"}</td><td>{number(row.files)}</td><td>{formatBytes(row.bytes)}</td>
          </tr>)}</tbody></table></div>
      </>}
      {total === 0 && <p className="nexus-empty">{view === "coverage" ? "В снимке нет примеров пропусков." : "Подходящих записей нет."}</p>}
      {total != null && total > 32 && <Pagination offset={offset} pageSize={32} total={total} change={setOffset} />}
    </>}
    {error && <p className="nexus-message nexus-message--error" role="alert">{error}</p>}
    {notice && <p role="status">Отчёт сохранён · {notice}</p>}
  </section>;
}

function CoverageView({ value }: { value: Coverage }) {
  const excluded = value.counts.slice(0,3).reduce((sum, [, count]) => sum + count, 0);
  const skipped = value.counts.slice(3).reduce((sum, [, count]) => sum + count, 0);
  return <>
    <p><strong>{INDEX_STATE[value.state]}</strong>{value.state === "stale" && value.partial && " · исходный снимок частичный"}</p>
    <p>{date(value.started_ms)} → {date(value.ended_ms)} · {number(value.elapsed_ms)} мс · возраст {number(Math.floor(value.age_ms / 60000))} мин.</p>
    <p>{number(value.files)} файлов · {number(value.folders)} папок · {formatBytes(value.bytes)} логических данных</p>
    <p>{number(excluded)} исключено политикой · {number(skipped)} пропущено из-за ошибок</p>
    <div className="avs-tool-actions">{value.counts.map(([reason, count]) => <span key={reason}>{REASON[reason]} · {number(count)}</span>)}</div>
    {value.page.total > 0 && <p>Примеры путей · до 512 на причину</p>}
    <div className="avs-file-table"><table><thead><tr><th>Путь</th><th>Причина</th></tr></thead>
      <tbody>{value.page.rows.map(([path, reason], index) => <tr key={index}><td title={path}>{path}</td><td>{REASON[reason]}</td></tr>)}</tbody></table></div>
  </>;
}

