import { invoke } from "@tauri-apps/api/core";
import { useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import { Settings2, X } from "lucide-react";
import type { NexusController } from "../../hooks/useNexusController";
import { useCoreOperations } from "../../hooks/useCoreOperations";
import { isActive, message, type ReportFormat } from "../../lib/auroraCore";
import { ServiceInspector } from "./ServiceInspector";
import { ServiceSnapshots } from "./ServiceSnapshots";
import "./AppManager.css";
import "./ServicesManager.css";

export type Row = {name:string;display:string;description:string|null;service_type:number; state:number;start:number|null;delayed:boolean|null;pid:number|null;
  exit:number;specific:number;accepted:number;driver:boolean;user:boolean;config_error:string|null};
export type Inventory = {revision:string;rows:Row[];elapsed_ms:number;partial:boolean};
export type Link = {name:string;id:string;evidence:string};
export const status = (code:number|null) => code === null ? "Н/Д" : ["Н/Д","Остановлена","Запускается","Останавливается","Запущена","Возобновляется","Приостанавливается","Пауза"][code] ?? "SCM " + code;
export const startup = (code:number|null, delayed?:boolean|null) => code === null ? "Н/Д" :
  code === 2 && delayed ? "Автоматически (отлож.)" : ["Boot","System","Автоматически","Вручную","Отключена"][code] ?? "SCM " + code;
export const typeLabel = (r:Row) => r.driver ? 'Драйвер' : r.user ? 'Пользовательская' : r.service_type & 0x20 ? 'Общий процесс' : 'Собственный процесс';
export const confirmedError = (r:Row) => r.state === 1 && r.exit !== 0 && r.exit !== 1077;
type Publisher = {name:string;origin:'system'|'external'};
const filters:Record<string,string> = {all:"Все службы",running:"Запущенные",stopped:"Остановленные",automatic:"Автоматические",manual:"Ручной запуск",
  disabled:"Отключённые",system:"Подписаны Microsoft",external:"Другой доверенный издатель",user:"Пользовательские",drivers:"Драйверы ядра",
  errors:"С кодом ошибки",unknown:"Конфигурация Н/Д"};
type Sort = "display" | "name" | "state" | "start" | "pid" | "publisher" | "service_type";
const headers:[Sort,string][] = [["display","Название"],["name","Имя SCM"],["state","Состояние"],["start","Запуск"],["pid","PID"],["publisher","Издатель"],["service_type","Тип"]];
let inFlight: Promise<Inventory> | null = null;
function listServices(cached: boolean) {
  if (inFlight) return inFlight;
  inFlight = (async () => (cached ? await invoke<Inventory|null>("services_cached") : null)
    ?? await invoke<Inventory>("services_inventory"))().finally(()=>{inFlight=null;});
  return inFlight;
}
export function ServicesManager({c}:{c:NexusController}){
  const [inventory,setInventory]=useState<Inventory>();
  const [loading,setLoading]=useState(true);
  const [error,setError]=useState("");
  const [note,setNote]=useState("");
  const [query,setQuery]=useState("");
  const [mode,setMode]=useState("all");
  const [pid,setPid]=useState<number>();
  const [selected,select]=useState<string>();
  const [sort,setSort]=useState<Sort>("display");
  const [descending,reverse]=useState(false);
  const [view,setView]=useState("list");
  const [format,setFormat]=useState<ReportFormat>("csv");
  const [publishers,setPublishers]=useState(new Map<string,Publisher>());
  const [scroll,setScroll]=useState(0);
  const [height,setHeight]=useState(400);
  const scrollRef=useRef<HTMLDivElement>(null);
  const revision=useRef(0);
  const deferred=useDeferredValue(query);
  const {items}=useCoreOperations();
  const active=items.filter(x=>x.module==="services"&&isActive(x.status));

  async function load(cached:boolean){
    const token=++revision.current;
    setLoading(true);setError("");
    try{
      const result=await listServices(cached);
      if(token===revision.current){setInventory(result);setPublishers(new Map());}
    }catch(e){if(token===revision.current)setError(message(e));}
    finally{if(token===revision.current)setLoading(false);}
  }
  useEffect(()=>{void load(true);return()=>{revision.current++;};},[]);
  useEffect(()=>{
    if(!c.serviceDestination)return;
    select(c.serviceDestination.name);setPid(c.serviceDestination.pid);
    setMode("all");setQuery("");setView("list");c.consumeServiceDestination();
  },[c.serviceDestination,c.consumeServiceDestination]);
  useEffect(()=>{
    if(!scrollRef.current)return;
    const element=scrollRef.current;
    const resize=new ResizeObserver(()=>setHeight(element.clientHeight));
    resize.observe(element);setHeight(element.clientHeight);
    return()=>resize.disconnect();
  },[view,Boolean(inventory)]);

  const stats=useMemo(()=>{
    const total=inventory?.rows.filter(row=>!row.driver)??[];
    return [total.length,total.filter(r=>r.state===4).length,total.filter(r=>r.state===1).length,total.filter(r=>[2,3,5,6].includes(r.state)).length,
      total.filter(r=>r.start===2).length,total.filter(r=>r.start===3).length,total.filter(r=>r.start===4).length,total.filter(confirmedError).length];
  },[inventory]);
  const rows=useMemo(()=>{
    const term=deferred.trim().toLowerCase();
    return (inventory?.rows??[]).filter(r=>{
      if((mode==="drivers")!==r.driver || (pid!==undefined&&r.pid!==pid))return false;
      if(term&&![r.name,r.display,r.description].some(x=>x?.toLowerCase().includes(term)))return false;
      switch(mode){
        case "running":return r.state===4;case "stopped":return r.state===1;case "automatic":return r.start===2;
        case "manual":return r.start===3;case "disabled":return r.start===4;case "system":return publishers.get(r.name)?.origin==="system";
        case "external":return publishers.get(r.name)?.origin==="external";case "user":return r.user;
        case "unknown":return r.config_error!==null;case "errors":return confirmedError(r);default:return true;
      }
    }).sort((a,b)=>{
      const x=sort==="publisher"?publishers.get(a.name)?.name:a[sort],y=sort==="publisher"?publishers.get(b.name)?.name:b[sort];
      if(x==null||y==null)return Number(x==null)-Number(y==null)||a.name.localeCompare(b.name,"ru");
      return (descending?-1:1)*(typeof x==="number"&&typeof y==="number"?x-y:String(x).localeCompare(String(y),"ru"))||a.name.localeCompare(b.name,"ru");
    });
  },[inventory,deferred,mode,pid,sort,descending,publishers]);
  useEffect(()=>{if(scrollRef.current)scrollRef.current.scrollTop=0;setScroll(0);},[deferred,mode,sort,descending,pid]);
  const rowHeight=48;
  const first=Math.max(0,Math.floor(scroll/rowHeight)-3);
  const end=Math.min(rows.length,Math.ceil((scroll+height)/rowHeight)+3);
  const current=inventory?.rows.find(x=>x.name===selected);
  const selectRow=(row:Row)=>{select(row.name);if(row.driver)setMode("drivers");else if(mode==="drivers")setMode("all");};
  async function command(task:Record<string,unknown>, name:string|null=null){
    if(!inventory)return;
    const token=revision.current;
    setError("");setNote("");
    try {
      const result=await invoke<{type:string;value?:string|boolean}>("services_task",{revision:inventory.revision,name,task});
      if(token!==revision.current)return;
      if(result.type==="export")setNote("Отчёт сохранён · "+result.value);
      if(result.type==="windows")setNote(result.value?"Открыта консоль служб Windows.":"Windows требует подтверждения для консоли. В Проводнике выделен services.msc.");
    }catch(e){if(token===revision.current)setError(message(e));}
  }
  async function exportList(){
    try{
      const directory=await invoke<string|null>("archive_pick_folder",{title:"Папка отчёта служб"});
      if(directory)await command({type:"export",directory,format,events:null});
    }catch(e){setError(message(e));}
  }
  return <section className="apps-page services-page">
    <header className="apps-heading"><span className="apps-heading-icon"><Settings2 size={24}/></span><div><h1>Диспетчер служб</h1><p>Состояние, конфигурация и события Windows</p></div></header>
    <div className="nexus-panel apps-toolbar">
      <button className="nexus-button" aria-pressed={view==="list"} onClick={()=>setView("list")}>Список SCM</button>
      <button className="nexus-button" aria-pressed={view==="snapshots"} onClick={()=>setView("snapshots")}>Снимки служб</button>
      <button className="nexus-button" disabled={loading||active.some(x=>x.kind==="services_inventory")} onClick={()=>void load(false)}>Обновить службы</button>
      <button className="nexus-button" disabled={!inventory||active.some(x=>x.kind==="services_open")} onClick={()=>void command({type:"windows"})}>Консоль служб Windows</button>
    </div>
    {error&&<p role="alert" className="nexus-message nexus-message--error">{error}</p>}
    {note&&<p role="status" className="apps-note">{note}</p>}
    {active.map(op=><div key={op.id} className="nexus-panel apps-toolbar" role="status">
      {op.title} · {op.stage}
      {op.progress!==null&&<progress value={op.progress} max={100} aria-label={op.title}/>}
      {op.can_cancel&&op.status!=="cancelling"&&<button className="nexus-button" onClick={()=>void invoke("core_cancel_operation",{id:op.id}).catch(e=>setError(message(e)))}>Отменить</button>}
    </div>)}
    {inventory?.partial&&<p className="apps-warning">Инвентаризация SCM частичная.</p>}
    {view==="snapshots"?<ServiceSnapshots revision={inventory?.revision}/>:<>
    {inventory&&<div className="nexus-panel apps-toolbar services-stats">
      {["Служб","Запущено","Остановлено","Переход","Авто","Вручную","Отключено","С кодом ошибки"].map((label,i)=><span key={label}>{label} <strong>{stats[i]}</strong></span>)}
      <span>Драйверов <strong>{inventory.rows.length-stats[0]}</strong></span>
    </div>}
    <div className="nexus-panel apps-toolbar">
      <input className="apps-input apps-search" aria-label="Поиск служб" value={query} onChange={e=>setQuery(e.target.value)} placeholder="Название, имя SCM или описание"/>
      <select className="nexus-button" aria-label="Фильтр служб" value={mode} onChange={e=>setMode(e.target.value)}>{Object.entries(filters).map(([k,v])=><option key={k} value={k}>{v}</option>)}</select>
      {pid!==undefined&&<button className="nexus-button" onClick={()=>setPid(undefined)}>PID {pid} <X size={14}/></button>}
      <select className="nexus-button" aria-label="Формат отчёта служб" value={format} onChange={e=>setFormat(e.target.value as ReportFormat)}><option>csv</option><option>json</option><option>html</option></select>
      <button className="nexus-button" disabled={!inventory||active.some(x=>x.kind==="services_export")} onClick={()=>void exportList()}>Экспорт служб</button>
    </div>
    {(mode==="system"||mode==="external")&&<p className="apps-muted">Фильтр использует файлы, чья подпись проверена в этом списке. Проверьте подпись во вкладке «Файл».</p>}
    <div className="apps-workspace services-workspace" data-selected={Boolean(current)}>
      <div className="nexus-panel apps-table" role="table" aria-label="Службы Windows" aria-rowcount={rows.length+1}>
        <div className="svc-head" role="row">{headers.map(([key,label])=><div key={key} role="columnheader" aria-sort={sort===key?descending?"descending":"ascending":undefined}>
          <button type="button" onClick={()=>{reverse(sort===key?!descending:false);setSort(key);}}>{label}{sort===key?(descending?" ↓":" ↑"):""}</button></div>)}</div>
        {loading&&!inventory?<p className="apps-empty" role="status">Чтение базы SCM…</p>:<div className="apps-scroll" ref={scrollRef} onScroll={e=>setScroll(e.currentTarget.scrollTop)} role="rowgroup">
          {!rows.length&&<p className="apps-empty">По текущему фильтру служб нет.</p>}
          <div className="apps-rows" style={{height:rows.length*rowHeight}}>{rows.slice(first,end).map((row,i)=><div className="svc-row apps-row" key={row.name} role="row" aria-rowindex={first+i+2}
            data-selected={row.name===selected} style={{height:rowHeight,top:(first+i)*rowHeight}}>
            <div role="cell"><button type="button" title={row.display} onClick={()=>selectRow(row)} aria-pressed={row.name===selected}>{row.display}</button></div>
            {[row.name,status(row.state),startup(row.start,row.delayed),row.pid??"—",publishers.get(row.name)?.name??"Н/Д",typeLabel(row)].map((v,i)=><div key={i} role="cell" title={String(v)}>{v}</div>)}
          </div>)}</div>
        </div>}
      </div>
      {inventory&&current&&<ServiceInspector key={inventory.revision+"/"+current.name} revision={inventory.revision} row={current} c={c}
        onClose={()=>select(undefined)} onSelect={name=>{const r=inventory.rows.find(x=>x.name.toLowerCase()===name.toLowerCase());if(r)selectRow(r);}}
        onPublisher={publisher=>setPublishers(previous=>new Map(previous).set(current.name,publisher))}/>}
    </div></>}
  </section>;
}
