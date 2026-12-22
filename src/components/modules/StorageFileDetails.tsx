import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Copy, Download } from "lucide-react";
import { message } from "../../lib/auroraCore";
import { copyTextToClipboard, formatBytes } from "../../lib/studio";

export type FileInput = { kind: "indexed"; scan_id: number; id: string } | { kind: "picked"; key: number };
export interface ChosenFile { input: FileInput; name: string; path: string }
export type DetailsTab = "overview" | "security" | "executable";
type Values = Record<string, unknown>;
const date = new Intl.DateTimeFormat("ru", { dateStyle: "medium", timeStyle: "short" });
const status: Record<string, string> = {
  valid: "Действительна", unsigned: "Встроенная подпись отсутствует", invalid: "Недействительна",
  untrusted: "Недоверенная", verification_unavailable: "Проверка недоступна", unsupported: "Формат проверки не поддерживается",
};
const labels: Record<string, string> = {
  name:"Имя", path:"Путь", extension:"Расширение", kind:"Тип содержимого", logical_size:"Логический размер",
  allocated:"Выделено на диске", created:"Создан", modified:"Изменён", accessed:"Последний доступ", attributes:"Атрибуты Windows",
  link_count:"Жёсткие ссылки", file_id:"Идентификатор файла", volume_id:"Идентификатор тома", reparse_tag:"Тег reparse point",
  cloud:"Состояние облачного файла", owner:"Владелец", owner_sid:"SID владельца", architecture:"Архитектура",
  pe_type:"Формат PE", header_bytes:"Размер заголовков", product:"Продукт", description:"Описание", file_version:"Версия файла",
  product_version:"Версия продукта",company:"Компания",code:"Код Windows",publisher:"Издатель",timestamp_ms:"Время подписи",scope:"Границы проверки",
  signature_status:"Проверка подписи", acl_status:"Дискреционный ACL",
};

export async function csvExport(command: string, args: Record<string, unknown>, title = "Сохранить CSV") {
  const directory = await invoke<string | null>("archive_pick_folder", { title });
  return directory && await invoke<string>(command, { ...args, directory });
}

export function FileFields({ data, copy }: { data: Values; copy: (value: string) => void }) {
  return <dl className="avs-meta">{Object.entries(data).flatMap(([key, value]) => {
    if (value === null || value === undefined || value === "") return [];
    const rendered = typeof value === "number" && ["created","modified","accessed","timestamp_ms"].includes(key)
      ? date.format(value)
      : typeof value === "number" && ["logical_size","allocated","header_bytes"].includes(key)
      ? formatBytes(value) + " (" + value.toLocaleString("ru") + " Б)"
      : Array.isArray(value) ? value.join(", ") : String(value);
    if (!rendered) return [];
    const label = labels[key] ?? key;
    return [<div className="avs-meta-field" key={key}><dt>{label}</dt><dd>{rendered}</dd>
      <button type="button" className="nexus-button" aria-label={"Копировать " + label} onClick={() => copy(rendered)}><Copy size={13} /></button>
    </div>];
  })}</dl>;
}

function Aces({ data }: { data: unknown }) {
  const rows = Array.isArray(data) ? data as Array<{ kind:string; sid?:string; mask?:string; inherited:boolean; ace_type:number; flags:number }> : [];
  if (!rows.length) return <p className="avs-tool-muted">Записи отсутствуют.</p>;
  return <div className="avs-file-table"><table><thead><tr><th>Правило</th><th>SID</th><th>Маска</th><th>Флаги</th></tr></thead>
    <tbody>{rows.map((row,index) => <tr key={index}><td>{row.kind === "allow" ? "Разрешить" : row.kind === "deny" ? "Запретить"
      : row.kind === "mandatory_label" ? "Метка целостности" : "ACE " + row.ace_type}</td><td>{row.sid ?? "—"}</td><td>{row.mask ?? "—"}</td>
      <td>{row.inherited ? "Унаследовано · " : ""}0x{row.flags.toString(16).padStart(2,"0")}</td></tr>)}</tbody></table></div>;
}

export function StorageFileDetails({ input, tab }: { input: FileInput; tab: DetailsTab }) {
  const [result, setResult] = useState<Values>();
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    let live = true;
    void invoke<{ value: Values }>("storage_file_details", { input, section: tab })
      .then(record => { if (live) setResult(record.value); })
      .catch(cause => { if (live) setError(message(cause)); });
    return () => { live = false; };
  }, [input, tab]);
  const copy = (value:string) => { void copyTextToClipboard(value).then(() => setNotice("Скопировано")).catch(cause => setError(message(cause))); };
  async function save() {
    setSaving(true); setError("");
    try {
      const path = await csvExport("storage_details_export", { input, section: tab }, tab === "security" ? "Сохранить сведения ACL и SID" : "Сохранить свойства файла");
      if (path) setNotice(path);
    } catch (cause) { setError(message(cause)); }
    finally { setSaving(false); }
  }
  const head = result && tab === "executable" ? { architecture: result.architecture, pe_type:result.pe_type, header_bytes:result.header_bytes,
    ...result.version as Values, ...result.signature as Values,
    signature_status:status[String((result.signature as Values).status)],
    status:undefined,
  } : result && tab === "security" ? {owner:result.owner,owner_sid:result.owner_sid,acl_status:result.acl_status === "null_acl" ? "NULL ACL" : "Доступен"} : result;
  return <div className="avs-meta">
    {!result && !error && <p role="status">Читаем свойства…</p>}
    {error && <p role="alert" className="nexus-message nexus-message--error">{error}</p>}
    {head && <FileFields data={head} copy={copy} />}
    {result && tab === "security" && <>
      <p className="avs-tool-muted">Записи ACL показывают правила объекта. Для эффективного доступа учитываются токен и группы пользователя.</p>
      <Aces data={result.aces} />
      <h3>Метки целостности</h3>{result.integrity_available ? <Aces data={result.integrity} /> : <p>Сведения Windows недоступны.</p>}
      {Boolean(result.truncated) && <p className="avs-tool-warning">Часть записей скрыта лимитом.</p>}
    </>}
    {result && tab === "executable" && <details><summary>Секции PE</summary>
      <div className="avs-file-table"><table><thead><tr><th>Имя</th><th>Размер в файле, Б</th><th>Виртуальный размер, Б</th></tr></thead>
        <tbody>{(result.sections as Array<{name:string;raw_bytes:number;virtual_bytes:number}>).map((row,i)=><tr key={i}><td>{row.name}</td><td>{row.raw_bytes}</td><td>{row.virtual_bytes}</td></tr>)}</tbody></table></div>
    </details>}
    {result && tab === "overview" && <p className="avs-tool-muted">Windows может обновлять дату последнего доступа с задержкой.</p>}
    {result && <button type="button" className="nexus-button w-fit" disabled={saving} onClick={() => void save()}><Download size={14} /> Экспорт свойств</button>}
    {notice && <p role="status">{notice}</p>}
  </div>;
}

