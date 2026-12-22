import { useEffect, useRef, useState, type FormEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Copy, Download, Fingerprint, FolderOpen, Image, X } from "lucide-react";
import { useCoreOperations } from "../../hooks/useCoreOperations";
import { isActive, message, operationLabels, type OperationKind } from "../../lib/auroraCore";
import { copyTextToClipboard, formatBytes } from "../../lib/studio";
import "./StorageIntelligence.css";

export interface ToolFile { id: string; path: string; name: string }
interface FileRow extends ToolFile { size: number; modified: number | null }
interface DuplicateGroup {
  key: number; copies: number; size: number; reclaimable_bytes: number;
  sha256: string; representative: FileRow;
}
type Sort = "reclaimable" | "size" | "copies";
type ExportKind = "duplicates" | "hashes" | "similar_images";
interface Summary {
  result_id: string; scan_id: number; index_partial: boolean; indexed_files: number; candidates: number;
  hard_links: number; groups: number; copies: number; reclaimable_bytes: number;
  read_bytes: number; elapsed_ms: number; limited: number;
  skipped: { missing: number; access: number; busy: number; unsafe_path: number; changed: number; other: number };
}
interface GroupPage { total: number; groups: DuplicateGroup[] }
interface HashRow {
  id: string; path: string; file: FileRow | null; sha256: string | null;
  expected_match: boolean | null; error: { message: string } | null;
}
interface HashBatch { result_id: string; rows: HashRow[]; bytes_read: number; elapsed_ms: number }

const samePath = (a: ToolFile, b: ToolFile) => a.id === b.id;
const number = new Intl.NumberFormat("ru-RU");
const date = new Intl.DateTimeFormat("ru-RU", { dateStyle: "short", timeStyle: "short" });

export function Running({ kind }: { kind: OperationKind }) {
  const { items } = useCoreOperations();
  const active = items.find(operation => operation.kind === kind && isActive(operation.status));
  const [error, setError] = useState("");
  if (!active) return null;
  return <div className="avs-tool-running" role="status">
    <span>{active.stage ?? operationLabels[active.status]}</span>
    {active.progress != null && <progress max={100} value={active.progress} />}
    {active.can_cancel && active.status !== "cancelling" && <button type="button" className="nexus-button" onClick={() => {
      void invoke("core_cancel_operation", { id: active.id }).catch(error => setError(message(error)));
    }}>Отменить</button>}
    {error && <small>{error}</small>}
  </div>;
}

export function ExportButton({ kind, resultId }: { kind: ExportKind; resultId: string }) {
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState("");
  const [failed, setFailed] = useState(false);
  async function save() {
    setBusy(true);
    setNotice("");
    setFailed(false);
    try {
      const directory = await invoke<string | null>("archive_pick_folder", { title: "Сохранить CSV с путями файлов" });
      if (!directory) return;
      setNotice(await invoke<string>("storage_export_results", { kind, resultId, directory }));
    } catch (error) {
      setFailed(true);
      setNotice(message(error));
    } finally { setBusy(false); }
  }
  return <div className="avs-tool-export">
    <button type="button" className="nexus-button" disabled={busy} onClick={() => void save()}>
      <Download size={14} /> Экспорт CSV
    </button>
    {busy && <Running kind="storage_export" />}
    {notice && <span title={notice} role={failed ? "alert" : "status"}>{notice}</span>}
  </div>;
}

const skipLabels: ReadonlyArray<[keyof Summary["skipped"], string]> = [
  ["missing", "отсутствуют"], ["access", "нет доступа"], ["busy", "заняты"], ["unsafe_path", "ссылки или облачные заглушки"],
  ["changed", "изменились"], ["other", "прочие ошибки"],
];

export function StorageDuplicateFinder({ scanId, target, reveal, addToHash, compare }: {
  scanId?: number; target: string;
  reveal: (path: string) => Promise<void>; addToHash: (file: ToolFile) => void; compare: (file: ToolFile) => void;
}) {
  const [last, setLast] = useState<Summary | null>(null);
  const [page, setPage] = useState<GroupPage | null>(null);
  const [offset, setOffset] = useState(0);
  const [sort, setSort] = useState<Sort>("reclaimable");
  const [draft, setDraft] = useState("");
  const [query, setQuery] = useState("");
  const [group, setGroup] = useState<DuplicateGroup | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const current = scanId !== undefined && last?.scan_id === scanId ? last : null;
  const resultId = current?.result_id;
  const active = useCoreOperations().items.some(operation => operation.kind === "storage_duplicates" && isActive(operation.status));

  useEffect(() => {
    if (scanId === undefined || active) return;
    let stale = false;
    void invoke<Summary | null>("storage_duplicate_summary", { scanId })
      .then(value => { if (!stale && value) setLast(value); })
      .catch(cause => { if (!stale) setError(message(cause)); });
    return () => { stale = true; };
  }, [scanId, active]);

  useEffect(() => {
    setPage(null);
    setGroup(null);
    setError("");
    if (!resultId) return;
    let stale = false;
    void invoke<GroupPage>("storage_duplicate_page", { resultId, query, sort, offset })
      .then(value => { if (!stale) setPage(value); })
      .catch(cause => { if (!stale) setError(message(cause)); });
    return () => { stale = true; };
  }, [resultId, query, sort, offset]);

  async function find() {
    if (scanId === undefined || busy) return;
    setBusy(true);
    setError("");
    try {
      const result = await invoke<Summary>("storage_find_duplicates", { scanId });
      setOffset(0);
      setLast(result);
    } catch (cause) { setError(message(cause)); }
    finally { setBusy(false); }
  }

  function search(event: FormEvent) {
    event.preventDefault();
    setOffset(0);
    setQuery(draft);
  }

  return <section className="nexus-panel avs-tool-panel" aria-label="Точные дубликаты">
    <header>
      <div><h2>Точные дубликаты</h2>{target && <small title={target}>{target}</small>}</div>
      <div className="avs-tool-actions">
        {resultId && current.groups > 0 && <ExportButton key={resultId} kind="duplicates" resultId={resultId} />}
        <button type="button" className="nexus-button nexus-button--primary" onClick={() => void find()} disabled={scanId === undefined || busy || active}>
          <Fingerprint size={15} /> Найти дубликаты
        </button>
      </div>
    </header>
    <Running kind="storage_duplicates" />
    {error && <p className="nexus-message nexus-message--error" role="alert">{error}</p>}
    {scanId === undefined && <p className="nexus-empty">Просканируйте том или папку, чтобы получить список файлов.</p>}
    {current && <>
      <div className="avs-tool-metrics">
        {[[number.format(current.groups), "Группы"], [number.format(current.copies), "Физические копии"],
          [formatBytes(current.reclaimable_bytes), "Оценка освобождения"], [formatBytes(current.read_bytes), "Прочитано"]].map(([value, label]) =>
            <div key={label}><b>{value}</b><small>{label}</small></div>)}
      </div>
      <p className="avs-tool-muted">
        {number.format(current.indexed_files)} файлов в снимке · {number.format(current.candidates)} кандидатов · {number.format(current.elapsed_ms)} мс
        {current.hard_links > 0 && ` · ${number.format(current.hard_links)} повторных hard links пропущено`}
      </p>
      {(current.index_partial || current.limited > 0 || Object.values(current.skipped).some(Boolean)) && <p className="avs-tool-warning" role="status">
        Частичный результат{current.index_partial && " · есть пропуски в исходном снимке"}
        {current.limited > 0 && ` · ${number.format(current.limited)} исключено лимитом`}
        {skipLabels.map(([key, label]) => current.skipped[key] > 0 && ` · ${number.format(current.skipped[key])} ${label}`)}
      </p>}
      <form className="avs-tool-filters" onSubmit={search}>
        <input aria-label="Фильтр групп по пути" placeholder="Имя или путь файла" value={draft} maxLength={120} onChange={event => setDraft(event.target.value)} />
        <button className="nexus-button" type="submit">Найти по пути</button>
        <select aria-label="Сортировка групп" value={sort} onChange={event => { setOffset(0); setSort(event.target.value as Sort); }}>
          <option value="reclaimable">По оценке освобождения</option><option value="size">По размеру</option><option value="copies">По числу копий</option>
        </select>
      </form>
      <div className="avs-tool-split">
        <div className="avs-tool-results">
          {page?.groups.map(item => <button type="button" key={item.key} aria-pressed={group?.key === item.key} onClick={() => setGroup(item)} className="avs-tool-group">
            <span><b>{item.representative.name}</b><small title={item.representative.path}>{item.representative.path}</small></span>
            <span><b>{number.format(item.copies)} коп.</b><small>{formatBytes(item.size)} на файл</small></span>
          </button>)}
          {page?.total === 0 && <p className="nexus-empty">{query ? "По этому пути групп нет." : "Точные дубликаты в проверенных файлах отсутствуют."}</p>}
          {page && page.total > 30 && <Pagination offset={offset} pageSize={30} total={page.total} change={setOffset} />}
        </div>
        {group && resultId && scanId !== undefined &&
          <DuplicateMembers key={resultId + "/" + group.key} resultId={resultId} group={group} reveal={reveal} addToHash={addToHash} compare={compare} />}
      </div>
    </>}
  </section>;
}

export function Pagination({ offset, pageSize, total, change }: {
  offset: number; pageSize: number; total: number; change: (offset: number) => void;
}) {
  return <div className="avs-tool-actions">
    <button className="nexus-button" type="button" disabled={offset === 0} onClick={() => change(offset - pageSize)}>Назад</button>
    <small>{offset + 1}–{Math.min(offset + pageSize, total)} из {total}</small>
    <button className="nexus-button" type="button" disabled={offset + pageSize >= total} onClick={() => change(offset + pageSize)}>Далее</button>
  </div>;
}

function DuplicateMembers({ resultId, group, reveal, addToHash, compare }: {
  resultId: string; group: DuplicateGroup;
  reveal: (path: string) => Promise<void>; addToHash: (file: ToolFile) => void; compare: (file: ToolFile) => void;
}) {
  const [offset, setOffset] = useState(0);
  const [rows, setRows] = useState<FileRow[]>([]);
  const [error, setError] = useState("");
  const [preview, setPreview] = useState<{ name: string; data: string } | null>(null);
  const request = useRef(0);
  useEffect(() => {
    setRows([]);
    setPreview(null);
    setError("");
    let stale = false;
    void invoke<FileRow[]>("storage_duplicate_members", { resultId, key: group.key, offset })
      .then(value => { if (!stale) setRows(value); })
      .catch(cause => { if (!stale) setError(message(cause)); });
    return () => { stale = true; request.current++; };
  }, [resultId, group.key, offset]);

  async function openPreview(file: FileRow) {
    const serial = ++request.current;
    setPreview(null);
    setError("");
    try {
      const data = await invoke<string>("storage_preview_png", { id: file.id, resultId, key: group.key });
      if (serial === request.current) setPreview({ name: file.name, data });
    } catch (cause) { if (serial === request.current) setError(message(cause)); }
  }

  return <section className="avs-tool-members" aria-label="Файлы группы">
    <h3>Файлы группы <small>· {formatBytes(group.reclaimable_bytes)} оценка освобождения</small></h3>
    <code title={group.sha256}>{group.sha256}</code>
    {error && <p role="alert" className="nexus-message nexus-message--error">{error}</p>}
    {preview && <figure>
      <img src={preview.data} alt={preview.name} onError={() => { setPreview(null); setError("Не удалось прочитать изображение."); }} />
      <button type="button" className="nexus-button" onClick={() => setPreview(null)}>Закрыть предпросмотр</button>
    </figure>}
    <ul>{rows.map(file => <li key={file.id}>
      <b>{file.name}</b>
      <small title={file.path}>{file.path}</small>
      <small>{file.modified == null ? "Дата изменения недоступна" : date.format(file.modified)}</small>
      <div className="avs-tool-actions">
        <button type="button" className="nexus-button" onClick={() => void reveal(file.path).catch(error => setError(message(error)))}><FolderOpen size={14} /> Расположение</button>
        <button type="button" className="nexus-button" onClick={() => addToHash(file)}><Fingerprint size={14} /> SHA-256</button>
        <button type="button" className="nexus-button" onClick={() => compare(file)}>Выбрать для сравнения</button>
        {/\.png$/i.test(file.name) && file.size <= 2 * 1024 * 1024 &&
          <button type="button" className="nexus-button" onClick={() => void openPreview(file)}><Image size={14} /> PNG</button>}
      </div>
    </li>)}</ul>
    {group.copies > 40 && <Pagination offset={offset} pageSize={40} total={group.copies} change={setOffset} />}
  </section>;
}

export function StorageHashInspector({ scanId, files, remove, close }: {
  scanId: number; files: ToolFile[]; remove: (id: string) => void; close: () => void;
}) {
  const [wanted, setWanted] = useState<Record<string, string>>({});
  const [batch, setBatch] = useState<HashBatch | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [copied, setCopied] = useState("");
  const active = useCoreOperations().items.some(operation => operation.kind === "storage_hash" && isActive(operation.status));
  const invalid = files.some(file => (wanted[file.id]?.trim() ?? "") !== "" && !/^[\da-f]{64}$/i.test(wanted[file.id].trim()));
  const rows = batch && files.length === batch.rows.length && files.every(file => batch.rows.some(row => row.id === file.id)) ? batch : null;
  const lastFile = files[files.length - 1];

  useEffect(() => {
    setWanted(previous => Object.fromEntries(Object.entries(previous).filter(([key]) => files.some(file => file.id === key))));
  }, [files]);

  async function calculate(event: FormEvent) {
    event.preventDefault();
    if (invalid || busy) return;
    setBusy(true);
    setError("");
    setCopied("");
    setBatch(null);
    try {
      setBatch(await invoke<HashBatch>("storage_hash_files", {
        scanId,
        input: files.map(file => ({ id: file.id, expected: wanted[file.id]?.trim() || null })),
      }));
    } catch (cause) { setError(message(cause)); }
    finally { setBusy(false); }
  }

  return <section className="nexus-panel avs-tool-panel" aria-label="Inspector SHA-256">
    <header>
      <div><h2>Inspector · SHA‑256</h2><small>Файлы · {files.length} из 32</small></div>
      <button type="button" className="nexus-button" aria-label="Закрыть Inspector SHA-256" disabled={busy} onClick={close}><X size={16} /></button>
    </header>
    <Running kind="storage_hash" />
    {error && <p role="alert" className="nexus-message nexus-message--error">{error}</p>}
    <form onSubmit={calculate}>
      <ul className="avs-tool-hash-list">{files.map(file => {
        const row = rows?.rows.find(item => item.id === file.id);
        const accepted = wanted[file.id]?.trim();
        const mismatch = row?.sha256 && accepted?.length === 64 && row.sha256 !== accepted.toLowerCase();
        return <li key={file.id} aria-current={lastFile && samePath(lastFile, file) || undefined}>
          <div>
            <label><b>{file.name}</b><small title={file.path}>{file.path}</small>
              <input aria-label={`Ожидаемый SHA-256 для ${file.name}`} placeholder="Ожидаемый SHA-256 (необязательно)"
                spellCheck={false} maxLength={66} value={wanted[file.id] ?? ""} disabled={busy}
                onChange={event => { setBatch(null); setWanted({ ...wanted, [file.id]: event.target.value }); }} />
            </label>
            {row?.sha256 && <div className="avs-tool-actions">
              <code>{row.sha256}</code>
              <button type="button" className="nexus-button" onClick={() => {
                if (row.sha256) void copyTextToClipboard(row.sha256).then(() => setCopied(file.id)).catch(error => setError(message(error)));
              }}><Copy size={14} /> {copied === file.id ? "Скопировано" : "Копировать"}</button>
            </div>}
            {row?.expected_match != null && <small className={mismatch ? "avs-tool-warning" : "avs-tool-good"}>{mismatch ? "Хеш не совпадает" : "Хеш совпадает"}</small>}
            {row?.error && <small role="alert" className="avs-tool-warning">{row.error.message}</small>}
          </div>
          <button type="button" className="nexus-button" disabled={busy} aria-label={`Убрать ${file.name} из проверки`} onClick={() => remove(file.id)}><X size={15} /></button>
        </li>;
      })}</ul>
      {invalid && <p className="avs-tool-warning">Ожидаемый SHA‑256 должен содержать 64 шестнадцатеричных символа.</p>}
      <div className="avs-tool-actions">
        <button type="submit" className="nexus-button nexus-button--primary" disabled={files.length === 0 || busy || active || invalid}>Вычислить SHA‑256</button>
        {rows && <><ExportButton key={rows.result_id} kind="hashes" resultId={rows.result_id} />
          <small>{formatBytes(rows.bytes_read)} прочитано · {number.format(rows.elapsed_ms)} мс</small></>}
      </div>
    </form>
  </section>;
}

