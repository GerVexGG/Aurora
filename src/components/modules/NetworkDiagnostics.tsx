import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { useCoreOperations } from "../../hooks/useCoreOperations";
import { isActive, type OperationKind, type ReportFormat } from "../../lib/auroraCore";

export type QualityView = "benchmark" | "quality" | "latency";

const providers = [
  ["system", "Системный DNS Windows"], ["cloudflare", "Cloudflare"], ["google", "Google Public DNS"],
  ["quad9", "Quad9"], ["adguard", "AdGuard DNS"],
] as const;
const stages = [
  ["local", "Интерфейсы и маршруты"], ["gateway", "Шлюз · ICMP"], ["tcp", "Внешний TCP"],
  ["dns", "DNS-разрешение"], ["tls", "Доверенное TLS"], ["traffic", "Фоновый трафик"],
] as const;
type Stage = typeof stages[number][0];
type Provider = typeof providers[number][0];
type Target = "gateway" | "preset" | "custom";
type Method = "icmp" | "tcp";
type Status = "Healthy" | "Warning" | "Critical" | "Unavailable" | "Inconclusive" | "NotTested";
type Stats = Record<"min" | "mean" | "median" | "p95" | "max" | "spread", number | null>;
type Benchmark = {
  label: string; endpoint: string | null; protocol: string; total: number; successful: number;
  errors: number; timeouts: number; success_pct: number; stats: Stats; first: Stats; repeated: Stats;
  failures: Record<string, number>; recommendation: string[];
};
type Latency = { target: string; method: Method; stats: Stats; responses: number; response_pct: number; timeouts: number;
  points: { time_ms: number; elapsed_ms: number | null; outcome: string }[] };
type Row = { section: string; field: string; value: string };
type Step = { title: string; status: Status; elapsed_ms: number; detail: string };
type Finding = { title: string; status: Status; confidence: string; evidence: string; alternatives: string; action: string; limit: string };
type Result = { id: string; obtained_at: number; elapsed_ms: number; rows: Row[];
  benchmark?: Benchmark[]; latency?: Latency; steps?: Step[]; findings?: Finding[]; quality_status?: Status };

const labels: Record<QualityView,string> = { benchmark: "DNS Benchmark", quality: "Диагностика подключения", latency: "Монитор задержки" };
const kinds: Record<QualityView,OperationKind> = { benchmark:"network_benchmark", quality:"network_diagnostics", latency:"network_latency" };
const statusLabels: Record<Status,string> = {
  Healthy:"Проверка пройдена", Warning:"Предупреждение", Critical:"Критическое состояние",
  Unavailable:"Недоступно", Inconclusive:"Данных недостаточно", NotTested:"Не проверялось",
};
const metrics: [keyof Stats, string][] = [
  ["min","Мин."], ["mean","Среднее"], ["median","Медиана"], ["p95","P95"], ["max","Макс."], ["spread","Разброс"],
];
const ms = (value: number | null | undefined) => value == null ? "Н/Д" : value.toLocaleString("ru-RU",{maximumFractionDigits:2}) + " мс";
const err = (error: unknown) => typeof error === "object" && error && "message" in error ? String(error.message) : String(error);
const inputStyle = "rounded-md border border-[var(--nexus-border)] bg-transparent p-2";
const checkStyle = "flex items-center gap-2 text-sm";

function toggle<T>(selected: T[], key: T) {
  return selected.includes(key) ? selected.filter(item => item !== key) : [...selected,key];
}

export function NetworkDiagnostics({ view }: { view: QualityView }) {
  const [dns, setDns] = useState<Provider[]>(["system"]);
  const [custom, setCustom] = useState("");
  const [rounds, setRounds] = useState(2);
  const [selectedStages, setStages] = useState<Stage[]>(["local","gateway","traffic"]);
  const [externalDns, setExternalDns] = useState(false);
  const [target, setTarget] = useState<Target>("gateway");
  const [method, setMethod] = useState<Method>("icmp");
  const [ipv6, setIpv6] = useState(false);
  const [address, setAddress] = useState("");
  const [seconds, setSeconds] = useState(8);
  const [format, setFormat] = useState<ReportFormat>("csv");
  const [result, setResult] = useState<Result>();
  const [pending, setPending] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const revision = useRef(0);
  const { items } = useCoreOperations();
  const active = items.find(item => item.kind === kinds[view] && isActive(item.status));
  const busy = pending || Boolean(active) || exporting;
  useEffect(() => () => { revision.current++; }, []);

  async function submit(event: FormEvent) {
    event.preventDefault();
    const current = ++revision.current;
    setResult(undefined);
    setError("");
    setNotice("");
    setPending(true);
    const request = view === "benchmark" ? {
      type:"benchmark", config:{ providers:dns, custom:custom.split(/[\s,;]+/).map(x=>x.trim()).filter(Boolean), ipv6, rounds },
    } : view === "quality" ? {
      type:"diagnostics", config:{ stages:selectedStages, compare_cloudflare:externalDns && selectedStages.includes("dns") },
    } : {
      type:"latency", config:{ target, address:address.trim(), method:target==="gateway"?"icmp":method, ipv6, seconds },
    };
    try {
      const value = await invoke<Result>("network_inspect",{request});
      if (revision.current === current) setResult(value);
    } catch (error) {
      if (revision.current === current) setError(err(error));
    } finally {
      if (revision.current === current) setPending(false);
    }
  }

  async function exportReport() {
    if (!result) return;
    const current = revision.current;
    setExporting(true);
    setNotice("");
    setError("");
    try {
      const directory = await invoke<string | null>("archive_pick_folder",{title:"Папка для локального отчёта сети"});
      if (directory && revision.current === current) {
        const path = await invoke<string>("network_export",{id:result.id,directory,format});
        if (revision.current === current) setNotice("Отчёт сохранён · " + path);
      }
    } catch (error) {
      if (revision.current === current) setError(err(error));
    } finally {
      if (revision.current === current) setExporting(false);
    }
  }

  return <section className="nexus-panel min-w-0 space-y-4 p-4" aria-label={labels[view]}>
    <h2 className="text-base font-semibold">{labels[view]}</h2>
    <form onSubmit={event => void submit(event)} className="space-y-3">
      <fieldset disabled={busy} className="flex flex-wrap items-start gap-4 disabled:opacity-70">
        {view === "benchmark" && <>
          <div className="flex flex-wrap gap-3" aria-label="Резолверы">{providers.map(([key,label]) =>
            <label className={checkStyle} key={key}><input type="checkbox" checked={dns.includes(key)} onChange={()=>setDns(toggle(dns,key))}/>{label}</label>)}
          </div>
          <label className="block text-sm">Свои DNS (до трёх)
            <input aria-label="Пользовательские DNS" className={inputStyle + " mt-1 block w-full"} value={custom} maxLength={150} placeholder="IPv4 или IPv6 через запятую" onChange={event=>setCustom(event.target.value)}/>
          </label>
          <label className="block text-sm">Серии
            <input aria-label="Число серий" className={inputStyle + " mt-1 block w-24"} type="number" min={2} max={5} required value={rounds} onChange={event=>setRounds(event.target.valueAsNumber)}/>
          </label>
        </>}
        {view === "quality" && <>
          <div className="flex w-full flex-wrap items-center gap-2">
            <button type="button" className="nexus-button" onClick={()=>setStages(stages.map(([stage])=>stage))}>Все этапы</button>
            <button type="button" className="nexus-button" onClick={()=>{setStages(["local","gateway","traffic"]);setExternalDns(false);}}>Только локальные</button>
          </div>
          <div className="flex flex-wrap gap-3" aria-label="Этапы диагностики">{stages.map(([key,label]) =>
            <label className={checkStyle} key={key}><input type="checkbox" checked={selectedStages.includes(key)} onChange={()=>setStages(toggle(selectedStages,key))}/>{label}</label>)}
          </div>
          {selectedStages.includes("dns") && <label className={checkStyle}><input type="checkbox" checked={externalDns} onChange={event=>setExternalDns(event.target.checked)}/> Добавить DNS Cloudflare · 1.1.1.1</label>}
        </>}
        {view === "latency" && <>
          <label className="block text-sm">Цель
            <select className="nexus-button mt-1 block" value={target} onChange={event=>setTarget(event.target.value as Target)}>
              <option value="gateway">Шлюз по умолчанию</option><option value="preset">Cloudflare</option><option value="custom">Один адрес или домен</option>
            </select>
          </label>
          {target === "custom" && <label className="block text-sm">IP или домен
            <input className={inputStyle + " mt-1 block"} required value={address} maxLength={255} spellCheck={false} onChange={event=>setAddress(event.target.value)}/>
          </label>}
          {target !== "gateway" && <label className="block text-sm">Метод
            <select className="nexus-button mt-1 block" value={method} onChange={event=>setMethod(event.target.value as Method)}>
              <option value="icmp">ICMP RTT</option><option value="tcp">TCP connect · порт 443</option>
            </select>
          </label>}
          <label className="block text-sm">Длительность, с
            <input className={inputStyle + " mt-1 block w-24"} type="number" min={5} max={30} required value={seconds} onChange={event=>setSeconds(event.target.valueAsNumber)}/>
          </label>
        </>}
        {view !== "quality" && <label className={checkStyle}><input type="checkbox" checked={ipv6} onChange={event=>setIpv6(event.target.checked)}/>
          {view === "benchmark" ? "IPv6 для публичных DNS" : "IPv6 для шлюза, домена или предустановленной цели"}
        </label>}
      </fieldset>

      {view === "benchmark" && <details className="text-sm text-[var(--nexus-muted)]">
        <summary>Как измеряется DNS Benchmark</summary>
        <p>Запрашиваются A-записи example.com и example.net. Серии чередуют порядок резолверов. Между запросами пауза не менее 125 мс, один запрос ожидает до 1,2 с. В первой серии измеряется первый наблюдаемый ответ, состояние кешей неизвестно. При усечённом UDP используется TCP. Windows DNS Client применяет системную политику и кеш.</p>
        <p>Рекомендации сравнивают только одинаковые транспорт и семейство адресов. Задержки считаются среди успешных ответов, доля успеха — среди всех попыток. P95 на 4–10 попытках ориентировочный. Быстрый DNS не гарантирует меньший игровой ping или более высокую скорость загрузки.</p>
      </details>}
      <div className="space-y-1 text-sm text-[var(--nexus-muted)]" aria-label="Адресаты проверок">
        {view === "quality" ? <>
          {selectedStages.includes("local") && <p>Интерфейсы и маршруты читаются локально.</p>}
          {selectedStages.includes("gateway") && <p>ICMP · шлюз из таблицы маршрутов Windows.</p>}
          {selectedStages.includes("tcp") && <p>TCP 443 · 1.1.1.1 и 8.8.8.8. При одном доступном IPv6-маршруте используются 2606:4700:4700::1111 и 2001:4860:4860::8888.</p>}
          {selectedStages.includes("dns") && <p>DNS · example.com и example.net через Windows{externalDns ? " и Cloudflare · 1.1.1.1" : ""}.</p>}
          {selectedStages.includes("tls") && <p>TLS · example.com:443 через системное разрешение имени.</p>}
          {selectedStages.includes("traffic") && <p>Трафик · чтение счётчиков Windows.</p>}
        </> : view === "benchmark" ? <p>Имена example.com и example.net отправляются только выбранным резолверам. Системный DNS может использовать кеш.</p>
          : <p>{target === "gateway" ? "Локальный шлюз из таблицы Windows." : target === "preset" ? ipv6 ? "Адресат 2606:4700:4700::1111." : "Адресат 1.1.1.1." : "Запросы к указанному узлу. Имя разрешается системным DNS."} До одного запроса в секунду.</p>}
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <button type="submit" className="nexus-button nexus-button--primary" disabled={busy || (view==="quality" && !selectedStages.length) || (view==="benchmark" && !dns.length && !custom.trim())}>
          {view === "benchmark" ? "Запустить сравнение DNS" : view === "quality" ? "Запустить диагностику" : "Начать измерения"}
        </button>
        {active?.can_cancel && active.status !== "cancelling" && <button type="button" className="nexus-button" onClick={()=>
          void invoke("core_cancel_operation",{id:active.id}).catch(error=>setError(err(error)))}>Отменить</button>}
      </div>
    </form>
    {(active || pending) && <div role="status" className="flex flex-wrap items-center gap-3">
      {active?.status==="cancelling" ? "Останавливаем…" : active?.stage ?? "Подготовка…"}
      {active?.progress != null && <progress aria-label="Прогресс проверки" max={100} value={active.progress}/>}
    </div>}
    {error && <p role="alert" className="nexus-message nexus-message--error">{error}</p>}
    {notice && <p role="status" className="break-all">{notice}</p>}
    {result && <>
      <div className="flex flex-wrap items-center gap-2 text-sm">
        <span className="grow">{new Date(result.obtained_at).toLocaleString("ru-RU")} · {ms(result.elapsed_ms)}</span>
        <label>Формат <select className="nexus-button" value={format} disabled={exporting} onChange={event=>setFormat(event.target.value as ReportFormat)}>
          <option value="csv">CSV</option><option value="json">JSON</option><option value="html">HTML</option>
        </select></label>
        <button type="button" className="nexus-button" disabled={exporting} onClick={()=>void exportReport()}>Экспорт локального отчёта</button>
        <p className="w-full text-xs text-[var(--nexus-muted)]">Подробный отчёт может содержать IP и сведения об интерфейсах. История сохраняет сводку.</p>
      </div>
      {result.benchmark && <BenchmarkTable rows={result.benchmark}/>}
      {result.quality_status && <p className={statusColor(result.quality_status)}>Сводка подключения · {statusLabels[result.quality_status]}</p>}
      {result.steps && <div className="grid gap-3 lg:grid-cols-2" aria-label="Этапы отчёта">{result.steps.map(step=>
        <article className="tactical-card rounded-xl p-3" key={step.title}>
          <h3 className="font-medium">{step.title}</h3>
          <p className={statusColor(step.status)}>{statusLabels[step.status]}{step.status!=="NotTested" && " · " + ms(step.elapsed_ms)}</p>
          <p className="text-sm">{step.detail}</p>
        </article>)}</div>}
      {result.findings && <section className="space-y-2" aria-label="Выводы диагностики">
        <h3 className="font-semibold">Выводы и рекомендации</h3>
        {result.findings.map(finding=><article className="tactical-card rounded-xl p-3 text-sm" key={finding.title}>
          <h4 className="font-medium">{finding.title}</h4><p className={statusColor(finding.status)}>{statusLabels[finding.status]} · достоверность {finding.confidence.toLowerCase()}</p>
          <p>{finding.evidence}</p>
          <details><summary>Рекомендация и ограничения</summary><p>{finding.action}</p><p>{finding.alternatives}</p><p>{finding.limit}</p></details>
        </article>)}
      </section>}
      {result.latency && <LatencyChart value={result.latency}/>}
      {result.rows.length > 0 && <ReportDetails rows={result.rows} key={result.id}/>}
    </>}
  </section>;
}

function statusColor(status: Status) {
  return status === "Healthy" ? "text-emerald-300" : status === "Critical" || status === "Unavailable" ? "text-rose-300" :
    status === "Warning" ? "text-amber-300" : "text-[var(--nexus-muted)]";
}

const counters: [keyof Pick<Benchmark,"total"|"successful"|"errors"|"timeouts"|"success_pct">,string][] = [
  ["total","Попыток"],["successful","Успешно"],["errors","Ошибок"],["timeouts","Таймауты"],["success_pct","Успех, %"],
];
function BenchmarkTable({rows}: {rows: Benchmark[]}) {
  type Sort = keyof Stats | typeof counters[number][0] | "label" | "protocol" | "first" | "repeated";
  const [sort,setSort] = useState<{key:Sort; descending:boolean}>({key:"success_pct",descending:true});
  const select = (key:Sort) => setSort({key,descending:sort.key===key ? !sort.descending : key==="success_pct"||key==="successful"});
  const keyFor = (row:Benchmark,key:Sort) => key==="first"||key==="repeated" ? row[key].median :
    key in row.stats ? row.stats[key as keyof Stats] : row[key as keyof Pick<Benchmark,"label"|"protocol"|"total"|"successful"|"errors"|"timeouts"|"success_pct">];
  const ordered = [...rows].sort((a,b)=>{
    const first=keyFor(a,sort.key), other=keyFor(b,sort.key);
    if (first == null || other == null) return first == null && other == null ? 0 : first == null ? 1 : -1;
    return (typeof first==="string" ? first.localeCompare(String(other),"ru") : first-Number(other)) * (sort.descending ? -1 : 1);
  });
  const max = Math.max(1,...rows.map(row=>row.stats.median ?? 0));
  const columns: [Sort,string][] = [["label","Резолвер"],["protocol","Транспорт"],...counters,...metrics,["first","Первый · мед."],["repeated","Повтор · мед."]];
  return <>
    <div className="space-y-2" aria-label="Сравнение медианных задержек">
      {ordered.filter(row=>row.stats.median!=null).map(row=><div className="grid gap-1 text-xs sm:grid-cols-[10rem_1fr_5rem]" key={row.endpoint ?? row.label}>
        <span className="break-words">{row.label}
          {row.endpoint && <span className="block text-[var(--nexus-muted)]">{row.endpoint}</span>}
          <span className="block text-[var(--nexus-muted)]">{row.protocol}{row.successful < row.total && " · неполная выборка"}</span>
        </span>
        <div className="h-3 overflow-hidden rounded bg-slate-800"><div className="h-full rounded bg-gradient-to-r from-cyan-400 to-violet-500"
          style={{width:((row.stats.median ?? 0)/max*100)+"%"}}/></div><span>{ms(row.stats.median)}</span>
      </div>)}
    </div>
    <div className="overflow-x-auto">
      <table className="w-full text-left text-xs"><thead><tr>
        {columns.map(([key,label])=><th key={key} className="p-2" aria-sort={sort.key===key?(sort.descending?"descending":"ascending"):undefined}>
          <button type="button" className="whitespace-nowrap" onClick={()=>select(key)}>{label}{sort.key===key && (sort.descending?" ↓":" ↑")}</button>
        </th>)}
      </tr></thead><tbody>
        {ordered.map(row=><tr className="border-t border-[var(--nexus-border)] align-top" key={row.endpoint ?? row.label}>
          <td className="p-2"><strong>{row.label}</strong><p>{row.endpoint ?? "Адрес определяет Windows"}</p>
            {row.recommendation.map(note=><p key={note}>{note}</p>)}
            {Object.entries(row.failures).map(([code,count])=><p className="text-amber-300" key={code}>{code} · {count}</p>)}
          </td>
          <td className="p-2">{row.protocol}</td>
          {counters.map(([key])=><td className="p-2" key={key}>{key==="success_pct"?row[key].toFixed(1):row[key]}</td>)}
          {metrics.map(([key])=><td className="whitespace-nowrap p-2" key={key}>{ms(row.stats[key])}</td>)}
          <td className="whitespace-nowrap p-2">{ms(row.first.median)}</td><td className="whitespace-nowrap p-2">{ms(row.repeated.median)}</td>
        </tr>)}
      </tbody></table>
    </div>
  </>;
}

function LatencyChart({value}: {value:Latency}) {
  const max = Math.max(1,value.stats.max ?? 1);
  const names: Record<string,string> = {reply:"Ответ",timeout:"Таймаут",connection_error:"Ошибка соединения",unavailable:"Недоступно"};
  return <section className="tactical-card space-y-2 rounded-xl p-3 text-sm" aria-label="График задержки">
    <h3 className="font-medium">{value.method==="icmp"?"ICMP RTT":"TCP connect"} · {value.target}</h3>
    <p>{value.responses}/{value.points.length} успешных измерений · {value.response_pct.toFixed(1)}% · таймаутов {value.timeouts}</p>
    <div className="flex h-28 items-end gap-1" aria-label="Задержка по времени">
      {value.points.map((point,index)=><span key={index} className={point.elapsed_ms==null?"min-w-0 flex-1 border-t border-dashed border-amber-400":"min-w-0 flex-1 rounded-t bg-gradient-to-t from-violet-600 to-cyan-400"}
        title={new Date(point.time_ms).toLocaleTimeString("ru-RU") + " · " + (point.elapsed_ms == null ? names[point.outcome] ?? point.outcome : ms(point.elapsed_ms))}
        style={{height:point.elapsed_ms==null?"5%":Math.max(4,point.elapsed_ms/max*100)+"%"}}/>)}
    </div>
    <div className="flex flex-wrap gap-x-3">{metrics.map(([key,label])=><span key={key}>{label} {ms(value.stats[key])}</span>)}</div>
    {value.responses < 20 && <p className="text-[var(--nexus-muted)]">P95 ориентировочный при короткой серии. Разброс равен максимуму минус минимум.</p>}
    {value.method==="icmp" && <p className="text-[var(--nexus-muted)]">Без успешного ICMP-ответа · {(100-value.response_pct).toFixed(1)}%. Сюда входят таймауты и другие отказы.</p>}
    <details><summary>Отдельные измерения</summary><ol className="mt-2 grid gap-1 sm:grid-cols-2">{value.points.map((point,index)=>
      <li key={index}>{new Date(point.time_ms).toLocaleTimeString("ru-RU")} · {point.elapsed_ms==null ? names[point.outcome] ?? point.outcome : ms(point.elapsed_ms)}</li>)}</ol></details>
  </section>;
}

function ReportDetails({rows}: {rows:Row[]}) {
  const [page,setPage] = useState(0);
  const slice=rows.slice(page*40,page*40+40);
  return <details><summary>Измерения и параметры Windows · {rows.length}</summary>
    <dl className="grid gap-2 py-2">{slice.map((row,index)=><div className="grid min-w-0 gap-1 border-b border-[var(--nexus-border)] py-1 text-sm sm:grid-cols-2" key={index}>
      <dt>{row.section} · {row.field}</dt><dd className="break-all">{row.value}</dd>
    </div>)}</dl>
    {rows.length>40&&<div className="flex items-center gap-3">
      <button type="button" className="nexus-button" disabled={page===0} onClick={()=>setPage(page-1)}>Назад</button>
      <small>{page+1} / {Math.ceil(rows.length/40)}</small>
      <button type="button" className="nexus-button" disabled={(page+1)*40>=rows.length} onClick={()=>setPage(page+1)}>Далее</button>
    </div>}
  </details>;
}
