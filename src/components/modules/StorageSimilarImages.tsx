import { useEffect, useRef, useState, type FormEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { FolderOpen, Image, ScanSearch } from "lucide-react";
import { useCoreOperations } from "../../hooks/useCoreOperations";
import { isActive, message } from "../../lib/auroraCore";
import { formatBytes } from "../../lib/studio";
import { ExportButton, Pagination, Running, type ToolFile } from "./StorageIntelligence";

type Format = "JPEG" | "PNG" | "WEBP" | "BMP" | "GIF" | "TIFF";
type Sort = "similarity" | "size" | "count";
type Mode = "thumbnail" | "compare" | "original";
interface ImageRow extends ToolFile { width: number; height: number; size: number; distance: number; format: Format }
interface Group { key: number; count: number; representative: ImageRow; max_distance: number; total_bytes: number }
interface Page { groups: Group[]; total: number }
interface Summary {
  result_id: string; scan_id: number; scope: string; threshold: number; considered: number; processed: number; groups: number;
  limited: number; unsupported: number; oversized: number; unreadable: number; partial_index: boolean;
  elapsed_ms: number; cache_hits: number; skips: { unsafe_path: number; access: number; missing: number; busy: number; changed: number; other: number };
}
const formats: Format[] = ["JPEG", "PNG", "WEBP", "BMP", "GIF", "TIFF"];
const formatLabel = (format: Format) => format === "WEBP" ? "WebP" : format;
const describe = (file: ImageRow) => formatLabel(file.format) + " · " + file.width + " × " + file.height + " · " + formatBytes(file.size);
const score = (distance: number) => distance + "/128 бит dHash";

function Preview({ file, resultId, size, zoom = 100 }: {
  file: ImageRow; resultId: string; size: Mode; zoom?: number;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [seen, setSeen] = useState(size !== "thumbnail");
  const [data, setData] = useState("");
  const [error, setError] = useState("");
  useEffect(() => {
    if (seen || !ref.current) return;
    const observer = new IntersectionObserver(([entry]) => {
      if (entry.isIntersecting) { setSeen(true); observer.disconnect(); }
    });
    observer.observe(ref.current);
    return () => observer.disconnect();
  }, [seen]);
  useEffect(() => {
    if (!seen) return;
    let active = true;
    setData("");
    setError("");
    void invoke<string>("storage_image_preview", { resultId, id: file.id, size })
      .then(value => { if (active) setData(value); })
      .catch(cause => { if (active) setError(message(cause)); });
    return () => { active = false; };
  }, [file.id, resultId, seen, size]);
  return <div ref={ref} className={"avs-image-preview avs-image-preview--" + size}>
    {data ? <img src={data} alt={file.name} style={size === "original" ? { width: file.width * zoom / 100, maxWidth: "none" }
      : size === "compare" && zoom !== 100 ? { width: zoom + "%", maxWidth: "none" } : undefined} />
      : <span title={error}>{error || <Image size={18} aria-hidden />}</span>}
  </div>;
}

function Members({ resultId, group, reveal, metadata, compare }: {
  resultId: string; group: Group;
  reveal: (path: string) => Promise<void>; metadata: (file: ToolFile) => void; compare: (file: ToolFile) => void;
}) {
  const [offset, setOffset] = useState(0);
  const [rows, setRows] = useState<ImageRow[]>([]);
  const [chosen, setChosen] = useState<ImageRow[]>([]);
  const [error, setError] = useState("");
  const [size, setSize] = useState<"compare" | "original">("compare");
  const [zoom, setZoom] = useState(100);
  useEffect(() => {
    let active = true;
    setRows([]);
    setError("");
    void invoke<ImageRow[]>("storage_similar_members", { resultId, group: group.key, offset })
      .then(value => { if (active) setRows(value); })
      .catch(cause => { if (active) setError(message(cause)); });
    return () => { active = false; };
  }, [resultId, group.key, offset]);

  const showLocation = (path: string) => { void reveal(path).catch(cause => setError(message(cause))); };
  return <section className="avs-tool-members avs-image-members" aria-label="Изображения группы">
    <h3>Изображения группы · {group.count}</h3>
    {error && <p role="alert">{error}</p>}
    {chosen.length === 2 && <section aria-label="Сравнение изображений" className="avs-image-compare">
      <div className="avs-tool-actions">
        <button type="button" className="nexus-button" aria-pressed={size === "compare"} onClick={() => { setSize("compare"); setZoom(100); }}>Вписать</button>
        <button type="button" className="nexus-button" aria-pressed={size === "original"}
          disabled={chosen.some(file => file.width * file.height > 2_000_000)}
          title="Полное разрешение доступно до 2 мегапикселей"
          onClick={() => { setSize("original"); setZoom(100); }}>Исходное разрешение</button>
        <label>Масштаб {zoom}% <input type="range" min={50} max={250} step={25} value={zoom} onChange={event => setZoom(Number(event.target.value))} /></label>
        <button type="button" className="nexus-button" onClick={() => setChosen([])}>Закрыть сравнение</button>
      </div>
      <div className="avs-image-pair">{chosen.map(file => <figure key={file.id}>
        <Preview file={file} resultId={resultId} size={size} zoom={zoom} />
        <figcaption><strong>{file.name}</strong><small>{describe(file)}</small></figcaption>
        <div className="avs-tool-actions">
          <button type="button" className="nexus-button" onClick={() => metadata(file)}>Metadata</button>
          <button type="button" className="nexus-button" onClick={() => compare(file)}>Сравнить файлы</button>
          <button type="button" className="nexus-button" onClick={() => showLocation(file.path)}>Расположение</button>
        </div>
      </figure>)}</div>
    </section>}
    <ul>{rows.map(file => {
      const selected = chosen.some(other => other.id === file.id);
      return <li key={file.id} className="avs-image-item">
        <Preview file={file} resultId={resultId} size="thumbnail" />
        <div>
          <b>{file.name}</b>
          <small title={file.path}>{file.path}</small><small>{describe(file)} · {score(file.distance)}</small>
          <div className="avs-tool-actions">
            <button type="button" className="nexus-button" aria-pressed={selected} onClick={() =>
              setChosen(previous => selected ? previous.filter(other => other.id !== file.id) : [...previous.slice(-1), file])
            }>{selected ? "Выбрано для сравнения" : "В сравнение"}</button>
            <button type="button" className="nexus-button" onClick={() => metadata(file)}>Metadata</button>
          <button type="button" className="nexus-button" onClick={() => compare(file)}>Сравнить файлы</button>
            <button type="button" className="nexus-button" onClick={() => showLocation(file.path)}><FolderOpen size={14} /> Расположение</button>
          </div>
        </div>
      </li>;
    })}</ul>
    {group.count > 12 && <Pagination offset={offset} pageSize={12} total={group.count} change={setOffset} />}
  </section>;
}

export function StorageSimilarImages({ scanId, folder, target, reveal, metadata, compare }: {
  scanId?: number; folder: string; target: string;
  reveal: (path: string) => Promise<void>; metadata: (file: ToolFile) => void; compare: (file: ToolFile) => void;
}) {
  const [threshold, setThreshold] = useState(12);
  const [subfolder, setSubfolder] = useState(false);
  const [busy, setBusy] = useState(false);
  const [summary, setSummary] = useState<Summary | null>(null);
  const [page, setPage] = useState<Page | null>(null);
  const [error, setError] = useState("");
  const [group, setGroup] = useState<Group | null>(null);
  const [offset, setOffset] = useState(0);
  const [draft, setDraft] = useState("");
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<Sort>("similarity");
  const [format, setFormat] = useState<Format | "">("");
  const active = useCoreOperations().items.some(operation => operation.kind === "storage_similar_images" && isActive(operation.status));
  const current = summary?.scan_id === scanId ? summary : null;
  const resultId = current?.result_id;
  useEffect(() => {
    if (scanId === undefined || active) return;
    let current = true;
    void invoke<Summary | null>("storage_similar_summary", { scanId })
      .then(value => { if (current) setSummary(value); })
      .catch(cause => { if (current) setError(message(cause)); });
    return () => { current = false; };
  }, [scanId, active]);
  useEffect(() => {
    setPage(null);
    setGroup(null);
    if (!resultId) return;
    let current = true;
    void invoke<Page>("storage_similar_page", { resultId, filter: { query, format: format || null, sort, offset } })
      .then(value => { if (current) setPage(value); })
      .catch(cause => { if (current) setError(message(cause)); });
    return () => { current = false; };
  }, [resultId, query, format, sort, offset]);

  async function search(event: FormEvent) {
    event.preventDefault();
    if (scanId === undefined || busy) return;
    setBusy(true);
    setError("");
    try {
      setSummary(await invoke<Summary>("storage_similar_search", { scanId, scope: subfolder ? folder : "", threshold }));
      setOffset(0);
    } catch (cause) { setError(message(cause)); }
    finally { setBusy(false); }
  }

  const skipped = current ? current.limited + current.unreadable + current.unsupported + current.oversized
    + Object.values(current.skips).reduce((total, count) => total + count, 0) : 0;

  return <section className="nexus-panel avs-tool-panel" aria-label="Похожие изображения">
    <header><div><h2>Похожие изображения</h2><small title={target}>{target}</small></div>
      {current && current.groups > 0 && <ExportButton key={current.result_id} kind="similar_images" resultId={current.result_id} />}
    </header>
    <form className="avs-image-search avs-tool-filters" onSubmit={search}>
      <label>Область <select aria-label="Область поиска" value={subfolder && folder ? "folder" : "all"} onChange={event => setSubfolder(event.target.value === "folder")}>
        <option value="all">Весь текущий снимок</option>{folder && <option value="folder">Текущая папка дерева и её подпапки</option>}
      </select></label>
      <label>Допуск {score(threshold)} <input aria-label="Допуск dHash" type="range" min={0} max={20} value={threshold} onChange={event => setThreshold(Number(event.target.value))} /></label>
      <button className="nexus-button nexus-button--primary" disabled={active || busy || scanId === undefined}><ScanSearch size={15} /> Найти похожие</button>
    </form>
    <Running kind="storage_similar_images" />
    {scanId === undefined && <p className="nexus-empty">Выберите и просканируйте том или папку в разделе «Дерево и файлы».</p>}
    {error && <p className="nexus-message nexus-message--error" role="alert">{error}</p>}
    {current && <>
      <p>{current.processed} обработано из {current.considered} · {current.groups} групп · {skipped} пропущено · {current.elapsed_ms} мс · кеш {current.cache_hits}</p>
      <small>Допуск результата {score(current.threshold)}. Каждый файл сравнивается с представителем группы.</small>
      {(current.partial_index || skipped > 0) && <p className="avs-tool-warning" role="status">Частичный результат
        {current.partial_index && " · есть пропуски исходного индекса"}
        {current.unsupported > 0 && " · форматы " + current.unsupported}
        {current.oversized > 0 && " · размер " + current.oversized}
        {current.unreadable > 0 && " · ошибки декодирования " + current.unreadable}
        {current.limited > 0 && " · предел поиска " + current.limited}
        {current.skips.access > 0 && " · нет доступа " + current.skips.access}
        {current.skips.changed > 0 && " · изменились " + current.skips.changed}
        {current.skips.unsafe_path > 0 && " · ссылки или заглушки " + current.skips.unsafe_path}
        {current.skips.busy > 0 && " · заняты " + current.skips.busy}
        {current.skips.missing > 0 && " · отсутствуют " + current.skips.missing}
        {current.skips.other > 0 && " · прочие " + current.skips.other}
      </p>}
      <form className="avs-tool-filters" onSubmit={event => { event.preventDefault(); setOffset(0); setQuery(draft); }}>
        <input aria-label="Фильтр изображений по пути" value={draft} maxLength={120} onChange={event => setDraft(event.target.value)} />
        <button type="submit" className="nexus-button">Поиск по пути</button>
        <select aria-label="Формат" value={format} onChange={event => { setFormat(event.target.value as Format | ""); setOffset(0); }}>
          <option value="">Все форматы</option>{formats.map(format => <option value={format} key={format}>{formatLabel(format)}</option>)}
        </select>
        <select aria-label="Сортировка" value={sort} onChange={event => { setSort(event.target.value as Sort); setOffset(0); }}>
          <option value="similarity">По сходству</option><option value="size">По общему размеру</option><option value="count">По числу изображений</option>
        </select>
      </form>
      {page?.total === 0 && <p className="nexus-empty">{query || format ? "Группы по фильтру отсутствуют." : "Похожие изображения в проверенной области не найдены."}</p>}
      <div className="avs-tool-split">
        <div className="avs-tool-results">{page?.groups.map(item => <button type="button" className="avs-tool-group" key={item.key} aria-pressed={group?.key === item.key} onClick={() => setGroup(item)}>
          <span><b>{item.representative.name}</b><small title={item.representative.path}>{item.representative.path}</small></span>
          <span><b>{item.count} изображ.</b><small>до {score(item.max_distance)} · {formatBytes(item.total_bytes)}</small></span>
        </button>)}
        {page && page.total > 16 && <Pagination offset={offset} pageSize={16} total={page.total} change={setOffset} />}</div>
        {group && resultId && <Members key={resultId + "/" + group.key} resultId={resultId} group={group} reveal={reveal} metadata={metadata} compare={compare} />}
      </div>
    </>}
  </section>;
}

