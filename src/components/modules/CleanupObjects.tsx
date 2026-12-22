import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { formatBytes } from "../../lib/studio";
import { message } from "../../lib/auroraCore";
import { StorageFileDetails } from "./StorageFileDetails";
import type { SelectedFile } from "../../hooks/useCleanupCenter";

type ObjectRow=SelectedFile&{age_seconds:number|null;eligible:boolean;reason:string};
type Page={items:ObjectRow[];total:number};
const pageSize=40;
export function CleanupObjects({preview,categories,busy,onSelect}:{
 preview:string;categories:{id:string;name:string}[];busy:boolean;onSelect:(file:SelectedFile)=>void;
}){
 const [filter,setFilter]=useState(""),[input,setInput]=useState(""),[query,setQuery]=useState(""),[sort,setSort]=useState("size");
 const [offset,setOffset]=useState(0),[result,setResult]=useState<Page>(),[picked,setPicked]=useState<{key:number;preview:string}>();
 const [error,setError]=useState("");
 useEffect(()=>{
   let live=true;
   setError("");setResult(undefined);
   void invoke<Page>("cleanup_page",{preview,options:{category:filter||null,query,sort,offset}})
     .then(page=>{if(live)setResult(page);}).catch(e=>{if(live)setError(message(e));});
   return()=>{live=false;};
 },[preview,filter,query,sort,offset]);
 return <section className="nexus-panel apps-snapshots" aria-label="Файлы предварительного анализа">
  <h2>Файлы предварительного анализа</h2>
  <form className="apps-actions" onSubmit={event=>{event.preventDefault();setOffset(0);setQuery(input);}}>
   <input className="apps-input" aria-label="Поиск файлов очистки" maxLength={150} value={input} onChange={e=>setInput(e.target.value)} placeholder="Имя файла"/>
   <button className="nexus-button">Найти</button>
   <select className="nexus-button" aria-label="Категория файлов" value={filter} onChange={e=>{setFilter(e.target.value);setOffset(0);}}>
    <option value="">Все категории</option>{categories.map(c=><option value={c.id} key={c.id}>{c.name}</option>)}</select>
   <select className="nexus-button" aria-label="Сортировка файлов" value={sort} onChange={e=>{setSort(e.target.value);setOffset(0);}}>
    <option value="size">По выделенному месту</option><option value="age">По возрасту</option><option value="path">По имени файла</option></select>
  </form>
  {error&&<p role="alert" className="nexus-message nexus-message--error">{error}</p>}
  {result&&<><p role="status" className="apps-muted">Файлов по фильтру · {result.total}</p>
   {result.items.map(item=><article className="apps-record" key={item.id}>
    <strong>{item.name}</strong>
    <span>{formatBytes(item.logical)} логически · {formatBytes(item.allocated)} выделено · {item.age_seconds===null?"Возраст Н/Д":Math.floor(item.age_seconds/86400)+" дн."}</span>
    <small>{categories.find(row=>row.id===item.category)?.name} · {item.reason}</small>
    <div className="apps-actions">
     <button type="button" className="nexus-button" disabled={busy} onClick={()=>void invoke<{key:number}>("cleanup_inspect_file",{preview,id:item.id})
       .then(p=>setPicked({key:p.key,preview})).catch(e=>setError(message(e)))}>Инспектор файла</button>
     {item.eligible&&<button type="button" className="nexus-button nexus-button--danger" disabled={busy} onClick={()=>onSelect(item)}>Удалить только этот файл</button>}
    </div>
   </article>)}
   {result.total>pageSize&&<div className="apps-actions"><button className="nexus-button" disabled={offset===0} onClick={()=>setOffset(offset-pageSize)}>Назад</button>
    <span>{offset+1}–{offset+result.items.length} из {result.total}</span><button className="nexus-button" disabled={offset+pageSize>=result.total} onClick={()=>setOffset(offset+pageSize)}>Далее</button></div>}
  </>}
  {picked?.preview===preview&&<div className="apps-record"><button className="nexus-button" onClick={()=>setPicked(undefined)}>Закрыть инспектор</button>
    <StorageFileDetails key={picked.key} input={{kind:"picked",key:picked.key}} tab="overview"/>
  </div>}
 </section>;
}
