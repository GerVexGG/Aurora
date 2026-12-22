import { invoke } from "@tauri-apps/api/core";
import { AppWindow, Box, RefreshCw } from "lucide-react";
import { useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import type { NexusController } from "../../hooks/useNexusController";
import { useCoreOperations } from "../../hooks/useCoreOperations";
import { applications, kinds, shownDate, type Application, type Filter, type Inventory, type Sort } from "../../lib/appManager";
import { isActive, message, type ReportFormat } from "../../lib/auroraCore";
import { copyTextToClipboard, formatBytes } from "../../lib/studio";
import { AppInspector } from "./AppInspector";
import { AppSnapshots } from "./AppSnapshots";
import "./AppManager.css";

const filters: Record<Filter, string> = {
  all: "Все приложения", desktop: "Win32 и MSI", packages: "Microsoft Store / MSIX",
  user: "Текущий пользователь", system: "Системные и вспомогательные", large: "От 1 ГиБ",
  recent: "Последние 30 дней", incomplete: "Неполные сведения",
};
const rowHeight = 48;
const empty: Application[] = [];

export function AppManager({ c }: { c: NexusController }) {
  const [inventory, setInventory] = useState<Inventory>();
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<Filter>("all");
  const [sort, setSort] = useState<Sort>("name");
  const [descending, setDescending] = useState(false);
  const [selected, setSelected] = useState<string | undefined>(c.appDestination);
  useEffect(()=>{if(c.appDestination)setSelected(c.appDestination);},[c.appDestination]);
  const [mode, setMode] = useState<"list" | "snapshots">("list");
  const [error, setError] = useState("");
  const [note, setNote] = useState("");
  const [format, setFormat] = useState<ReportFormat>("csv");
  const [exporting, setExporting] = useState(false);
  const [loading, setLoading] = useState(true);
  const generation = useRef(0);
  const { items } = useCoreOperations();
  const running = items.filter((item) => item.module === "apps" && isActive(item.status));
  const inventoryActive = running.some((item) => item.kind === "apps_inventory");
  const snapshotWasRunning = useRef(false);

  useEffect(() => {
    const current = ++generation.current;
    void invoke<Inventory | null>("apps_cached").then((cached) => {
      if (generation.current !== current) return undefined;
      return cached ?? invoke<Inventory>("apps_inventory");
    }).then((next) => {
      if (next && generation.current === current) setInventory(next);
    }).catch((error) => {
      if (generation.current === current) setError(message(error));
    }).finally(() => {
      if (generation.current === current) setLoading(false);
    });
    return () => { generation.current++; };
  }, []);
  useEffect(() => {
    if (snapshotWasRunning.current && !inventoryActive) {
      const current = generation.current;
      void invoke<Inventory | null>("apps_cached").then((value) => {
        if (generation.current === current && value) setInventory(value);
      }).catch(() => undefined);
    }
    snapshotWasRunning.current = inventoryActive;
  }, [inventoryActive]);

  async function refresh() {
    const current = ++generation.current;
    setLoading(true);
    setError("");
    try {
      const next = await invoke<Inventory>("apps_inventory");
      if (generation.current === current) setInventory(next);
    } catch (error) {
      if (generation.current === current) setError(message(error));
    } finally {
      if (generation.current === current) setLoading(false);
    }
  }
  async function exportApps(id?: string) {
    if (!inventory) return;
    const current = generation.current;
    setExporting(true);
    setError("");
    setNote("");
    try {
      const directory = await invoke<string | null>("archive_pick_folder", { title: "Папка отчёта приложений" });
      if (!directory || current !== generation.current) return;
      const path = await invoke<string>("apps_export", { revision: inventory.revision, id: id ?? null, directory, format });
      if (current === generation.current) setNote("Отчёт сохранён · " + path);
    } catch (error) {
      if (current === generation.current) setError(message(error));
    } finally {
      setExporting(false);
    }
  }

  const deferred = useDeferredValue(query);
  const rows = inventory?.entries ?? empty;
  const shown = useMemo(() => applications(rows, deferred, filter, sort, descending), [rows, deferred, filter, sort, descending]);
  const currentApp = rows.find((row) => row.id === selected);
  const changeSort = (key: Sort) => {
    setDescending(sort === key ? !descending : key !== "name");
    setSort(key);
  };

  return <section className="apps-page">
    <header className="apps-heading">
      <span className="apps-heading-icon"><AppWindow size={24} /></span>
      <div><h1>Диспетчер приложений</h1><p>Установленные программы Windows, пакеты и сведения об установке</p></div>
    </header>
    <div className="nexus-panel apps-toolbar">
      <div className="apps-actions" aria-label="Представление">
        <button type="button" className="nexus-button" aria-pressed={mode === "list"} onClick={() => setMode("list")}>Приложения</button>
        <button type="button" className="nexus-button" aria-pressed={mode === "snapshots"} onClick={() => setMode("snapshots")}>Снимки</button>
      </div>
      <button type="button" className="nexus-button" disabled={loading || inventoryActive || exporting} onClick={() => void refresh()}><RefreshCw size={14} /> Обновить список</button>
      {inventory && <span className="apps-muted" role="status">{rows.length.toLocaleString("ru-RU")} записей · показано {shown.length.toLocaleString("ru-RU")}</span>}
    </div>
    {running.length > 0 && <div className="nexus-panel apps-toolbar" aria-label="Операции приложений">
      {running.map((item) => <div className="apps-actions" key={item.id}>
        <span>{item.title} · {item.stage}</span>
        {item.progress !== null && <progress max={100} value={item.progress} aria-label={item.title} />}
        {item.can_cancel && item.status !== "cancelling" && <button type="button" className="nexus-button" onClick={() => {
          void invoke("core_cancel_operation", { id: item.id }).catch((error) => setError(message(error)));
        }}>Отменить</button>}
      </div>)}
    </div>}
    {error && <p role="alert" className="nexus-message nexus-message--error">{error}</p>}
    {note && <p role="status" className="apps-note">{note}</p>}
    {inventory?.warnings.map((warning) => <p key={warning} className="apps-muted">{warning}</p>)}
    {!!inventory?.skipped && <p className="apps-muted">Пропущено регистраций без доступного названия или метаданных · {inventory.skipped}</p>}
    {mode === "snapshots" ? <AppSnapshots revision={inventory?.revision} busy={running.some((item) => item.kind === "apps_snapshot")} /> : <>
      <div className="nexus-panel apps-toolbar">
        <input className="apps-input apps-search" aria-label="Поиск приложений" placeholder="Название, издатель или версия" value={query} onChange={(event) => setQuery(event.target.value)} />
        <select className="nexus-button" aria-label="Фильтр приложений" value={filter} onChange={(event) => setFilter(event.target.value as Filter)}>
          {Object.entries(filters).map(([key, label]) => <option key={key} value={key}>{label}</option>)}
        </select>
        <div className="apps-actions">
          <select className="nexus-button" aria-label="Формат списка" value={format} onChange={(event) => setFormat(event.target.value as ReportFormat)}>
            <option value="csv">CSV</option><option value="json">JSON</option><option value="html">HTML</option>
          </select>
          <button type="button" className="nexus-button" disabled={!inventory || exporting} onClick={() => void exportApps()}>Экспорт списка</button>
        </div>
      </div>
      <div className="apps-workspace" data-selected={Boolean(currentApp)}>
        <div className="nexus-panel apps-table" role="table" aria-label="Установленные приложения" aria-rowcount={shown.length + 1}>
          <div className="apps-columns apps-table-head" role="row">
            {([["name", "Приложение"], ["size", "Размер"], ["date", "Дата"]] as const).map(([key, label]) =>
              <div role="columnheader" aria-sort={sort === key ? (descending ? "descending" : "ascending") : "none"} key={key}>
                <button type="button" onClick={() => changeSort(key)}>{label}{sort === key ? descending ? " ↓" : " ↑" : ""}</button>
              </div>)}
          </div>
          {loading && !inventory ? <p className="apps-empty" role="status">Чтение сведений Windows…</p> : shown.length > 0 && inventory
            ? <ApplicationList key={inventory.revision} rows={shown} revision={inventory.revision} selected={selected} onSelect={setSelected} />
            : <p className="apps-empty">{inventory ? "По текущему фильтру приложений нет." : "Список приложений пока недоступен."}</p>}
        </div>
        {currentApp && inventory && <AppInspector key={inventory.revision + "/" + currentApp.id} app={currentApp} revision={inventory.revision} c={c}
          onClose={() => setSelected(undefined)} onExport={() => void exportApps(currentApp.id)} exportDisabled={exporting}
          copy={(text) => { void copyTextToClipboard(text).then(() => setNote("Сведения скопированы.")).catch((error) => setError(message(error))); }} />}
      </div>
    </>}
  </section>;
}

function ApplicationList({ rows, revision, selected, onSelect }: {
  rows: Application[]; revision: string; selected: string | undefined; onSelect: (id: string) => void;
}) {
  const scroll = useRef<HTMLDivElement>(null);
  const [top, setTop] = useState(0);
  const [height, setHeight] = useState(400);
  const [icons, setIcons] = useState(new Map<string, string | null>());
  const [loading, setLoading] = useState(false);
  const first = Math.max(0, Math.floor(top / rowHeight) - 3);
  const last = Math.min(rows.length, Math.ceil((top + height) / rowHeight) + 3);
  const visible = useMemo(() => rows.slice(first, last), [rows, first, last]);

  useEffect(() => {
    const node = scroll.current;
    if (!node) return;
    const resize = new ResizeObserver(() => setHeight(node.clientHeight));
    setHeight(node.clientHeight);
    resize.observe(node);
    return () => resize.disconnect();
  }, []);
  useEffect(() => {
    if (scroll.current) scroll.current.scrollTop = 0;
    setTop(0);
  }, [rows]);

  useEffect(() => {
    if (loading) return;
    const ids = visible.filter((app) => !icons.has(app.id)).slice(0, 24).map((app) => app.id);
    if (!ids.length) return;
    setLoading(true);
    void invoke<Record<string, string | null>>("apps_icons", { revision, ids }).then((result) => {
      setIcons((previous) => new Map([...previous, ...Object.entries(result)].slice(-256)));
    }).catch(() => {
      setIcons((previous) => new Map([...previous, ...ids.map((id) => [id, null] as const)].slice(-256)));
    }).finally(() => setLoading(false));
  }, [visible, icons, revision, loading]);

  const move = (index: number) => {
    const next = rows[index];
    const node = scroll.current;
    if (!next || !node) return;
    if (index * rowHeight < node.scrollTop) node.scrollTop = index * rowHeight;
    const end = (index + 1) * rowHeight;
    if (end > node.scrollTop + node.clientHeight) node.scrollTop = end - node.clientHeight;
    onSelect(next.id);
  };
  return <div ref={scroll} className="apps-scroll" role="rowgroup" aria-label="Строки приложений" tabIndex={0} onScroll={(event) => setTop(event.currentTarget.scrollTop)}
    onKeyDown={(event) => {
      if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
      event.preventDefault();
      const index = rows.findIndex((row) => row.id === selected);
      move(event.key === "Home" ? 0 : event.key === "End" ? rows.length - 1 : index < 0 ? 0 :
        Math.min(rows.length - 1, Math.max(0, index + (event.key === "ArrowDown" ? 1 : -1))));
    }}>
    <div className="apps-rows" style={{ height: rows.length * rowHeight }}>
      {visible.map((app, index) => <div key={app.id} aria-rowindex={first + index + 2} role="row" data-selected={selected === app.id}
        className="apps-columns apps-row" style={{ top: (first + index) * rowHeight, height: rowHeight }}>
        <div role="cell" className="apps-name-cell">
          <button type="button" aria-pressed={selected === app.id} onClick={() => onSelect(app.id)} title={app.name}>
            <span className="apps-row-icon">{icons.get(app.id) ? <img alt="" src={"data:image/png;base64," + icons.get(app.id)} /> : <Box size={17} />}</span>
            <span><strong>{app.name}</strong><small>{[kinds[app.kind], app.publisher, app.version].filter(Boolean).join(" · ")}</small></span>
          </button>
        </div>
        <div role="cell" className="apps-numeric">{app.bytes === null ? "Н/Д" : formatBytes(app.bytes)}</div>
        <div role="cell" className="apps-numeric">{shownDate(app)}</div>
      </div>)}
    </div>
  </div>;
}
