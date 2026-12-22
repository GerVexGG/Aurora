import { useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Check, Copy, Download, FileUp, X } from "lucide-react";
import { copyTextToClipboard } from "../../lib/studio";
import { message } from "../../lib/auroraCore";
import { FILE_MAX, readUtf8 } from "../../lib/toolbox/converters";
import type { Request } from "../../lib/toolbox/worker";

export function useActions() {
  const [error,setError]=useState("");
  const [notice,setNotice]=useState("");
  const [pending,setPending]=useState(false);
  const operation=useRef(false);
  async function run(action:()=>void|Promise<void>) {
    if(operation.current) return;
    operation.current=true;
    setError("");setNotice("");setPending(true);
    try {await action();} catch(cause) {setError(message(cause));}
    finally {operation.current=false;setPending(false);}
  }
  return {error,notice,pending,run,setError,setNotice};
}

export function useWorker() {
  const slot=useRef<{worker:Worker; timer:number; reject:(e:Error)=>void}|null>(null);
  useEffect(() => () => {
    const pending = slot.current;
    if (!pending) return;
    slot.current = null;
    window.clearTimeout(pending.timer);
    pending.worker.terminate();
    pending.reject(new Error("Операция прервана."));
  }, []);
  function work<T>(request:Request,transfer:Transferable[]=[]):Promise<T> {
    return new Promise((resolve,reject)=>{
      const worker=new Worker(new URL("../../lib/toolbox/worker.ts",import.meta.url),{type:"module"});
      const stop=()=>{window.clearTimeout(timer);worker.terminate();if(slot.current?.worker===worker)slot.current=null;};
      const timer=window.setTimeout(()=>{stop();reject(new Error("Истекло время преобразования."));},12000);
      slot.current={worker,timer,reject};
      worker.onmessage=event=>{stop();if(event.data.error)reject(new Error(event.data.error));else resolve(event.data.value as T);};
      worker.onerror=()=>{stop();reject(new Error("Не удалось завершить локальное преобразование."));};
      try { worker.postMessage(request, transfer); }
      catch (error) { stop(); reject(error); }
    });
  }
  return work;
}

export function Feedback({error,notice}:{error:string;notice?:string}) {
  return <>{error&&<p className="tool-feedback error" role="alert">{error}</p>}
    {notice&&<p className="tool-feedback" role="status"><Check size={15} aria-hidden="true"/> {notice}</p>}</>;
}

export function Controls({children}:{children:ReactNode}) {return <div className="tool-controls">{children}</div>;}

export function Editor({label,value,change,limit=2*1024*1024,readOnly=false,rows=7}:{label:string;value:string;change?:(s:string)=>void;limit?:number;readOnly?:boolean;rows?:number}) {
  const [rejected,setRejected]=useState(false);
  return <label className="tool-field"><span>{label}</span>
    <textarea rows={rows} value={value} onChange={event=>{setRejected(false);change?.(event.target.value);}} maxLength={readOnly?undefined:limit}
      onPaste={event=>{
        const input=event.currentTarget;
        const replaced=input.selectionEnd-input.selectionStart;
        if(!readOnly && value.length-replaced+event.clipboardData.getData("text/plain").length>limit) {
          event.preventDefault();
          setRejected(true);
        }
      }}
      readOnly={readOnly} spellCheck={false} autoComplete="off" dir="auto" wrap="soft"/>
    {rejected&&!readOnly&&<small role="alert">Вставка превышает лимит поля. Выберите меньший фрагмент.</small>}
  </label>;
}

export async function saveOutput(kind:"text"|"binary"|"json"|"png"|"svg",value:string|Uint8Array,title="Папка для результата Toolbox") {
  const bytes=typeof value==="string"?new TextEncoder().encode(value):value;
  if(bytes.length>8*1024*1024) throw new Error("Лимит экспорта — 8 МиБ.");
  const directory=await invoke<string|null>("archive_pick_folder",{title});
  if(!directory) return false;
  const chunks:string[]=[];
  for(let offset=0;offset<bytes.length;offset+=16_384) chunks.push(String.fromCharCode(...bytes.subarray(offset,offset+16_384)));
  await invoke<string>("toolbox_export",{directory,kind,encoded:btoa(chunks.join(""))});
  return true;
}

export function OutputButtons({value,file,kind="text",swap,clear}:{value?:string;file?:Uint8Array;kind?:"text"|"binary"|"json"|"png"|"svg";swap?:()=>void;clear?:()=>void}) {
  const action=useActions();
  return <><Controls>
    <button type="button" className="nexus-button" disabled={value===undefined||action.pending} onClick={()=>void action.run(async()=>{await copyTextToClipboard(value??"");action.setNotice("Скопировано.");})}><Copy size={15}/> Копировать</button>
    <button type="button" className="nexus-button" disabled={(file===undefined&&value===undefined)||action.pending} onClick={()=>void action.run(async()=>{
      if(await saveOutput(kind,file??value??""))action.setNotice("Файл сохранён.");
    })}><Download size={15}/> Сохранить файл</button>
    {swap&&<button type="button" className="nexus-button" onClick={swap}>Использовать как ввод</button>}
    {clear&&<button type="button" className="nexus-button" onClick={clear}><X size={15}/> Очистить</button>}
  </Controls><Feedback {...action}/></>;
}

export function Import({label="Загрузить файл",accept,limit=FILE_MAX,loaded}:{label?:string;accept?:string;limit?:number;loaded:(data:ArrayBuffer,name:string)=>void|Promise<void>}) {
  const action=useActions();
  return <><label className="nexus-button tool-import"><FileUp size={15}/>{label}
    <input aria-label={label} type="file" accept={accept} disabled={action.pending} onChange={event=>{
      const file=event.currentTarget.files?.[0];event.currentTarget.value="";
      if(file) void action.run(async()=>{if(file.size>limit) throw new Error("Файл превышает лимит "+Math.round(limit/1024)+" КиБ.");
        await loaded(await file.arrayBuffer(),file.name);
      });
    }}/>
  </label><Feedback {...action}/></>;
}
export const fileText=(buffer:ArrayBuffer)=>readUtf8(new Uint8Array(buffer)).replace(/^\uFEFF/,"");

export function Toggle({checked,change,children}:{checked:boolean;change:(value:boolean)=>void;children:ReactNode}) {
  return <label className="tool-toggle"><input type="checkbox" checked={checked} onChange={e=>change(e.target.checked)}/>{children}</label>;
}
