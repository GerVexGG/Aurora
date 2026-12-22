import { Feedback } from "../ui/Feedback";
import { useToolDestination } from "../../hooks/useToolDestination";
import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ChevronDown, ClipboardList, Download, RefreshCw, ScanLine } from "lucide-react";
import type { NexusController } from "../../hooks/useNexusController";
import { useCoreOperations } from "../../hooks/useCoreOperations";
import { isActive, message, operationLabels, type ReportFormat } from "../../lib/auroraCore";
import {
  availabilityLabels, deviceStatus, diagnosticAreas, findingLabels, metricStatus, metricValue, sampleWindowMs,
  type DiagnosticArea, type DiagnosticCache, type DiagnosticDevice, type DiagnosticFinding, type DriverPage,
} from "../../lib/systemDiagnostics";
import { ModuleHeader } from "../ui/ModuleHeader";
import "./SystemDiagnostics.css";
import { UnifiedDiagnostics } from "./UnifiedDiagnostics";

const date = new Intl.DateTimeFormat("ru-RU", { dateStyle: "short", timeStyle: "medium" });
const categories = [
  ["", "Все категории"], ["gpu", "Графика"], ["chipset", "Чипсет"], ["network", "Сеть"],
  ["storage", "Накопители"], ["audio", "Аудио"], ["usb", "USB"], ["bluetooth", "Bluetooth"],
  ["other", "Прочие устройства"],
] as const;
let inFlight: Promise<void> | null = null;

function scan(area: DiagnosticArea | null, refresh: boolean) {
  if (inFlight) return inFlight;
  inFlight = invoke<void>("system_diagnostics_scan", { area, refresh }).finally(() => { inFlight = null; });
  return inFlight;
}

function DeviceMetrics({ device }: { device: DiagnosticDevice }) {
  const [, refreshClock] = useState(0);
  const now = Date.now();
  useEffect(() => {
    const deadlines = [
      ...new Set(device.metrics.filter(metric => metric.status === "available" && metric.measured_at !== null)
        .map(metric => metric.measured_at! + sampleWindowMs))
    ];
    const current = Date.now();
    const timers = deadlines.filter(deadline => deadline >= current)
      .map(deadline => window.setTimeout(() => refreshClock(tick => tick + 1), deadline - current + 1));
    return () => timers.forEach(timer => window.clearTimeout(timer));
  }, [device]);
  return <dl className="avs-diag-metrics">
    {device.metrics.map((metric, index) => {
      const status = metricStatus(metric, now);
      return <div key={`${metric.label}-${index}`}>
        <dt><span>{metric.label}</span><small>{metric.source}</small></dt>
        <dd>
          <strong>{metricValue(metric, now)}</strong>
          {status !== "available" && <small className="avs-diag-unavailable">{availabilityLabels[status]}</small>}
          {metric.reason && <small>{metric.reason}</small>}
          {metric.measured_at !== null && <small>Измерено {date.format(metric.measured_at)}</small>}
        </dd>
      </div>;
    })}
  </dl>;
}

function FindingCard({ finding }: { finding: DiagnosticFinding }) {
  return <details className="avs-diag-finding" data-status={finding.status}>
    <summary><span>{finding.title}</span><span className="avs-diag-tag">{findingLabels[finding.status]}</span><ChevronDown size={15} /></summary>
    <div>
      <p><strong>{finding.evidence}</strong></p>
      <p>{finding.explanation}</p><p>{finding.limitations}</p><p>{finding.recommendation}</p>
      <small>{finding.category} · {finding.source} · достоверность {finding.confidence.toLocaleLowerCase("ru")}</small>
    </div>
  </details>;
}

function Drivers({ revision }: { revision: number }) {
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState("");
  const [page, setPage] = useState(0);
  const [result, setResult] = useState<DriverPage | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    const delay = window.setTimeout(() => {
      void invoke<DriverPage | null>("system_diagnostics_drivers", { page, category: category || null, query })
        .then(data => { if (active) { setResult(data); setError(""); } })
        .catch(cause => { if (active) { setResult(null); setError(message(cause)); } });
    }, 140);
    return () => { active = false; window.clearTimeout(delay); };
  }, [category, page, query, revision]);

  return <section className="avs-diag-drivers" aria-label="Список устройств">
    <div className="avs-diag-controls">
      <label>Поиск устройства<input maxLength={96} value={query} placeholder="Название, производитель или версия"
        onChange={event => { setQuery(event.target.value); setPage(0); }} /></label>
      <label>Категория<select value={category} onChange={event => { setCategory(event.target.value); setPage(0); }}>
        {categories.map(([id, label]) => <option key={id} value={id}>{label}</option>)}
      </select></label>
      <button type="button" className="nexus-button"
        onClick={() => void invoke("system_diagnostics_device_manager").catch(cause => setError(message(cause)))}>
        Диспетчер устройств Windows
      </button>
    </div>
    {error && <p role="alert">{error}</p>}
    {result?.rows.map(row => <details className="avs-diag-driver" key={`${result.revision}:${row.index}`}>
      <summary>
        <span>{row.name}</span>
        <small>{categories.find(([id]) => id === row.category)?.[1] ?? row.category}</small>
        <span className="avs-diag-tag" data-problem={row.code !== null && row.code !== 0}>{deviceStatus(row.code)}</span>
        <ChevronDown size={15} />
      </summary>
      <dl className="avs-diag-driver-details">
        <div><dt>Класс PnP</dt><dd>{row.class ?? "Н/Д"}</dd></div>
        <div><dt>Производитель устройства</dt><dd>{row.manufacturer ?? "Н/Д"}</dd></div>
        <div><dt>Версия драйвера</dt><dd>{row.version ?? "Н/Д"}</dd></div>
        <div><dt>Дата драйвера</dt><dd>{row.date ?? "Н/Д"}</dd></div>
        <div><dt>Поставщик драйвера</dt><dd>{row.provider ?? "Н/Д"}</dd></div>
        <div><dt>Издатель подписи</dt><dd>{row.signer ?? "Н/Д"}</dd></div>
        <div><dt>Статус подписи по Windows</dt><dd>{row.signed === null ? "Н/Д" : row.signed ? "Подписан" : "Без подписи"}</dd></div>
      </dl>
      <HardwareIds revision={result.revision} index={row.index} />
    </details>)}
    {result && result.rows.length === 0 && <p className="avs-diag-message">По выбранным условиям устройств нет. Состояние источников указано выше.</p>}
    {result && result.total > result.per_page && <div className="avs-diag-controls avs-diag-pagination">
      <button type="button" className="nexus-button" disabled={result.page === 0} onClick={() => setPage(result.page - 1)}>Назад</button>
      <span>{result.page * result.per_page + 1}–{Math.min((result.page + 1) * result.per_page, result.total)} из {result.total}</span>
      <button type="button" className="nexus-button" disabled={(result.page + 1) * result.per_page >= result.total} onClick={() => setPage(result.page + 1)}>Далее</button>
    </div>}
  </section>;
}

function HardwareIds({ revision, index }: { revision: string; index: number }) {
  const [ids, setIds] = useState<DiagnosticDevice | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  async function read() {
    setLoading(true);
    setError("");
    try {
      setIds(await invoke<DiagnosticDevice>("system_diagnostics_driver_ids", { revision, index }));
    } catch (cause) {
      setError(message(cause));
    } finally {
      setLoading(false);
    }
  }
  return <div className="avs-diag-ids">
    <button type="button" className="nexus-button" disabled={loading} onClick={() => {
      if (ids) setIds(null);
      else void read();
    }}>{loading ? "Чтение…" : ids ? "Скрыть Hardware ID" : "Показать Hardware ID"}</button>
    {ids && <DeviceMetrics device={ids} />}
    {error && <p role="alert">{error}</p>}
  </div>;
}

export function SystemDiagnostics({ c }: { c: NexusController }) {
  const [hardwareArea, setHardwareArea] = useState<DiagnosticArea | null>(null);
  const acceptArea=useCallback((pane:string)=>{
    setHardwareArea(diagnosticAreas.find(([id])=>id===pane)?.[0]??null);
  },[]);
  useToolDestination("diagnostics",acceptArea);
  if (hardwareArea) return <HardwareDiagnostics key={hardwareArea} c={c} initial={hardwareArea} back={() => setHardwareArea(null)} />;
  return <UnifiedDiagnostics c={c} hardware={area => {
    const selected = diagnosticAreas.find(([id]) => id === area)?.[0];
    setHardwareArea(selected ?? "overview");
  }} />;
}

function HardwareDiagnostics({ c, initial, back }: { c: NexusController; initial: DiagnosticArea; back: () => void }) {
  const [area, setArea] = useState<DiagnosticArea>(initial);
  const [loaded, setLoaded] = useState<{ area: DiagnosticArea; data: DiagnosticCache } | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [reading, setReading] = useState(false);
  const [manualBusy, setManualBusy] = useState(false);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [format, setFormat] = useState<ReportFormat>("json");
  const [exporting, setExporting] = useState(false);
  const { items } = useCoreOperations();
  const operation = items.find(item => item.module === "diagnostics" && isActive(item.status));

  useEffect(() => {
    let active = true;
    setReading(true);
    const cached = () => invoke<DiagnosticCache>("system_diagnostics_cached", { area });
    async function open() {
      try {
        let result = await cached();
        if (!active) return;
        if (!result.section && attempt === 0) {
          if (inFlight) {
            await inFlight;
            if (!active) return;
            result = await cached();
          }
          if (!result.section) {
            await scan(area, false);
            result = await cached();
          }
        }
        if (active) setLoaded({ area, data: result });
      } catch (cause) {
        if (active) {
          setError(message(cause));
          try {
            const result = await cached();
            if (active) setLoaded({ area, data: result });
          } catch { /* Preserve the original operation error. */ }
        }
      } finally {
        if (active) setReading(false);
      }
    }
    void open();
    return () => { active = false; };
  }, [area, attempt]);

  function select(next: DiagnosticArea) {
    if (next === area) return;
    setError("");
    setNotice("");
    setAttempt(0);
    setArea(next);
    setReading(true);
  }

  async function refresh(target: DiagnosticArea | null) {
    setManualBusy(true);
    setNotice("");
    setError("");
    try {
      await scan(target, true);
    } catch (cause) {
      setError(message(cause));
    } finally {
      setAttempt(prev => prev + 1);
      setManualBusy(false);
    }
  }

  async function writeReport() {
    setExporting(true);
    setNotice("");
    setError("");
    try {
      const directory = await invoke<string | null>("archive_pick_folder", { title: "Куда сохранить аппаратный отчёт" });
      if (directory) {
        const path = await invoke<string>("system_diagnostics_export", { directory, format });
        setNotice(`Отчёт сохранён · ${path}`);
      }
    } catch (cause) {
      setError(message(cause));
    } finally {
      setExporting(false);
    }
  }

  const view = loaded?.area === area ? loaded.data : null;
  const section = view?.section;
  const busy = reading || manualBusy || Boolean(operation);
  return <div className="avs-module avs-diagnostics" data-tool-id={{storage:"hardware.smart",graphics:"hardware.pcie",firmware:"hardware.bios",memory:"hardware.ram"}[area as "storage"|"graphics"|"firmware"|"memory"]}>
    <ModuleHeader module="diagnostics" title="Диагностика системы"
      description="Аппаратная конфигурация, возможности и состояние источников Windows"
      actions={<div className="avs-diag-controls">
        <button type="button" className="nexus-button" onClick={back}>Комплексная диагностика</button>
        <button type="button" className="nexus-button" disabled={busy} onClick={() => void refresh(area)}><RefreshCw size={15} /> Обновить раздел</button>
        <button type="button" className="nexus-button" disabled={busy} onClick={() => void refresh(null)}><ScanLine size={16} /> Проверить всё</button>
      </div>} />
    <nav className="avs-workspace-tabs avs-diag-tabs" aria-label="Разделы диагностики">
      {diagnosticAreas.map(([id, label]) => <button key={id} type="button" aria-pressed={area === id}
        className={area === id ? "active" : ""} onClick={() => select(id)}>{label}</button>)}
    </nav>
    <div className="avs-diag-meta">
      <div>
        {section ? <span>Снимок {date.format(section.at)}{section.partial ? " · частичные данные" : ""}</span>
          : <span>{reading || manualBusy ? "Получение данных…" : "Проверка раздела ещё не завершена"}</span>}
        {area === "overview" && view && <small>Проверено разделов {view.summary.sections} из 9 · подтверждено состояний {view.summary.confirmed} · требуют внимания {view.summary.attention}</small>}
      </div>
      <div className="avs-diag-controls">
        <label className="avs-diag-format"><span className="sr-only">Формат отчёта</span><select value={format} onChange={event => setFormat(event.target.value as ReportFormat)}>
          <option value="json">JSON</option><option value="csv">CSV</option><option value="html">HTML</option>
        </select></label>
        <button type="button" className="nexus-button" disabled={busy || exporting || !view?.summary.sections}
          onClick={() => void writeReport()}><Download size={15} /> Экспорт отчёта</button>
      </div>
    </div>
    {operation && <div className="avs-diag-operation" role="status">
      <span>{operation.stage || operationLabels[operation.status]}</span>
      {operation.progress !== null && <progress max={100} value={operation.progress} />}
      {operation.can_cancel && operation.status !== "cancelling" &&
        <button type="button" className="nexus-button" onClick={() => void invoke("core_cancel_operation", { id: operation.id })
          .catch(cause => setError(message(cause)))}>Отменить</button>}
    </div>}
    {notice&&<Feedback kind="info" title={notice}/>}
    {error&&<Feedback kind={section?"stale":"error"} title={section?"Показан предыдущий снимок":"Не удалось загрузить аппаратные данные"} detail={error}
      action={{label:"Перечитать снимок",run:()=>setAttempt(value=>value+1)}}/>}
    {reading&&!section&&<Feedback kind="skeleton" title="Чтение аппаратных данных…"/>}
    {section && <>
      {section.findings.length > 0 && <section className="avs-diag-findings" aria-label="Выводы">
        {section.findings.map((finding, index) => <FindingCard key={`${finding.title}:${index}`} finding={finding} />)}
      </section>}
      <div className="avs-diag-grid">
        {section.devices.map((device, index) => <details className="avs-diag-card" key={`${area}:${device.title}:${index}`}
          open={index === 0 || area === "overview"}>
          <summary><span>{device.title}</span><ChevronDown size={16} /></summary>
          <DeviceMetrics device={device} />
        </details>)}
      </div>
      {area === "drivers" && <Drivers revision={section.at} />}
      {section.timings.length > 0 && <details className="avs-diag-sources">
        <summary><span>Источники и время проверки</span><ChevronDown size={16} /></summary>
        <ul>{section.timings.map((timing, index) => <li key={`${timing.source}:${index}`}>{timing.source} · {timing.duration_ms} мс · {availabilityLabels[timing.status]}</li>)}</ul>
        <small>Раздел {section.elapsed_ms} мс · снимок {view?.section_bytes} Б{section.inventory_at !== null && ` · инвентаризация ${date.format(section.inventory_at)}`}</small>
      </details>}
    </>}
    <div className="avs-diag-controls avs-diag-related">
      {area === "firmware" && <>
        <button type="button" className="nexus-button" onClick={() => select("graphics")}>Режим PCIe и Resizable BAR</button>
        <button type="button" className="nexus-button" onClick={() => select("memory")}>Настройки памяти</button>
      </>}
      {(area === "overview" || area === "sensors" || area === "cpu" || area === "graphics") &&
        <button type="button" className="nexus-button" onClick={() => c.setActiveTab("hardware")}>Аппаратные датчики</button>}
      {(area === "overview" || area === "storage") &&
        <button type="button" className="nexus-button" onClick={() => c.setActiveTab("storage")}>Модуль «Накопители»</button>}
      <button type="button" className="nexus-button" onClick={() => c.setActiveTab("history")}><ClipboardList size={15} /> История операций</button>
    </div>
  </div>;
}
