import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { message } from "../../lib/auroraCore";
import { copyTextToClipboard, formatBytes } from "../../lib/studio";
import { Pagination, Running } from "./StorageIntelligence";
import { csvExport, type FileInput } from "./StorageFileDetails";

interface Summary { result_id:string; archive_size:number; files:number; directories:number; declared_entries:number; declared_bytes:string; compressed_bytes:string;
  ratio:number|null; encrypted:number; zip64:boolean; duplicate_names:boolean; warnings:number; elapsed_ms:number }
interface Entry { id:number; name:string; path:string; size:string; compressed:string; ratio:number|null; crc32:string; modified:string|null; method:string;
  encrypted:boolean; directory:boolean; warnings:string[] }
interface Page { entries:Entry[];total:number }
function percentage(value: number | null) { return value == null ? "—" : value.toFixed(1) + "%"; }

export function StorageZipInspector({ input }: { input: FileInput }) {
  const [archive, setArchive] = useState<Summary>();
  const [page, setPage] = useState<Page>();
  const [file, setFile] = useState<Entry>();
  const [offset, setOffset] = useState(0);
  const [query, setQuery] = useState("");
  const [extension, setExtension] = useState("");
  const [folder, setFolder] = useState("");
  const [sort, setSort] = useState("name");
  const [error, setError] = useState("");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [exporting, setExporting] = useState(false);
  const resultId = archive?.result_id;
  useEffect(() => {
    if (!resultId) return;
    let live = true;
    setPage(undefined); setFile(undefined);
    void invoke<Page>("storage_zip_page", { resultId, filter: { query, extension, folder, offset, sort } })
      .then(data => { if (live) setPage(data); }).catch(cause=> { if(live) setError(message(cause)); });
    return () => { live = false; };
  }, [resultId, query, extension, folder, offset, sort]);

  async function load() {
    setBusy(true); setError(""); setArchive(undefined); setNote(""); setOffset(0);
    try { setArchive(await invoke<Summary>("storage_zip_inspect",{ input })); }
    catch (cause) { setError(message(cause)); } finally { setBusy(false); }
  }
  async function save() {
    setExporting(true); setError("");
    try { const path = await csvExport("storage_zip_export", { resultId }); if(path) setNote(path); }
    catch (cause) { setError(message(cause)); } finally { setExporting(false); }
  }
  const copy = (value:string) => { void copyTextToClipboard(value).then(() => setNote("Скопировано")).catch(cause => setError(message(cause))); };

  return <div className="avs-meta">
    <div className="avs-tool-actions"><button type="button" className="nexus-button nexus-button--primary" disabled={busy} onClick={()=>void load()}>Прочитать ZIP</button>
      {archive && <button type="button" className="nexus-button" disabled={exporting} onClick={()=>void save()}>Экспорт списка</button>}</div>
    <Running kind="storage_zip_inspect" />
    {error && <p role="alert" className="nexus-message nexus-message--error">{error}</p>}
    {note && <p role="status">{note}</p>}
    {archive && <>
      <p>{formatBytes(archive.archive_size)} · {archive.files} файлов · {archive.directories} записей каталогов · Заявлено {archive.declared_bytes} Б · Сжатие {percentage(archive.ratio)}
        {" · "}{archive.zip64 ? "Zip64" : "ZIP"} · {archive.encrypted} зашифровано · {archive.elapsed_ms} мс</p>
      {archive.warnings>0 && <p className="avs-tool-warning" role="status">{archive.warnings} предупреждений структуры{archive.duplicate_names && " · повторяющиеся имена в центральном каталоге. У каждой записи свой номер. Всего записей " + archive.declared_entries}</p>}
      <p className="avs-tool-muted">CRC32 и размеры взяты из заголовков. Данные записей не проверялись и не распаковывались.</p>
      <form className="avs-tool-filters" onSubmit={event=>{
        event.preventDefault(); const data=new FormData(event.currentTarget);
        setOffset(0); setQuery(String(data.get("query")??"")); setExtension(String(data.get("extension")??"")); setFolder(String(data.get("folder")??""));
      }}>
        <input aria-label="Поиск в ZIP" name="query" placeholder="Имя или путь" maxLength={128} />
        <input aria-label="Расширение ZIP" name="extension" placeholder="Расширение" maxLength={25} />
        <input key={folder} aria-label="Папка ZIP" name="folder" placeholder="Вложенная папка" defaultValue={folder} maxLength={1024} />
        <select aria-label="Сортировка ZIP" value={sort} onChange={event=>{setOffset(0);setSort(event.target.value);}}>
          <option value="name">По пути</option><option value="size">По размеру</option><option value="compressed">По сжатому размеру</option>
        </select>
        <button className="nexus-button">Применить</button>
        {folder && <button type="button" className="nexus-button" onClick={()=>{setOffset(0);setFolder("");}}>Корень ZIP</button>}
      </form>
      {file && <section className="avs-tool-members"><strong>{file.path} · запись №{file.id + 1}</strong>
        <p>{file.method} · {file.modified ?? "Дата недоступна"} · CRC32 {file.crc32} · {file.encrypted ? "Зашифровано":"Без шифрования"}</p>
        {file.warnings.length>0 && <p className="avs-tool-warning">{file.warnings.join(" · ")}</p>}
        <div className="avs-tool-actions"><button type="button" className="nexus-button" onClick={()=>copy(file.name)}>Копировать имя</button>
          <button type="button" className="nexus-button" onClick={()=>copy(file.path)}>Копировать путь</button>
          {file.directory && !file.warnings.includes("Некорректный путь") && <button type="button" className="nexus-button" onClick={()=>{setOffset(0);setFolder(file.path.replace(/\/+$/,""));}}>Открыть папку</button>}</div>
      </section>}
      {page && <div className="avs-file-table"><table><thead><tr><th>Имя</th><th>Путь</th><th>Исх., Б</th><th>Сжат., Б</th><th>Сжатие</th><th>CRC32</th><th>Изменён</th><th>Метод</th><th>Шифр.</th></tr></thead>
        <tbody>{page.entries.map(entry=><tr key={entry.id}><td><button type="button" className="nexus-button" onClick={()=>setFile(entry)}>{entry.name || "Без имени"}</button></td>
          <td title={entry.path}>{entry.path}{entry.warnings.length>0 && " ⚠"}</td><td>{entry.size}</td><td>{entry.compressed}</td><td>{percentage(entry.ratio)}</td>
          <td>{entry.crc32}</td><td>{entry.modified ?? "—"}</td><td>{entry.method}</td><td>{entry.encrypted ? "Да":"Нет"}</td></tr>)}</tbody></table></div>}
      {page?.total===0 && <p>Записи по фильтру отсутствуют.</p>}
      {page && page.total>32 && <Pagination offset={offset} total={page.total} pageSize={32} change={setOffset} />}
    </>}
  </div>;
}

