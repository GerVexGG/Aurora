import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Activity, Download, ScanLine } from "lucide-react";
import type { NexusController } from "../../hooks/useNexusController";
import { useCoreOperations } from "../../hooks/useCoreOperations";
import { isActive, message, type ReportFormat } from "../../lib/auroraCore";
import { Feedback } from "../ui/Feedback";
import { useToolDestination } from "../../hooks/useToolDestination";
import { counters, executions, modes, planned, statuses, type Change, type Check, type Listing, type Mode, type Scan, type Status, type SystemEvent, type ResultRow } from "../../lib/unifiedDiagnostics";
import { ModuleHeader } from "../ui/ModuleHeader";
import "./SystemDiagnostics.css";

const date = new Intl.DateTimeFormat("ru-RU", { dateStyle: "short", timeStyle: "medium" });
const seconds = (ms: number) => `${(ms / 1000).toLocaleString("ru-RU", { maximumFractionDigits: 2 })} с`;
const diffLabels = { coverage: "Покрытие", rules: "Версия правила", changed: "Изменилось", new: "Наблюдается впервые", not_observed: "Не наблюдалось в новом снимке" };
type View = "plan" | "findings" | "events" | "history";

function Events({ rows }: { rows: SystemEvent[] }) {
  const [page, setPage] = useState(0);
  const size = 12;
  return <section aria-label="Системные события" className="avs-diag-findings">
    {rows.length === 0 && <p className="avs-diag-message">В доступной выборке совпадений нет.</p>}
    {rows.slice(page * size, (page + 1) * size).map(event => <details className="avs-diag-card" key={`${event.provider}:${event.id}:${event.level}`}>
      <summary><span>{event.provider} · {event.id}</span><small>Уровень {event.level} · повторений {event.count}</small></summary>
      <div className="avs-diag-ids"><p>{event.meaning}</p><small>Первое {date.format(new Date(event.first))} · последнее {date.format(new Date(event.last))}</small></div>
    </details>)}
    {rows.length > size && <div className="avs-diag-controls">
      <button className="nexus-button" type="button" disabled={page === 0} onClick={() => setPage(page - 1)}>Назад</button>
      <span>Страница {page + 1} из {Math.ceil(rows.length / size)}</span>
      <button className="nexus-button" type="button" disabled={(page + 1) * size >= rows.length} onClick={() => setPage(page + 1)}>Далее</button>
    </div>}
  </section>;
}

export function UnifiedDiagnostics({ c, hardware }: { c: NexusController; hardware: (area?: string) => void }) {
  const [registry, setRegistry] = useState<Check[]>([]);
  const [selected, setSelected] = useState<string[]>([]);
  const [latest, setLatest] = useState<Scan | null>(null);
  const [opened, setOpened] = useState<Scan | null>(null);
  const [listing, setListing] = useState<Listing | null>(null);
  const [mode, setMode] = useState<Mode>("quick");
  const [view, setView] = useState<View>("plan");
  const acceptMode=useCallback((pane:string)=>{
    if(pane==="quick"||pane==="full"||pane==="custom"){setMode(pane);setView("plan");}
  },[]);
  useToolDestination("diagnostics",acceptMode);
  const [external, setExternal] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const [pending, setPending] = useState(false);
  const [format, setFormat] = useState<ReportFormat>("json");
  const [category, setCategory] = useState("");
  const [status, setStatus] = useState<Status | "">("");
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState("status");
  const [reviewed, setReviewed] = useState<Set<string>>(new Set());
  const [before, setBefore] = useState("");
  const [after, setAfter] = useState("");
  const [comparison, setComparison] = useState<Change[] | null>(null);
  const [days, setDays] = useState(30);
  const [pendingDelete, setPendingDelete] = useState("");
  const [elapsed, setElapsed] = useState(0);
  const { items } = useCoreOperations();
  const operation = items.find(item => item.module === "diagnostics" && isActive(item.status));
  const scanActive = operation?.kind === "unified_diagnostics";
  const result = opened ?? latest;
  const counts = result && counters(result);
  const plan = planned(registry, mode, selected, external);
  const categories = [...new Set(registry.map(check => check.category))];
  const eventData = result?.checks.find(row => row.id === "events")?.data.events;
  const rows = useMemo(() => {
    const severity = Object.keys(statuses);
    return (result?.checks ?? []).flatMap(check => {
      const entry = registry.find(d => d.id === check.id);
      return check.data.findings.map(finding => ({ check, entry, finding }));
    }).filter(({ entry, finding }) =>
      (!category || entry?.category === category) && (!status || finding.status === status)
      && `${finding.title} ${finding.evidence} ${finding.source}`.toLocaleLowerCase("ru").includes(query.trim().toLocaleLowerCase("ru"))
    ).sort((a, b) => sort === "date" ? b.finding.at - a.finding.at : sort === "name" ?
      a.finding.title.localeCompare(b.finding.title, "ru") :
      severity.indexOf(a.finding.status) - severity.indexOf(b.finding.status));
  }, [result, registry, category, status, query, sort]);

  async function activity(action: () => Promise<void>) {
    setBusy(true); setError(""); setNotice("");
    try { await action(); } catch (cause) { setError(message(cause)); } finally { setBusy(false); }
  }
  async function refreshHistory() {
    const data = await invoke<Listing>("unified_snapshot_list");
    setListing(data); setDays(data.days);
    setBefore(value => data.items.some(item => item.id === value) ? value : data.items[1]?.id ?? "");
    setAfter(value => data.items.some(item => item.id === value) ? value : data.items[0]?.id ?? "");
  }
  useEffect(() => {
    let active = true;
    void invoke<Check[]>("unified_registry").then(data => { if (active) setRegistry(data); }).catch(e => { if (active) setError(message(e)); });
    void invoke<string[]>("unified_preset", { selected: null }).then(data => { if (active) setSelected(data); }).catch(e => { if (active) setError(message(e)); });
    return () => { active = false; };
  }, []);
  useEffect(() => {
    if (scanActive || pending) return;
    let active = true;
    void invoke<Scan | null>("unified_latest").then(data => { if (active) setLatest(data); }).catch(e => { if (active) setError(message(e)); });
    return () => { active = false; };
  }, [scanActive, pending]);
  useEffect(() => {
    if (!operation?.started_at) return;
    const start = operation.started_at;
    const tick = () => setElapsed(Date.now() - start);
    tick();
    const interval = window.setInterval(tick, 300);
    return () => window.clearInterval(interval);
  }, [operation?.started_at]);

  function openView(next: View) {
    setView(next);
    if (next === "history") void activity(refreshHistory);
  }
  async function run(scanMode: Mode, checks: string[], allow: boolean) {
    setPending(true); setOpened(null); setError(""); setNotice("");
    try {
      await invoke("unified_scan", { mode: scanMode, selected: scanMode === "custom" ? checks : [], external: allow });
    } catch (cause) {
      if (typeof cause !== "object" || !cause || !("category" in cause) || cause.category !== "cancelled") setError(message(cause));
    } finally {
      setPending(false);
      setView("findings");
    }
  }
  function choose(id: string, enabled: boolean) {
    setSelected(values => enabled ? [...new Set([...values, id])] : values.filter(v => v !== id));
  }
  function follow(id: string, route: ResultRow["route"]) {
    if (id === "events") { setView("events"); return; }
    if (route === "diagnostics") {
      const area: Record<string, string> = { hardware: "overview", firmware: "firmware", cpu: "cpu", memory: "memory", graphics: "graphics", sensors: "sensors", platform_security: "security", security: "security", drivers: "drivers" };
      hardware(area[id]);
    } else if (id === "smart") hardware("storage");
    else c.setActiveTab(route);
  }

  return <div className="avs-module avs-diagnostics" data-tool-id={"diagnostics."+mode}>
    <ModuleHeader module="diagnostics" title="Диагностика системы" description="Комплексная проверка Windows и оборудования"
      actions={<button type="button" className="nexus-button" onClick={() => hardware()}><Activity size={15} /> Аппаратные сведения</button>} />
    <nav className="avs-workspace-tabs avs-diag-tabs" aria-label="Комплексная диагностика">
      {([["plan","Обзор и проверка"],["findings","Находки"],["events","События Windows"],["history","Хронология и сравнение"]] as const)
        .map(([id,label]) => <button key={id} type="button" aria-pressed={view === id} className={view === id ? "active" : ""} onClick={() => openView(id)}>{label}</button>)}
    </nav>
    {result && <div className="avs-diag-meta">
      <div><span>{opened ? "Сохранённый снимок" : "Последняя проверка"} · {modes[result.mode]} · {date.format(result.started_at)} · {seconds(result.elapsed_ms)}{result.cancelled && " · отменена"}</span>
        <small>Критичных {counts?.critical} · предупреждений {counts?.warning} · начато {counts?.attempted} из {result.checks.length} · с полным покрытием {counts?.completed}</small></div>
      <div className="avs-diag-controls">
        {opened ? <button className="nexus-button" type="button" onClick={() => setOpened(null)}>К последней проверке</button> :
          <button className="nexus-button" type="button" disabled={busy || pending} onClick={() => void activity(async () => {
            await invoke("unified_snapshot_save", { id: result.id }); setNotice("Снимок сохранён.");
            if (view === "history") await refreshHistory();
          })}>Сохранить снимок</button>}
        <select aria-label="Формат сводного отчёта" value={format} onChange={e => setFormat(e.target.value as ReportFormat)}>
          <option value="json">JSON</option><option value="csv">CSV</option><option value="html">HTML</option>
        </select>
        <button className="nexus-button" type="button" disabled={busy || pending} onClick={() => void activity(async () => {
          const directory = await invoke<string | null>("archive_pick_folder", { title: "Папка сводного отчёта" });
          if (directory) setNotice(await invoke<string>("unified_export", { id: result.id, directory, format }));
        })}><Download size={15} /> Экспорт</button>
      </div>
    </div>}
    {(operation || pending) && <div className="avs-diag-operation" role="status">
      <span>{operation?.stage ?? "Подготовка проверки"}</span>
      {operation?.started_at && <span>{seconds(elapsed)}</span>}
      {operation?.progress != null && <progress max={100} value={operation.progress} />}
      {operation?.can_cancel && operation.status !== "cancelling" &&
        <button type="button" className="nexus-button" onClick={() => void invoke("core_cancel_operation", { id: operation.id }).catch(e => setError(message(e)))}>Отменить</button>}
    </div>}
    {error&&<Feedback kind="error" title="Действие диагностики не выполнено" detail={error}/>}
    {notice&&<Feedback kind="info" title={notice}/>}
    {view === "plan" && <div className="avs-diag-findings">
      <div className="avs-diag-controls">
        {Object.entries(modes).map(([value,label]) => <button key={value} type="button" className="nexus-button"
          aria-pressed={mode === value} onClick={() => { setMode(value as Mode); setExternal(false); }}>{label} проверка</button>)}
        {latest && <button type="button" className="nexus-button" onClick={() => setView("findings")}>Результаты и рекомендации</button>}
      </div>
      {mode !== "quick" && <label className="avs-diag-meta">
        <input type="checkbox" checked={external} onChange={event => setExternal(event.target.checked)} />
        Разрешаю внешний DNS, TCP и TLS к контрольным узлам Network Diagnostics. Запросы видны выбранным сетевым узлам.
      </label>}
      {mode === "custom" && <button className="nexus-button" type="button" disabled={busy} onClick={() => void activity(async () => {
        await invoke("unified_preset", { selected }); setNotice("Набор сохранён. Разрешение внешних запросов задаётся при запуске.");
      })}>Сохранить набор</button>}
      <div className="avs-diag-grid">
        {(mode === "custom" ? categories : [...new Set(plan.map(d => d.category))]).map(name => {
          const group = (mode === "custom" ? registry : plan).filter(check => check.category === name);
          const eligible = group.filter(check => check.id !== "external_network" || external);
          return <details className="avs-diag-card" key={name} open={mode === "custom" || undefined}>
            <summary>{name} · {group.length}</summary>
            <div className="avs-diag-ids">
              {mode === "custom" && <label><input type="checkbox" disabled={!eligible.length} checked={eligible.length > 0 && eligible.every(check => selected.includes(check.id))}
                onChange={e => setSelected(values => e.target.checked ? [...new Set([...values, ...eligible.map(x => x.id)])] : values.filter(id => !eligible.some(x => x.id === id)))} /> Все проверки категории</label>}
              {group.map(check => <div className="avs-diag-plan-row" key={check.id}>
                {mode === "custom" ? <label><input type="checkbox" disabled={check.id === "external_network" && !external}
                  checked={selected.includes(check.id) && (check.id !== "external_network" || external)} onChange={e => choose(check.id, e.target.checked)} /> {check.title}</label> : <strong>{check.title}</strong>}
                <small>{check.source} · до {check.timeout_secs} с · {check.permission}</small>
                {!!check.dependencies.length && <small>Перед ней выполняется локальная проверка сети.</small>}
              </div>)}
            </div>
          </details>;
        })}
      </div>
      <div className="avs-diag-controls">
        <button className="nexus-button" type="button" disabled={!plan.length || !!operation || pending || busy} onClick={() => void run(mode, selected.filter(id => id !== "external_network" || external), external)}>
          <ScanLine size={15} /> Запустить {plan.length} проверок
        </button>
        <small>Запросы выполняются последовательно. Глубокий анализ файлов доступен из модуля «Накопители».</small>
      </div>
    </div>}
    {view === "findings" && (result ? <section className="avs-diag-findings">
      <details className="avs-diag-card"><summary>Покрытие и время проверок</summary><div className="avs-diag-ids">
        {result.checks.map(check => <p key={check.id}>{registry.find(item => item.id === check.id)?.title ?? check.id} · {executions[check.data.execution]} · {seconds(check.elapsed_ms)}</p>)}
      </div></details>
      <div className="avs-diag-controls">
        <input aria-label="Поиск находок" value={query} onChange={e => setQuery(e.target.value)} placeholder="Поиск по находкам" />
        <select aria-label="Категория" value={category} onChange={e => setCategory(e.target.value)}><option value="">Все категории</option>{categories.map(s => <option key={s}>{s}</option>)}</select>
        <select aria-label="Статус" value={status} onChange={e => setStatus(e.target.value as Status | "")}><option value="">Все статусы</option>{Object.entries(statuses).map(([id,label]) => <option key={id} value={id}>{label}</option>)}</select>
        <select aria-label="Сортировка" value={sort} onChange={e => setSort(e.target.value)}><option value="status">По статусу</option><option value="date">По времени</option><option value="name">По названию</option></select>
      </div>
      {!rows.length && <p className="avs-diag-message">По выбранным условиям находок нет.</p>}
      {rows.map(({ entry, check, finding }, index) => {
        const key = `${result.id}:${check.id}:${finding.key}`;
        return <details className="avs-diag-finding" data-status={finding.status} key={`${key}:${index}`}>
          <summary><span>{finding.title}</span><span className="avs-diag-tag">{statuses[finding.status]}{reviewed.has(key) && " · просмотрено"}</span></summary>
          <div><p><strong>{finding.evidence}</strong></p><p>{finding.explanation}</p><p>{finding.limits}</p>
            <p><strong>Что проверить</strong> · {finding.action}</p>
            <p><small>{entry?.category} · {finding.source} · {finding.confidence} · {finding.at > 0 ? date.format(finding.at) : "время наблюдения неизвестно"} · правило v{check.rule}</small></p>
            <div className="avs-diag-controls">
              <button className="nexus-button" type="button" onClick={() => follow(check.id, check.route)}>Открыть инструмент</button>
              {check.id !== "external_network" && <button className="nexus-button" type="button" disabled={!!operation || pending} onClick={() => void run("custom", [check.id], false)}>Повторить проверку</button>}
              {finding.status === "information" && <button className="nexus-button" type="button" onClick={() => setReviewed(values => new Set([...values,key]))}>Отметить просмотренным</button>}
            </div>
          </div>
        </details>;
      })}
    </section> : <p className="avs-diag-message">Выполните диагностику для просмотра находок.</p>)}
    {view === "events" && (eventData ? <>
      <p className="avs-diag-message">Недоступных каналов {eventData.unavailable_channels} · каналов с ограниченной выборкой {eventData.capped_channels}</p>
      <Events key={result?.id} rows={eventData.groups} />
    </> : <p className="avs-diag-message">Выберите системные события в плане или выполните полную проверку.</p>)}
    {view === "history" && <>
      <div className="avs-diag-controls">
        <button className="nexus-button" type="button" onClick={() => c.setActiveTab("history")}>История операций AURORA</button>
        <label>Срок хранения, дней <input type="number" min="1" max="180" value={days} onChange={e => setDays(Number(e.target.value))} /></label>
        <button className="nexus-button" type="button" disabled={busy || days < 1 || days > 180} onClick={() => void activity(async () => {
          await invoke("unified_snapshot_retention", { days }); await refreshHistory(); setNotice("Срок хранения обновлён.");
        })}>Сохранить срок</button>
      </div>
      {listing && <section className="avs-diag-findings">
        {!listing.items.length && <p className="avs-diag-message">Сохранённых снимков пока нет.</p>}
        {listing.items.map(item => <div className="avs-diag-meta" key={item.id}>
          <div><span>{date.format(item.at)} · {modes[item.mode]} · {seconds(item.elapsed_ms)}</span>
            <small>Начато {item.attempted} из {item.total} · критичных {item.critical} · предупреждений {item.warning} · неполных {item.incomplete}
              {item.differences !== null && ` · отличий от предыдущего сопоставимого ${item.differences}`}{item.cancelled && " · отменена"}</small></div>
          <div className="avs-diag-controls">
            <button className="nexus-button" type="button" disabled={busy} onClick={() => void activity(async () => {
              setOpened(await invoke<Scan>("unified_snapshot_get",{ id:item.id })); setView("findings");
            })}>Открыть</button>
            {pendingDelete === item.id ? <>
              <button className="nexus-button" type="button" disabled={busy} onClick={() => void activity(async () => {
                await invoke("unified_snapshot_delete",{ id:item.id,confirmed:true });
                if (opened?.id === item.id) setOpened(null); setPendingDelete(""); setComparison(null); await refreshHistory();
              })}>Подтвердить удаление снимка</button>
              <button className="nexus-button" type="button" onClick={() => setPendingDelete("")}>Отмена</button>
            </> : <button className="nexus-button" type="button" onClick={() => setPendingDelete(item.id)}>Удалить</button>}
          </div>
        </div>)}
      </section>}
      {listing && listing.items.length >= 2 && <div className="avs-diag-controls">
        <label>До <select value={before} onChange={e => { setBefore(e.target.value); setComparison(null); }}>
          {listing.items.map(s => <option key={s.id} value={s.id}>{date.format(s.at)} · {modes[s.mode]}</option>)}</select></label>
        <label>После <select value={after} onChange={e => { setAfter(e.target.value); setComparison(null); }}>
          {listing.items.map(s => <option key={s.id} value={s.id}>{date.format(s.at)} · {modes[s.mode]}</option>)}</select></label>
        <button className="nexus-button" type="button" disabled={busy || !before || !after || before === after} onClick={() => void activity(async () =>
          setComparison(await invoke<Change[]>("unified_compare",{ before,after })))}>Сравнить</button>
      </div>}
      {comparison && <section className="avs-diag-findings">
        {comparison.length === 0 && <p className="avs-diag-message">Сопоставимых изменений нет.</p>}
        {comparison.map((change,index) => <div className="avs-diag-message" key={index}>
          <strong>{diffLabels[change.kind]} · {change.title}</strong><p>{change.before ?? "—"} → {change.after ?? "—"}</p>
        </div>)}
      </section>}
    </>}
  </div>;
}
