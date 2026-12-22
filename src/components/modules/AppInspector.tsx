import { invoke } from "@tauri-apps/api/core";
import { choices, type ComparisonResult, type ExactProcess, type ProcessChoice } from "../../lib/processIntelligence";
import { displayMetric, Fields as ResourceFields, seconds, useProcessQuery } from "./ProcessHistoryPanel";
import { X } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import type { NexusController } from "../../hooks/useNexusController";
import { kinds, shownDate, type Application } from "../../lib/appManager";
import { message } from "../../lib/auroraCore";
import { formatBytes } from "../../lib/studio";
import { FileFields, StorageFileDetails, type DetailsTab } from "./StorageFileDetails";

type ServiceLink = {name:string;id:string;evidence:string};
type Tab = "services" | "overview" | "storage" | "activity" | "startup" | "security";
const tabs: Record<Tab, string> = { overview: "Обзор", storage: "Место", activity: "Процессы", startup: "Автозагрузка", security: "Подпись", services:"Службы" };
type Signal = { source: string; target: string | null; state: string; basis: string };
type Details = { executable: string | null; inspectable: boolean; signals: Signal[] };
type Activity = { pid: number; start_time: number; name: string; cpu_usage: number | null; memory_mb: number; evidence: string;
  creation_filetime: string | null; confirmed_target: ExactProcess | null };
type Startup = { id: string; name: string; location: string; enabled: boolean; target_status: string; evidence: string };
type Footprint = { logical: number; allocated: number | null; allocated_files: number; files: number; directories: number; shared_files: number;
  skipped_links: number; skipped: number; bounded: boolean; elapsed_ms: number };
type Size = { footprint: Footprint; shared: boolean };
type Signature = { status: string; publisher: string | null; code: string; scope: string; timestamp_ms: number | null };
type Security = { details: { value: { architecture: string; signature: Signature } } | null; sha256: string | null };
const states: Record<string, string> = { present: "Доступен", missing: "Windows подтвердила отсутствие", unavailable: "Недоступен или защищён", unknown: "Недостаточно данных" };
const signatureStates: Record<string, string> = { valid: "Действительна", unsigned: "Подпись не обнаружена",
  invalid: "Недействительна", untrusted: "Недоверенная", verification_unavailable: "Проверка недоступна", unsupported: "Формат не поддерживается" };
const management: Record<Application["management"], string> = {
  registered: "Есть регистрация штатного удаления", restricted: "Системные ограничения", windows: "Доступность определяет Windows", unknown: "Сведения об удалении отсутствуют",
};
const value = (bytes: number | null) => bytes === null ? "Н/Д" : formatBytes(bytes);
function Fields({ rows }: { rows: [string, ReactNode][] }) {
  return <dl className="apps-fields">{rows.map(([label, content]) => <div key={label}><dt>{label}</dt><dd>{content ?? "Н/Д"}</dd></div>)}</dl>;
}

function AppProcessGroup({ group, record }: { group: ProcessChoice[]; record: (group: ProcessChoice[]) => void }) {
  const targets = group.map(({ pid, creation_filetime }) => ({ pid, creation_filetime }));
  const response = useProcessQuery<ComparisonResult>("process_group_summary", { window: { seconds: 900 }, targets }, 0, 0, group.length > 0);
  if (!group.length) return null;
  const total = response?.data?.totals;
  return <section className="apps-record">
    <strong>Нагрузка подтверждённых процессов</strong>
    <p className="apps-muted">{group.length} связанных экземпляров · общий наблюдаемый интервал</p>
    {total && <ResourceFields entries={[
      ["ЦП сред.", displayMetric(total.cpu_average, "%")], ["ОЗУ сред.", displayMetric(total.ram_average, "bytes")],
      ["I/O", displayMetric(total.io_bytes, "bytes")], ["Покрытие ЦП", seconds(total.cpu_covered_ms)],
    ]} />}
    {response?.error && <p role="status">{response.error}</p>}
    <button type="button" className="nexus-button" onClick={() => record(group)}>К записи нагрузки приложения</button>
  </section>;
}

export function AppInspector({ app, revision, c, onClose, copy, onExport, exportDisabled }: {
  app: Application; revision: string; c: NexusController; onClose: () => void; copy: (value: string) => void;
  onExport: () => void; exportDisabled: boolean;
}) {
  const [tab, setTab] = useState<Tab>("overview");
  const [details, setDetails] = useState<Details>();
  const [serviceLinks,setServiceLinks]=useState<ServiceLink[]>();
  const [size, setSize] = useState<Size>();
  const [activity, setActivity] = useState<Activity[]>();
  const [startup, setStartup] = useState<Startup[]>();
  const [security, setSecurity] = useState<Security["details"]>();
  const [sha, setSha] = useState<string>();
  const [picked, setPicked] = useState<number>();
  const [fileTab, setFileTab] = useState<DetailsTab>("overview");
  const [error, setError] = useState("");
  const [detailError, setDetailError] = useState("");
  const [busy, setBusy] = useState(false);
  const mounted = useRef(false);
  const request = useRef(0);
  const args = { revision, id: app.id };

  useEffect(() => {
    mounted.current = true;
    const token = ++request.current;
    void invoke<Details>("apps_details", { revision, id: app.id }).then((result) => {
      if (mounted.current && token === request.current) setDetails(result);
    }).catch((error) => {
      if (mounted.current && token === request.current) setDetailError(message(error));
    });
    return () => { mounted.current = false; request.current++; };
  }, [revision, app.id]);

  async function run<T>(command: string, options: Record<string, unknown>, apply: (result: T) => void) {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      const result = await invoke<T>(command, { ...args, ...options });
      if (mounted.current) apply(result);
    } catch (error) {
      if (mounted.current) setError(message(error));
    } finally {
      if (mounted.current) setBusy(false);
    }
  }

  const select = (next: Tab) => { setTab(next); setError(""); };
  const open = (action: string) => void run("apps_open", { action }, () => undefined);
  const goToStorage = (path: string) => c.goToStorage({ volume: path, folder: "", view: "analysis" });
  const about: [string, ReactNode][] = [
    ["Версия", app.version], ["Издатель", app.publisher], ["Тип", kinds[app.kind]], ["Архитектура", app.architecture ?? security?.value.architecture],
    ["Дата установки / обслуживания", shownDate(app)], ["Заявленный размер", value(app.bytes)], ["Область", app.scope],
    ["Идентификатор пакета", app.identifier], ["Источник", app.source], ["Каталог установки", app.location],
    ["Компонент", app.component ?? (app.system ? "Системная запись" : "Обычная запись")], ["Удаление", management[app.management]],
  ];
  const rootPresent = details?.signals.some((signal) => signal.target === app.location && signal.state === "present");

  return <aside className="nexus-panel apps-inspector" aria-label="Инспектор приложения">
    <header><div><h2>{app.name}</h2><p className="apps-muted">{kinds[app.kind]}{app.version && " · " + app.version}</p></div>
      <button type="button" className="nexus-button" aria-label="Закрыть инспектор" onClick={onClose}><X size={16} /></button></header>
    <div className="apps-actions apps-tabs" aria-label="Вкладки инспектора">
      {Object.entries(tabs).map(([key, label]) => <button key={key} type="button" className="nexus-button" aria-pressed={tab === key} onClick={() => select(key as Tab)}>{label}</button>)}
    </div>
    <div className="apps-inspector-body">
      {detailError && <p className="apps-muted" role="status">{detailError}</p>}
      {error && <p className="nexus-message nexus-message--error" role="alert">{error}</p>}
      {busy && <p className="apps-muted" role="status">Операция выполняется…</p>}

      {tab === "overview" && <>
        <Fields rows={about} />
        {app.management === "restricted" && <p className="apps-warning">Этот компонент может использоваться Windows или другими приложениями.</p>}
        <div className="apps-actions">
          <button type="button" className="nexus-button" disabled={busy || !rootPresent} onClick={() => open("folder")}>Папка</button>
          <button type="button" className="nexus-button" disabled={busy || !(rootPresent || details?.inspectable)} onClick={() => open("properties")}>Свойства Windows</button>
          <button type="button" className="nexus-button" disabled={busy} onClick={() => open("windows")}>Параметры приложений</button>
          <button type="button" className="nexus-button" disabled={busy || app.management === "restricted"} onClick={() => open("uninstall")}>К удалению в Windows</button>
          <button type="button" className="nexus-button" onClick={() => copy([app.name, ...about.map(([key, val]) => key + " · " + (val ?? "Н/Д"))].join("\n"))}>Копировать сведения</button>
          <button type="button" className="nexus-button" disabled={exportDisabled} onClick={onExport}>Экспорт сведений</button>
        </div>
        <p className="apps-muted">После управления в Windows обновите список, чтобы сверить состояние регистрации.</p>
      </>}

      {tab === "storage" && <>
        <Fields rows={[["Размер установщика", value(app.bytes)], ["Каталог", app.location]]} />
        <div className="apps-actions">
          <button type="button" className="nexus-button" disabled={busy || !rootPresent} onClick={() => void run<Size>("apps_size", {}, setSize)}>Измерить каталог</button>
          <button type="button" className="nexus-button" disabled={!rootPresent || !app.location} onClick={() => app.location && goToStorage(app.location)}>Открыть в накопителях</button>
        </div>
        {size && <FootprintView size={size} />}
        <p className="apps-muted">Измеряется каталог установки. Пользовательские данные учитываются только внутри этого каталога. Объём освобождения после удаления может отличаться.</p>
        <h3>Проверка зарегистрированных путей</h3>
        {details?.signals.map((signal) => <article key={signal.basis} className="apps-record">
          <strong>{states[signal.state]}</strong>
          {signal.target && <p>{signal.target}</p>}
          <small>{signal.basis} · {signal.source}</small>
          {signal.state === "missing" && <small>Возможный остаток регистрации. Состояние установки требует отдельной проверки.</small>}
        </article>)}
      </>}

      {tab === "activity" && <>
        <button type="button" className="nexus-button" disabled={busy} onClick={() => void run<Activity[]>("apps_activity", {}, setActivity)}>Получить список процессов</button>
        {activity?.length === 0 && <p className="apps-muted">Среди доступных процессов связанных записей не найдено.</p>}
        {activity && <AppProcessGroup group={choices(activity.flatMap(process =>
          process.confirmed_target ? [{ ...process.confirmed_target, name: process.name }] : []
        ))} record={c.openProcessRecording} />}
        {activity?.map((process) => <article key={process.pid} className="apps-record">
          <strong>{process.name} · PID {process.pid}</strong>
          <small>{process.evidence}</small>
          <span>ЦП {process.cpu_usage === null ? "Н/Д" : process.cpu_usage.toFixed(1) + "%"} · ОЗУ {process.memory_mb.toFixed(1)} МиБ</span>
          <div className="apps-actions">
            <button type="button" className="nexus-button" onClick={() => c.openProcessFromApp(process.pid, process.start_time, process.creation_filetime ?? undefined)}>В диспетчер процессов</button>
            {process.confirmed_target && <button type="button" className="nexus-button" onClick={() => c.openService({ pid: process.pid })}>Связанные службы</button>}
          </div>
        </article>)}
      </>}

      {tab === "startup" && <>
        <div className="apps-actions">
          <button type="button" className="nexus-button" disabled={busy} onClick={() => void run<Startup[]>("apps_startup", {}, setStartup)}>Проверить записи</button>
          <button type="button" className="nexus-button" onClick={() => c.setActiveTab("startup")}>Открыть автозагрузку</button>
        </div>
        {startup?.length === 0 && <p className="apps-muted">Связанных записей с проверяемым путём или идентификатором нет.</p>}
        {startup?.map((entry) => <article key={entry.id} className="apps-record">
          <strong>{entry.name} · {entry.enabled ? "Включена" : "Выключена"}</strong>
          <small>{entry.location} · {entry.evidence}</small>
          <small>{states[entry.target_status]}{entry.target_status === "missing" ? " · возможный остаток автозагрузки" : ""}</small>
          <button type="button" className="nexus-button" onClick={() => { c.setStartupSearch(entry.name); c.setActiveTab("startup"); }}>Найти в автозагрузке</button>
        </article>)}
      </>}

      {tab === "services" && <>
        <button className="nexus-button" disabled={busy} onClick={() => void run<ServiceLink[]>("services_links",{name:null,appId:app.id},setServiceLinks)}>Найти службы приложения</button>
        {serviceLinks?.length===0&&<p className="apps-muted">Совпадений по проверяемым путям нет.</p>}
        {serviceLinks?.map(link=><article className="apps-record" key={link.id}><strong>{link.name}</strong><small>{link.evidence}</small>
          <button className="nexus-button" onClick={()=>c.openService({name:link.id})}>Открыть службу</button></article>)}
      </>}
      {tab === "security" && <>
        <Fields rows={[["Исполняемый файл", details?.executable]]} />
        {!details?.inspectable && <p className="apps-muted">Однозначный доступный исполняемый файл не определён.</p>}
        <div className="apps-actions">
          <button type="button" className="nexus-button" disabled={busy || !details?.inspectable} onClick={() => void run<Security>("apps_security", { hash: false }, (result) => setSecurity(result.details))}>Проверить подпись</button>
          <button type="button" className="nexus-button" disabled={busy || !details?.inspectable} onClick={() => void run<Security>("apps_security", { hash: true }, (result) => setSha(result.sha256 ?? undefined))}>Вычислить SHA‑256</button>
          <button type="button" className="nexus-button" disabled={busy || !details?.inspectable} onClick={() => void run<{key: number} | null>("apps_open", { action: "inspector" }, (result) => setPicked(result?.key))}>Инспектор файла</button>
        </div>
        {security && <FileFields copy={copy} data={{ ...security.value.signature, status: undefined,
          signature_status: signatureStates[security.value.signature.status] ?? security.value.signature.status, architecture: security.value.architecture }} />}
        {sha && <div className="apps-record"><code>{sha}</code><button type="button" className="nexus-button" onClick={() => copy(sha)}>Копировать SHA‑256</button></div>}
        <p className="apps-muted">Отсутствие подписи само по себе ничего не говорит о безопасности файла.</p>
        {picked !== undefined && <div className="apps-record">
          <div className="apps-actions">{(["overview","security","executable"] as const).map((view, index) =>
            <button key={view} type="button" className="nexus-button" aria-pressed={fileTab === view} onClick={() => setFileTab(view)}>{["Файл","Разрешения","Исполняемый файл"][index]}</button>)}</div>
          <StorageFileDetails key={picked + "/" + fileTab} input={{ kind: "picked", key: picked }} tab={fileTab} />
        </div>}
      </>}
    </div>
  </aside>;
}

function FootprintView({ size }: { size: Size }) {
  const f = size.footprint;
  return <>
    <Fields rows={[
      ["Логический объём", value(f.logical)], ["Выделено, без повторов жёстких ссылок", value(f.allocated)],
      ["Файлы / папки", f.files + " / " + f.directories], ["Уникальные файлы с аллокацией", f.allocated_files],
      ["Записи с жёсткими ссылками", f.shared_files], ["Ссылки и облачные заглушки пропущены", f.skipped_links],
      ["Другие пропуски", f.skipped], ["Время", f.elapsed_ms.toLocaleString("ru-RU") + " мс"],
    ]} />
    {f.bounded && <p className="apps-warning">Достигнут лимит времени или количества элементов. Показана измеренная часть.</p>}
    {size.shared && <p className="apps-warning">Каталог пересекается с другим зарегистрированным путём. Объёмы нельзя складывать.</p>}
  </>;
}
