import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { message,isActive } from "../../lib/auroraCore";
import { useCoreOperations } from "../../hooks/useCoreOperations";
import { ENCODED_MAX, radix } from "../../lib/toolbox/converters";
import { Controls, Editor, Feedback, Import, OutputButtons, fileText, Toggle, useActions, useWorker } from "./shared";

type CodecResult={text:string;binary:boolean;size:number;bytes?:Uint8Array};
function Codec({codec}:{codec:"base64"|"hex"}) {
  const action=useActions(),work=useWorker();
  const [value,setValue]=useState(""),[source,setSource]=useState<{data:ArrayBuffer;name:string}>();
  const [out,setOut]=useState<CodecResult>(),[decode,setDecode]=useState(false);
  const [url,setUrl]=useState(false),[padding,setPadding]=useState(true),[upper,setUpper]=useState(false),
    [prefix,setPrefix]=useState(false),[sep,setSep]=useState("");
  function clear(){setValue("");setSource(undefined);setOut(undefined);action.setError("");}
  return <>
    <label className="tool-inline">Операция<select value={decode?"decode":"encode"} onChange={e=>{setDecode(e.target.value==="decode");clear();}}>
      <option value="encode">Кодировать текст или байты файла</option><option value="decode">Декодировать в байты и проверить UTF‑8</option>
    </select></label>
    <Controls>
      {codec==="base64"?<><Toggle checked={url} change={setUrl}>Base64URL</Toggle><Toggle checked={padding} change={setPadding}>С padding</Toggle></>:
        <><Toggle checked={upper} change={setUpper}>Прописные HEX-цифры</Toggle><Toggle checked={prefix} change={setPrefix}>Префикс 0x</Toggle>
        <label className="tool-inline">Разделитель<select value={sep} onChange={e=>setSep(e.target.value)}>
          <option value="">Без разделителя</option><option value=" ">Пробел</option><option value=":">Двоеточие</option><option value="-">Дефис</option>
        </select></label></>}
    </Controls>
    <div className="tool-split">
      <Editor label="Входные данные" value={value} limit={decode?ENCODED_MAX+2:2*1024*1024} change={data=>{setValue(data);setSource(undefined);setOut(undefined);}}/>
      <Editor label="Результат преобразования" value={out?.text??""} readOnly/>
    </div>
    <Controls>
      <Import label={decode?"Загрузить файл с кодированным текстом":"Загрузить байты файла"} limit={decode?ENCODED_MAX+2:2*1024*1024}
        loaded={(data,name)=>{setOut(undefined);if(decode){setValue(fileText(data));setSource(undefined);}else {setValue("");setSource({data,name});}}}/>
      {source&&<span>{source.name} · {source.data.byteLength} Б</span>}
      <button type="button" className="nexus-button" disabled={action.pending} onClick={()=>void action.run(async()=>{
        setOut(undefined);
        const file=source?.data.slice(0);
        setOut(await work<CodecResult>({tool:"codec",codec,input:value,file,decode,url,padding,upper,separator:sep,prefix},file?[file]:[]));
      })}>{decode?"Декодировать":"Кодировать"}</button>
    </Controls>
    {codec==="base64"&&<small>Base64 меняет представление байтов и не защищает содержимое.</small>}
    {out&&<p className="tool-feedback">{out.size} Б{out.binary?" · результат содержит двоичные данные. Сохраните байты в файл.":""}</p>}
    <OutputButtons value={out&&!out.binary?out.text:undefined} file={out?.bytes} kind={decode?"binary":"text"} clear={clear}
      swap={out&&!out.binary?()=>{setValue(out.text);setSource(undefined);setDecode(!decode);setOut(undefined);}:undefined}/>
    <Feedback {...action}/>
  </>;
}
export function Base64Tool(){return <Codec codec="base64"/>;}
const conversions=[["10-16","Decimal → HEX"],["16-10","HEX → Decimal"],["2-10","Binary → Decimal"],["10-2","Decimal → Binary"]];
export function HexTool() {
  const [view,setView]=useState("bytes");
  return <><Controls>
    <button type="button" className="nexus-button" aria-pressed={view==="bytes"} onClick={()=>setView("bytes")}>Байты и UTF‑8</button>
    <button type="button" className="nexus-button" aria-pressed={view==="radix"} onClick={()=>setView("radix")}>Системы счисления</button>
  </Controls>{view==="bytes"?<Codec codec="hex"/>:<Radix/>}</>;
}
function Radix() {
  const action=useActions();
  const [mode,setMode]=useState("10-16"),[value,setValue]=useState(""),[out,setOut]=useState<string>(),[upper,setUpper]=useState(false),[prefix,setPrefix]=useState(false);
  return <>
    <Controls><label className="tool-inline">Направление<select value={mode} onChange={e=>setMode(e.target.value)}>{conversions.map(([name,label])=><option value={name} key={name}>{label}</option>)}</select></label>
      <Toggle checked={upper} change={setUpper}>Прописные HEX-цифры</Toggle><Toggle checked={prefix} change={setPrefix}>Префикс 0x / 0b</Toggle>
    </Controls>
    <Editor label="Целое число" value={value} change={setValue} limit={4200} rows={3}/>
    <button type="button" className="nexus-button" onClick={()=>void action.run(()=>{
      const [from,to]=mode.split("-").map(Number) as (2|10|16)[];setOut(undefined);setOut(radix(value,from,to,upper,prefix));
    })}>Преобразовать число</button>
    <Editor label="Результат числа" value={out??""} readOnly rows={3}/>
    <OutputButtons value={out} clear={()=>{setValue("");setOut(undefined);}}/>
    <Feedback {...action}/>
  </>;
}

type Hash={hex:string;size:number;elapsed_ms:number};
const algs=[["sha256","SHA-256",64],["sha512","SHA-512",128],["sha1","SHA-1 · совместимость",40],["md5","MD5 · совместимость",32]] as const;
export function HashTool(){
  const action=useActions();
  const [input,setInput]=useState(""),[algorithm,setAlgorithm]=useState("sha256"),[file,setFile]=useState<string|null>(null);
  const [expected,setExpected]=useState(""),[out,setOut]=useState<(Hash&{algorithm:string})>();
  const {items}=useCoreOperations();
  const job=items.find(o=>o.kind==="toolbox_hash"&&isActive(o.status));
  useEffect(()=>()=>{void invoke("toolbox_hash_clear").catch(()=>{});},[]);
  const used=algs.find(row=>row[0]===out?.algorithm);
  const target=expected.trim().toLowerCase();
  const expectedValid=used&&target.length===used[2]&&/^[\da-f]+$/.test(target);
  return <>
    <Controls><label className="tool-inline">Алгоритм<select value={algorithm} onChange={e=>{setAlgorithm(e.target.value);setOut(undefined);}}>
      {algs.map(([id,name])=><option value={id} key={id}>{name}</option>)}
    </select></label><small>SHA‑1 и MD5 — устаревшие алгоритмы для совместимости и простых контрольных сумм.</small></Controls>
    <Editor label="Текст для хеширования" value={input} change={setInput}/>
    <Controls>
      <button type="button" className="nexus-button" disabled={action.pending||Boolean(job)} onClick={()=>void action.run(async()=>{
        setOut(undefined);setOut({...await invoke<Hash>("toolbox_hash_text",{text:input,algorithm}),algorithm});
      })}>Хешировать текст</button>
      <button type="button" className="nexus-button" disabled={action.pending||Boolean(job)} onClick={()=>void action.run(async()=>{
        setFile(await invoke<string|null>("toolbox_hash_pick"));
      })}>Выбрать локальный файл</button>
      {file&&<><span>{file}</span><button type="button" className="nexus-button" disabled={action.pending||Boolean(job)} onClick={()=>void action.run(async()=>{
        setOut(undefined);setFile(null);setOut({...await invoke<Hash>("toolbox_hash_file",{algorithm}),algorithm});
      })}>Хешировать файл</button></>}
    </Controls>
    {job&&<div className="tool-feedback" role="status">{job.stage}
      {job.progress!==null&&<progress value={job.progress} max={100}/>}
      {job.can_cancel&&job.status!=="cancelling"&&<button type="button" className="nexus-button" onClick={()=>void invoke("core_cancel_operation",{id:job.id}).catch(cause=>action.setError(message(cause)))}>Отменить</button>}
    </div>}
    <Import label="Импорт UTF‑8 в редактор" loaded={data=>setInput(fileText(data))}/>
    <Editor label="Хеш" value={out?.hex??""} readOnly rows={3}/>
    <label className="tool-field">Ожидаемый хеш<input value={expected} maxLength={180} onChange={e=>setExpected(e.target.value)} autoComplete="off" spellCheck={false}/></label>
    {out&&<p className="tool-feedback">{used?.[1]} · {out.size.toLocaleString("ru-RU")} Б · {out.elapsed_ms} мс
      {target&&(expectedValid?target===out.hex?" · совпадает":" · не совпадает":" · длина или алфавит ожидаемого хеша неверны")}</p>}
    <OutputButtons value={out?.hex} clear={()=>{setFile(null);setInput("");setOut(undefined);setExpected("");void invoke("toolbox_hash_clear").catch(()=>{});}}/>
    <Feedback {...action}/>
  </>;
}
