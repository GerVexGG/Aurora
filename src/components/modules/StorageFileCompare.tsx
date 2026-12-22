import { useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { message } from "../../lib/auroraCore";
import { copyTextToClipboard, formatBytes } from "../../lib/studio";
import { Running } from "./StorageIntelligence";
import { csvExport, FileFields, type ChosenFile } from "./StorageFileDetails";

interface Basic { size:number; modified:number|null; content_type:string; sha256:string|null }
interface Line { tag:"equal"|"delete"|"insert"|"gap"; old:number|null; new:number|null; value:string }
interface Result {
  result_id:string; indexed_source:boolean; status:"identical"|"equivalent"|"different"|"partial"; elapsed_ms:number; bytes_read:number;
  left:Basic; right:Basic; matched_prefix:number|null;
  hex:{first_difference:number;offset:number;left:number[];right:number[]}|null;
  text:{equivalent:boolean;lines:Line[];added:number;removed:number;truncated:boolean;approximate:boolean}|null;
}
type Mode = "quick"|"binary"|"text";
const languages = { auto:"Авто · UTF-8 или BOM",utf8:"UTF-8",utf16_le:"UTF-16 LE",utf16_be:"UTF-16 BE",windows1251:"Windows-1251" };
const labels: Record<Result["status"],string> = {identical:"Identical · совпали побайтово",equivalent:"Тексты совпали по выбранным правилам",different:"Different · различаются",partial:"Partial · результат в пределах выбранного режима"};

function Hex({ value }: { value: NonNullable<Result["hex"]> }) {
  function bytes(arr:number[],other:number[],start:number) {
    return <>{Array.from({length:16},(_,column)=>{
      const i=start+column,n=arr[i];
      return <span key={i} className={n===other[i]?"":"avs-diff-mark"}>{n===undefined?"  ":n.toString(16).toUpperCase().padStart(2,"0")}{" "}</span>;
    })}{" │ "}{arr.slice(start,start+16).map(n=>n>=32&&n<127?String.fromCharCode(n):".").join("")}</>;
  }
  return <section><h3>Первое различие на смещении {value.first_difference.toLocaleString("ru")} Б</h3>
    <div className="avs-file-table avs-hex"><table><thead><tr><th>Смещение</th><th>A · HEX и ASCII</th><th>B · HEX и ASCII</th></tr></thead>
      <tbody>{Array.from({length:Math.ceil(Math.max(value.left.length,value.right.length)/16)},(_,i)=><tr key={i}>
        <td>0x{(value.offset+i*16).toString(16).toUpperCase()}</td><td>{bytes(value.left,value.right,i*16)}</td><td>{bytes(value.right,value.left,i*16)}</td>
      </tr>)}</tbody></table></div>
  </section>;
}
type Pair = [Line | undefined, Line | undefined];
function paired(lines: Line[]): Pair[] {
  const rows: Pair[] = [];
  let removed: Line[] = [], added: Line[] = [];
  function flush() {
    for (let i=0;i<Math.max(removed.length,added.length);i++) rows.push([removed[i],added[i]]);
    removed=[];added=[];
  }
  for(const line of lines) {
    if(line.tag==="delete") removed.push(line);
    else if(line.tag==="insert") added.push(line);
    else {flush();rows.push([line,line]);}
  }
  flush();
  return rows;
}
function TextDiff({ value }: { value: NonNullable<Result["text"]> }) {
  const [split,setSplit]=useState(true);
  const [jump,setJump]=useState(-1);
  const root=useRef<HTMLDivElement>(null);
  function navigate(step:number) {
    const nodes=Array.from(root.current?.querySelectorAll<HTMLElement>("[data-start-diff]")??[]);
    if(!nodes.length)return;
    const next=jump<0?(step<0?nodes.length-1:0):(jump+step+nodes.length)%nodes.length;
    setJump(next);
    nodes[next].scrollIntoView({block:"nearest"});
  }
  function keyboard(e:KeyboardEvent) {
    if (e.key==="F7"){e.preventDefault();navigate(e.shiftKey?-1:1);}
  }
  const line=(file:Line|undefined)=>file?.tag==="gap"?"⋯":file?.value.replace(/\r?\n$/, "")??"";
  const starts=(present:boolean,index:number,changes:boolean[])=>present&&(index===0||!changes[index-1]);
  const pairs=split?paired(value.lines):[];
  const changes=split?pairs.map(([a,b])=>a?.tag==="delete"||b?.tag==="insert"):value.lines.map(l=>l.tag==="delete"||l.tag==="insert");
  return <section className="avs-meta">
    <p>+{value.added} добавлено · −{value.removed} удалено{value.truncated?" · показ ограничен":""}{value.approximate?" · приближённый diff":""}</p>
    {changes.length===0 && <p className="avs-tool-muted">Строки совпали с учётом настроек текстового сравнения.</p>}
    <div className="avs-tool-actions">
      <button type="button" className="nexus-button" aria-pressed={split} onClick={()=>{setSplit(true);setJump(-1);}}>Рядом</button>
      <button type="button" className="nexus-button" aria-pressed={!split} onClick={()=>{setSplit(false);setJump(-1);}}>Unified</button>
      <button type="button" className="nexus-button" onClick={()=>navigate(-1)}>Предыдущее отличие</button>
      <button type="button" className="nexus-button" onClick={()=>navigate(1)}>Следующее отличие</button>
    </div>
    <div className="avs-file-table avs-text-diff" tabIndex={0} onKeyDown={keyboard} ref={root}>
      {split ? <table><thead><tr><th colSpan={2}>Файл A</th><th colSpan={2}>Файл B</th></tr></thead>
        <tbody>{pairs.map(([a,b],i)=><tr key={i} data-start-diff={starts(changes[i],i,changes)||undefined}>
          <td>{a?.old}</td><td data-change={a?.tag}>{line(a)}</td><td>{b?.new}</td><td data-change={b?.tag}>{line(b)}</td>
        </tr>)}</tbody></table>
      : <table><thead><tr><th>A</th><th>B</th><th>Δ</th><th>Строка</th></tr></thead>
        <tbody>{value.lines.map((entry,i)=><tr key={i} data-start-diff={starts(changes[i],i,changes)||undefined}>
          <td>{entry.old}</td><td>{entry.new}</td><td>{entry.tag==="delete"?"−":entry.tag==="insert"?"+":""}</td><td data-change={entry.tag}>{line(entry)}</td>
        </tr>)}</tbody></table>}
    </div>
  </section>;
}

export function StorageFileCompare({ files, change }: { files:[ChosenFile|null,ChosenFile|null];change:(files:[ChosenFile|null,ChosenFile|null])=>void }) {
  const [mode,setMode]=useState<Mode>("binary");
  const [options,setOptions]=useState({left_encoding:"auto",right_encoding:"auto",spaces:false,case:false,line_endings:true});
  const [sha,setSha]=useState(false);
  const [status,setStatus]=useState("");
  const [error,setError]=useState("");
  const [note,setNote]=useState("");
  const [busy,setBusy]=useState(false);
  const [picking,setPicking]=useState(false);
  const [exporting,setExporting]=useState(false);
  const fileKey=JSON.stringify(files.map(file=>file?.input));
  const [last,setLast]=useState<{key:string;result:Result}>();
  const result=last?.key===fileKey?last.result:undefined;
  async function pick(slot?:0|1){
    setPicking(true);setError("");
    try{
      const values=await invoke<Array<{key:number;name:string;path:string}>>("storage_compare_pick");
      const selected=values.map(value=>({input:{kind:"picked",key:value.key} as const,name:value.name,path:value.path}));
      if(selected.length===0)return;
      if(slot!==undefined) {
        if(selected.length!==1){setError("Для замены выберите один файл.");return;}
        const next:[ChosenFile|null,ChosenFile|null]=[...files];next[slot]=selected[0];change(next);
      } else change([selected[0],selected[1]??null]);
    }catch(cause){setError(message(cause));}
    finally{setPicking(false);}
  }
  async function compare(event:FormEvent){
    event.preventDefault();
    if(!files[0]||!files[1])return;
    setBusy(true);setLast(undefined);setError("");setStatus("");setNote("");
    try{
      const result=await invoke<Result>("storage_file_compare",{request:{left:files[0].input,right:files[1].input,mode,sha,options}});
      setLast({key:fileKey,result});
    }catch(cause){
      const category=cause && typeof cause==="object" && "category" in cause ? cause.category:null;
      setStatus(category==="cancelled"?"Cancelled":category==="unsupported"||category==="access_denied"||category==="not_found"||category==="resource_busy"?"Unavailable":"Failed");
      setError(message(cause));
    }finally{setBusy(false);}
  }
  async function save(){
    setExporting(true);
    try{
      const path=await csvExport("storage_compare_export",{resultId:result?.result_id},result?.text?"Сохранить CSV с текстом различий":"Сохранить сравнение");
      if(path)setNote(path);
    }catch(cause){setError(message(cause));}finally{setExporting(false);}
  }

  return <section className="nexus-panel avs-tool-panel" aria-label="Сравнение файлов">
    <header><div><h2>Сравнение файлов</h2></div>
      <button type="button" className="nexus-button" disabled={busy||picking} onClick={()=>void pick()}>Выбрать два файла</button>
      <button type="button" className="nexus-button" disabled={busy||picking} onClick={()=>{change([null,null]);setLast(undefined);setError("");}}>Очистить</button>
    </header>
    <div className="avs-image-pair avs-compare-selected">{([0,1] as const).map(slot=><div key={slot}>
      <strong>{slot===0?"Файл A":"Файл B"}</strong>
      <p title={files[slot]?.path}>{files[slot]?.path??"Файл не выбран"}</p>
      <button type="button" className="nexus-button" disabled={busy||picking} onClick={()=>void pick(slot)}>{files[slot]?"Заменить":"Выбрать"} {slot===0?"A":"B"}</button>
    </div>)}</div>
    <form className="avs-meta" onSubmit={event=>void compare(event)}>
      <div className="avs-tool-filters"><select aria-label="Режим сравнения" value={mode} onChange={event=>setMode(event.target.value as Mode)} disabled={busy}>
        <option value="quick">Быстрое</option><option value="binary">Побайтовое</option><option value="text">Текст</option>
      </select><label><input type="checkbox" checked={sha} disabled={busy} onChange={event=>setSha(event.target.checked)} />{" "}Вычислить SHA-256</label>
      <button className="nexus-button nexus-button--primary" disabled={busy||!files[0]||!files[1]}>Сравнить файлы</button></div>
      {mode==="text" && <div className="avs-tool-filters">
        {(["left_encoding","right_encoding"] as const).map((key,index)=><label key={key}>Кодировка {index===0?"A":"B"}{" "}
          <select value={options[key]} disabled={busy} onChange={event=>setOptions({...options,[key]:event.target.value})}>
            {Object.entries(languages).map(([key,value])=><option value={key} key={key}>{value}</option>)}
          </select>
        </label>)}
        {([["spaces","Игнорировать пробелы"],["case","Игнорировать регистр"],["line_endings","Игнорировать CRLF/LF"]] as const).map(([key,label])=>
          <label key={key}><input type="checkbox" checked={options[key]} disabled={busy} onChange={event=>setOptions({...options,[key]:event.target.checked})} />{" "}{label}</label>)}
      </div>}
    </form>
    <Running kind="storage_compare" />
    {error&&<p role="alert" className="nexus-message nexus-message--error">{status?status+" · ":""}{error}</p>}
    {result&&<>
      <strong>{labels[result.status]} · {result.elapsed_ms} мс</strong>
      {result.indexed_source && <small>Сравнение относится к файлам, открытым во время операции.</small>}
      <p>Разница размеров {Math.abs(result.left.size-result.right.size).toLocaleString("ru")} Б · прочитано {formatBytes(result.bytes_read)}
        {result.matched_prefix!==null&&" · совпавший префикс "+result.matched_prefix.toLocaleString("ru")+" Б"}</p>
      <div className="avs-image-pair avs-compare-selected">{[result.left,result.right].map((data,index)=><div key={index}>
        <strong>{index===0?"A":"B"}</strong><FileFields data={{logical_size:data.size,modified:data.modified,kind:data.content_type,"SHA-256":data.sha256}}
          copy={value=>{void copyTextToClipboard(value).then(()=>setNote("Скопировано")).catch(cause=>setError(message(cause)));}} />
      </div>)}</div>
      {result.hex&&<Hex value={result.hex}/>}
      {result.text&&<TextDiff key={result.result_id} value={result.text}/>}
      <button type="button" className="nexus-button w-fit" disabled={exporting} onClick={()=>void save()}>{result.text?"Экспорт текста различий":"Экспорт сравнения"}</button>
    </>}
    {note&&<p role="status" className="break-all">{note}</p>}
  </section>;
}

