import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { copyTextToClipboard } from "../../lib/studio";
import type { OperationKind } from "../../lib/auroraCore";
import { useCoreOperations } from "../../hooks/useCoreOperations";
import { isActive, operationLabels } from "../../lib/auroraCore";

export type IntelligenceView = "ip" | "dns" | "tls";
type Resolver = "system" | "custom" | "cloudflare" | "google" | "quad9";
type Request =
  | { type: "local" }
  | { type: "public_ip"; address: string; current: boolean }
  | { type: "dns"; name: string; record_type: string; resolver: { kind: Resolver; address?: string } }
  | { type: "tls"; target: string };
type Row = { section: string; field: string; value: string; ttl?: number };
type Result = { id: string; obtained_at: number; elapsed_ms: number; rows: Row[] };

const recordTypes = ["A", "AAAA", "CNAME", "MX", "TXT", "NS", "SOA", "PTR", "SRV", "CAA"];
const kinds: Record<Request["type"], OperationKind> = {
  local: "network_interfaces", public_ip: "network_ip", dns: "network_dns", tls: "network_tls",
};

const title = { ip: "IP Intelligence", dns: "DNS Lookup", tls: "SSL Inspector" };

function errorMessage(error: unknown) {
  return typeof error === "object" && error && "message" in error ? String(error.message) : String(error);
}

export function NetworkIntelligence({ view }: { view: IntelligenceView }) {
  const [mode, setMode] = useState<"local" | "public" | "current">("local");
  const [input, setInput] = useState("");
  const [rr, setRr] = useState("A");
  const [resolver, setResolver] = useState<Resolver>("system");
  const [server, setServer] = useState("");
  const [requestType, setRequestType] = useState<Request["type"]>();
  const [result, setResult] = useState<Result>();
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const [pending, setPending] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [offset, setOffset] = useState(0);
  const generation = useRef(0);
  const { items } = useCoreOperations();
  const kind = requestType ? kinds[requestType] : view === "dns" ? "network_dns" : view === "tls" ? "network_tls" : mode === "local" ? "network_interfaces" : "network_ip";
  const operation = items.find(entry => entry.kind === kind && isActive(entry.status));

  useEffect(() => () => { generation.current++; }, []);

  function clear() {
    generation.current++;
    setResult(undefined);
    setPending(false);
    setOffset(0);
    setError("");
    setMessage("");
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const request: Request = view === "ip"
      ? mode === "local" ? { type: "local" } : { type: "public_ip", address: mode === "current" ? "" : input.trim(), current: mode === "current" }
      : view === "dns" ? { type: "dns", name: input.trim(), record_type: rr, resolver: { kind: resolver, address: resolver === "custom" ? server.trim() : undefined } }
      : { type: "tls", target: input.trim() };
    clear();
    const revision = generation.current;
    setRequestType(request.type);
    setPending(true);
    try {
      const response = await invoke<Result>("network_inspect", { request });
      if (revision === generation.current) setResult(response);
    } catch (error) {
      if (revision === generation.current) setError(errorMessage(error));
    } finally {
      if (revision === generation.current) setPending(false);
    }
  }

  async function save(id: string) {
    setExporting(true);
    setMessage("");
    const revision = generation.current;
    try {
      const directory = await invoke<string | null>("archive_pick_folder", { title: "Папка для локального сетевого отчёта" });
      if (directory && revision === generation.current) {
        const path = await invoke<string>("network_export", { id, directory });
        if (revision === generation.current) setMessage("Отчёт сохранён · " + path);
      }
    } catch (error) {
      if (revision === generation.current) setError(errorMessage(error));
    } finally {
      if (revision === generation.current) setExporting(false);
    }
  }

  return <section className="nexus-panel p-4 space-y-4 min-w-0" aria-label={title[view]}>
    <h2 className="text-base font-semibold">{title[view]}</h2>
    <form onSubmit={event => void submit(event)} className="space-y-3">
      {view === "ip" && <label className="flex flex-wrap items-center gap-2">
        Режим
        <select className="nexus-button text-sm" value={mode} disabled={pending || exporting} onChange={event => {
          clear(); setInput(""); setMode(event.target.value as typeof mode); setRequestType(undefined);
        }}>
          <option value="local">Локальные интерфейсы</option>
          <option value="public">Указанный публичный IP</option>
          <option value="current">Мой публичный IP</option>
        </select>
      </label>}
      <p className="text-sm text-[var(--nexus-muted)]">
        {view === "ip" && (mode === "local" ? "Чтение сети Windows без внешних запросов." : <>
          {mode === "current" && "ipify определит выходной IP. "}
          Публичный IP будет передан RIPEstat, обратное имя запрашивается через DNS Windows. Геолокация узла приблизительна. Держатель ASN и ваш провайдер могут различаться.
        </>)}
        {view === "dns" && (resolver === "system" ? "Системный DNS-клиент Windows применяет свои правила разрешения и кеш." :
          "Имя запроса передаётся выбранному резолверу. Для внутренних доменов используйте системный DNS.")}
        {view === "tls" && "Выполняется TLS-рукопожатие с указанным узлом. Путь и параметры URL не передаются."}
      </p>
      <div className="flex flex-wrap items-end gap-2">
        {(view !== "ip" || mode === "public") && <label className="flex min-w-0 grow flex-col gap-1 text-sm">
          {view === "ip" ? "Публичный IP" : view === "tls" ? "Домен или HTTPS-адрес" : "Домен или IP для PTR"}
          <input className="min-w-0 rounded-md border border-[var(--nexus-border)] bg-transparent p-2" value={input} required
            disabled={pending || exporting} maxLength={view === "tls" ? 4096 : 240} spellCheck={false} autoComplete="off"
            onChange={event => { clear(); setInput(event.target.value); }} />
        </label>}
        {view === "dns" && <>
          <label className="flex flex-col gap-1 text-sm">Запись
            <select className="nexus-button" value={rr} disabled={pending || exporting} onChange={event => { clear(); setRr(event.target.value); }}>
              {recordTypes.map(type => <option key={type}>{type}</option>)}
            </select>
          </label>
          <label className="flex flex-col gap-1 text-sm">Резолвер
            <select className="nexus-button" value={resolver} disabled={pending || exporting} onChange={event => {
              clear(); setResolver(event.target.value as Resolver);
            }}>
              <option value="system">Системный</option><option value="custom">Пользовательский</option>
              <option value="cloudflare">Cloudflare · 1.1.1.1</option><option value="google">Google · 8.8.8.8</option><option value="quad9">Quad9 · 9.9.9.9</option>
            </select>
          </label>
          {resolver === "custom" && <label className="flex flex-col gap-1 text-sm">IP резолвера
            <input className="rounded-md border border-[var(--nexus-border)] bg-transparent p-2" value={server} required maxLength={45}
              spellCheck={false} disabled={pending || exporting} onChange={event => { clear(); setServer(event.target.value); }} />
          </label>}
        </>}
        <button type="submit" className="nexus-button nexus-button--primary" disabled={pending || !!operation || exporting}>
          {view === "ip" ? mode === "local" ? "Прочитать интерфейсы" : mode === "current" ? "Определить через ipify и RIPEstat" : "Запросить RIPEstat" :
            view === "dns" ? "Выполнить DNS-запрос" : "Проверить сертификат"}
        </button>
        {operation?.can_cancel && operation.status !== "cancelling" && <button type="button" className="nexus-button" onClick={() => {
          void invoke("core_cancel_operation", { id: operation.id }).catch(error => setError(errorMessage(error)));
        }}>Отменить</button>}
      </div>
    </form>
    {(pending || operation) && <p role="status">{operation?.status === "cancelling" ? operationLabels.cancelling : operation?.stage ?? "Запрос выполняется…"}</p>}
    {error && <p className="nexus-message nexus-message--error" role="alert">{error}</p>}
    {message && <p className="break-all text-sm" role="status">{message}</p>}
    {result && <>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-sm text-[var(--nexus-muted)]">{new Date(result.obtained_at).toLocaleString("ru-RU")} · {result.elapsed_ms} мс</span>
        <button type="button" disabled={exporting} className="nexus-button" title="Локальный CSV включает показанные адреса и значения записей" onClick={() => void save(result.id)}>
          Экспорт показанных данных в CSV
        </button>
      </div>
      <div className="max-w-full overflow-x-auto">
        <table className="w-full min-w-96 text-left text-sm">
          <thead><tr><th className="p-2">Раздел</th><th className="p-2">Поле</th><th className="p-2">Значение</th><th className="p-2">TTL, с</th><th className="p-2">Действие</th></tr></thead>
          <tbody>{result.rows.slice(offset,offset + 40).map((row,index) => <tr key={offset + index} className="border-t border-[var(--nexus-border)] align-top">
            <td className="p-2">{row.section}</td><td className="p-2 break-all">{row.field}</td><td className="p-2 break-all whitespace-pre-wrap">{row.value}</td><td className="p-2">{row.ttl ?? "—"}</td>
            <td className="p-2"><button type="button" className="nexus-button" onClick={() => {
              void copyTextToClipboard(row.value).then(() => setMessage("Значение скопировано."), error => setError(errorMessage(error)));
            }}>Копировать</button></td>
          </tr>)}</tbody>
        </table>
      </div>
      {result.rows.length > 40 && <div className="flex flex-wrap items-center gap-2">
        <button type="button" className="nexus-button" disabled={!offset} onClick={() => setOffset(offset - 40)}>Назад</button>
        <span>{offset + 1}–{Math.min(offset + 40,result.rows.length)} из {result.rows.length}</span>
        <button type="button" className="nexus-button" disabled={offset + 40 >= result.rows.length} onClick={() => setOffset(offset + 40)}>Далее</button>
      </div>}
    </>}
  </section>;
}
