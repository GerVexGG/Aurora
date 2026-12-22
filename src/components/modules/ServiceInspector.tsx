import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState, type ReactNode } from "react";
import type { NexusController } from "../../hooks/useNexusController";
import { message, type ReportFormat } from "../../lib/auroraCore";
import { copyTextToClipboard } from "../../lib/studio";
import { FileFields, StorageFileDetails } from "./StorageFileDetails";
import { status,startup,typeLabel,type Row,type Link } from "./ServicesManager";
type Config={path:string|null;dll:string|null;account:string|null;dependencies:string[];group:string|null;delayed:boolean|null;sid:number|null;triggers:number|null;
  privileges:string[]|null;recovery:[number,number][]|null;reset_seconds:number|null;recovery_non_crash:boolean|null};
type Finding={title:string;evidence:string;source:string;confidence:string;action:string};
type Details={row:Row;config:Config|null;findings:Finding[]};
type Process={pid:number;start_time:number;name:string;cpu:number|null;ram:number|null;path:string;shared:string[];verified:boolean;creation_filetime:string|null};
type Node={name:string;display:string|null;state:number|null;marker:string|null;children:Node[]};
type Graph=[Node[],Node[],boolean];
type Event={id:number;level:number;time:string;description:string;correlation:string;state:string|null};
type Events={records:Event[];partial:boolean;examined:number};
type File={value:{version:Record<string,unknown>;signature:{status:string;publisher:string|null;scope:string;code:string};architecture:string}};
const tabs={overview:"Обзор",process:"Процесс",file:"Файл",config:"Конфигурация",tree:"Зависимости",events:"События",apps:"Приложения"};
type Tab=keyof typeof tabs;
const labels=["","Критический","Ошибка","Предупреждение","Информация"];
const marks:Record<string,string>={cycle:"Цикл",repeat:"Уже показано",group:"Группа загрузки",unknown:"Данные недоступны",limit:"Ограничение обхода"};
const bool=(x:boolean|null|undefined)=>x==null?"Н/Д":x?"Да":"Нет";
function Fields({rows}:{rows:[string,ReactNode][]}){return <dl className="apps-fields">{rows.map(([label,value])=><div key={label}><dt>{label}</dt><dd>{value??"Н/Д"}</dd></div>)}</dl>;}
export function ServiceInspector({row,revision,c,onClose,onSelect,onPublisher}:{
 row:Row;revision:string;c:NexusController;onClose:()=>void;onSelect:(name:string)=>void;onPublisher:(publisher:{name:string;origin:"system"|"external"})=>void;
}){
 const [tab,setTab]=useState<Tab>("overview"),[details,setDetails]=useState<Details>(),[p,setProcess]=useState<Process|null>();
 const [tree,setTree]=useState<Graph>(),[events,setEvents]=useState<Events>(),[file,setFile]=useState<File>(),[hash,setHash]=useState<string>();
 const [picked,setPicked]=useState<number>(),[links,setLinks]=useState<Link[]>();
 const [days,setDays]=useState(7),[level,setLevel]=useState<number|null>(null),[page,setPage]=useState(0),[format,setFormat]=useState<ReportFormat>("csv");
 const [error,setError]=useState(""),[note,setNote]=useState(""),[busy,setBusy]=useState(false);
 const generation=useRef(0);
 const args={name:row.name,revision};
 async function run<T>(cmd:string,extra:Record<string,unknown>,apply:(result:T)=>void){
  const token=++generation.current;setBusy(true);setError("");setNote("");
  try{const value=await invoke<T>(cmd,{...args,...extra});if(token===generation.current)apply(value);}
  catch(e){if(token===generation.current)setError(message(e));}
  finally{if(token===generation.current)setBusy(false);}
 }
 const load=()=>run<Details>("services_details",{},setDetails);
 useEffect(()=>{void load();return()=>{generation.current++;};},[]);
 const task=<T,>(task:Record<string,unknown>,apply:(v:T)=>void)=>run<{type:string;value:T}>("services_task",{task},result=>apply(result.value));
 const current=details?.row??row, config=details?.config;
 const choose=(t:Tab)=>{setTab(t);setError("");setNote("");};
 const refresh=()=>{setProcess(undefined);setTree(undefined);void load();};
 async function exportData(event:boolean){
  try{
   const directory=await invoke<string|null>("archive_pick_folder",{title:"Папка отчёта SCM"});
   if(directory)await task<string>({type:"export",directory,format,events:event?[days,level]:null},path=>setNote("Отчёт сохранён · "+path));
  }catch(e){setError(message(e));}
 }
 return <aside className="nexus-panel apps-inspector" aria-label="Инспектор службы">
  <header><div><h2>{current.display}</h2><p>{current.name} · {status(current.state)}</p></div><button className="nexus-button" onClick={onClose} aria-label="Закрыть инспектор службы">×</button></header>
  <div className="apps-actions apps-tabs">{Object.entries(tabs).map(([key,label])=><button className="nexus-button" key={key} aria-pressed={key===tab} onClick={()=>choose(key as Tab)}>{label}</button>)}</div>
  <div className="apps-inspector-body">
  {busy&&<p className="apps-muted" role="status">Чтение сведений Windows…</p>}{error&&<p role="alert" className="nexus-message nexus-message--error">{error}</p>}
  {note&&<p role="status" className="apps-note">{note}</p>}
  {tab==="overview"&&<>
   <p>{current.description??"Описание отсутствует в доступной конфигурации SCM."}</p>
   <Fields rows={[["Состояние",status(current.state)],["Запуск",startup(current.start,current.delayed)],["Тип",typeLabel(current)],["Учётная запись",config?.account],
    ["PID",current.pid],["Код Win32",current.exit],["Код службы",current.specific],["Источник","Windows Service Control Manager"],
    ["Принимаемые команды",[[1,"Остановка"],[2,"Пауза / продолжение"],[4,"Завершение Windows"],[8,"Смена параметров"],[16,"Сетевая привязка"],
      [32,"Оборудование"],[64,"Питание"],[128,"Сеанс"],[256,"Предварительное завершение"]].filter(([bit])=>(current.accepted&Number(bit))!==0).map(([,label])=>label).join(", ")||"Нет в текущем состоянии"]]} />
   {current.config_error&&<p className="apps-warning">Конфигурация недоступна · {current.config_error}</p>}
   <div className="apps-actions">
    <button className="nexus-button" disabled={busy} onClick={refresh}>Обновить состояние</button>
    <button className="nexus-button" disabled={busy} onClick={()=>void task<boolean>({type:"windows"},opened=>setNote(opened?"Открыта консоль служб Windows.":"Windows требует подтверждения для консоли. В Проводнике выделен services.msc."))}>Свойства в Windows</button>
    <button className="nexus-button" disabled={busy} onClick={()=>void exportData(false)}>Экспорт сведений</button>
   </div>
   <p className="apps-muted">В штатной консоли найдите службу по имени. Доступность управляющих действий определяет Windows.</p>
   {details?.findings.map(f=><article className="apps-record" key={f.title+f.evidence}><strong>{f.title}</strong><span>{f.evidence}</span><small>{f.source} · {f.confidence}</small><span>{f.action}</span></article>)}
  </>}
  {tab==="process"&&<>
   <button className="nexus-button" disabled={busy} onClick={()=>void run<Process|null>("services_process",{},setProcess)}>Получить снимок процесса</button>
   {p===null&&<p className="apps-muted">SCM не сообщает действующий PID в этом состоянии.</p>}
   {p&&<><Fields rows={[["Процесс",p.name||null],["PID",p.pid],["Запуск",p.start_time?new Date(p.start_time*1000).toLocaleString("ru-RU"):null],["ЦП процесса",p.cpu==null?null:p.cpu.toFixed(1)+"%"],
    ["ОЗУ процесса",p.ram===null?null:p.ram.toFixed(1)+" МиБ"],["Путь процесса",p.path||null],["Другие службы в PID",p.shared.join(", ")||"Среди доступных записей нет"]]} />
    <p className="apps-muted">Показатели относятся ко всему процессу. Метрики отдельных служб SCM не предоставляет.</p>
    {p.verified?<div className="apps-actions">
      <button className="nexus-button" onClick={()=>c.openProcessFromApp(p.pid,p.start_time,p.creation_filetime??undefined)}>В диспетчер процессов</button>
      {p.creation_filetime&&<button className="nexus-button" onClick={()=>p.creation_filetime&&c.openProcessHistory({pid:p.pid,creation_filetime:p.creation_filetime},p.name)}>История процесса</button>}
    </div>
    :<p className="apps-warning">Идентичность процесса недоступна. Показан PID из SCM, метрики и переход скрыты.</p>}</>}
  </>}
  {tab==="file"&&<>
   <Fields rows={[["Исполняемый файл SCM",config?.path],["Service DLL",config?.dll]]}/>
   <div className="apps-actions">
    <button className="nexus-button" disabled={busy||!(config?.path||config?.dll)} onClick={()=>void task<File>({type:"file",hash:false},r=>{
     setFile(r);const sig=r.value.signature;
     if(sig.status==="valid"&&sig.publisher)onPublisher({name:sig.publisher,origin:/^Microsoft (Corporation|Windows)( |$)/i.test(sig.publisher)?"system":"external"});
    })}>Проверить подпись</button>
    <button className="nexus-button" disabled={busy||!(config?.path||config?.dll)} onClick={()=>void task<string>({type:"file",hash:true},setHash)}>Вычислить SHA‑256</button>
    <button className="nexus-button" disabled={busy||!(config?.path||config?.dll)} onClick={()=>void run<{key:number}>("services_file_inspector",{},r=>setPicked(r.key))}>Инспектор файла</button>
   </div>
   {file&&<FileFields data={{...file.value.version,...file.value.signature,status:undefined,
     signature_status:({valid:"Действительна",unsigned:"Подпись не обнаружена",invalid:"Недействительна",untrusted:"Недоверенная"} as Record<string,string>)[file.value.signature.status]??"Проверка ограничена",architecture:file.value.architecture}} copy={v=>void copyTextToClipboard(v).catch(e=>setError(message(e)))} />}
   {hash&&<div className="apps-record"><code>{hash}</code></div>}
   {picked!==undefined&&<StorageFileDetails input={{kind:"picked",key:picked}} tab="executable"/>}
  </>}
  {tab==="config"&&<Fields rows={[
   ["Тип запуска",startup(current.start,current.delayed)],["Отложенный запуск",bool(config?.delayed)],["Учётная запись",config?.account],["Группа загрузки",config?.group],
   ["Триггеры запуска",config?.triggers],["Тип SID",config?.sid==null?null:({0:"Нет",1:"Без ограничений",3:"Ограничен"} as Record<number,string>)[config.sid]??config.sid],
   ["Требуемые привилегии",config?.privileges?.join(", ")|| (config?.privileges?"Нет списка в конфигурации":null)],
   ["Действия при сбое",config?.recovery?.map(([type,ms])=>[["Нет","Перезапуск службы","Перезагрузка","Запуск команды"][type]??String(type),ms+" мс"].join(" · ")).join(", ")||(config?.recovery?"Нет":null)],
   ["Сброс счётчика, с",config?.reset_seconds],["При ошибках без аварии",bool(config?.recovery_non_crash)]
  ]}/>}
  {tab==="tree"&&<>
   <button className="nexus-button" disabled={busy} onClick={()=>void task<Graph>({type:"tree"},setTree)}>Построить дерево</button>
   {tree&&<>{tree[2]&&<p className="apps-warning">Дерево частичное.</p>}
   <h3>Требуемые службы и группы</h3><Nodes nodes={tree[0]} onSelect={onSelect}/>
   <h3>Зависящие службы</h3><Nodes nodes={tree[1]} onSelect={onSelect}/>
   <p className="apps-muted">SCM описывает зарегистрированные зависимости. Они отражают только часть последствий изменения состояния.</p></>}
  </>}
  {tab==="events"&&<>
   <div className="apps-actions">
    <label>Период <select className="nexus-button" value={days} disabled={busy} onChange={e=>{setDays(Number(e.target.value));setEvents(undefined);}}>
    <option value={1}>1 день</option><option value={7}>7 дней</option><option value={30}>30 дней</option></select></label>
    <label>Уровень <select className="nexus-button" value={level??""} disabled={busy} onChange={e=>{setLevel(e.target.value?Number(e.target.value):null);setEvents(undefined);}}>
       <option value="">Все</option>{labels.slice(1).map((l,i)=><option value={i+1} key={l}>{l}</option>)}</select></label>
    <button className="nexus-button" disabled={busy} onClick={()=>void task<Events>({type:"events",days,level},r=>{setEvents(r);setPage(0);})}>Прочитать события</button>
    <select className="nexus-button" aria-label="Формат событий" value={format} onChange={e=>setFormat(e.target.value as ReportFormat)}><option>csv</option><option>json</option><option>html</option></select>
    <button className="nexus-button" disabled={busy||!events} onClick={()=>void exportData(true)}>Экспорт событий</button>
   </div>
   {events&&<><p className={events.partial?"apps-warning":"apps-muted"}>{events.records.length} связей · просмотрено {events.examined}{events.partial&&" · ограниченная выборка"}. Изменённые и неоднозначные имена могут не совпасть.</p>
   {events.records.filter(x=>[7031,7034].includes(x.id)).length>=2&&<p className="apps-warning">За выбранный период найдено несколько неожиданных завершений SCM. Сверьте записи по времени и полю связи. Причина требует отдельной проверки.</p>}
   {events.records.slice(page*15,(page+1)*15).map((r,i)=><article className="apps-record" key={r.time+"/"+r.id+"/"+i}><strong>{r.description}{r.state&&" · "+r.state}</strong><span>{new Date(r.time).toLocaleString("ru-RU")} · {r.id} · {labels[r.level]??r.level}</span><small>{r.correlation}</small></article>)}
   {events.records.length>15&&<div className="apps-actions"><button className="nexus-button" disabled={!page} onClick={()=>setPage(page-1)}>Назад</button><span>{page+1} / {Math.ceil(events.records.length/15)}</span><button className="nexus-button" disabled={(page+1)*15>=events.records.length} onClick={()=>setPage(page+1)}>Далее</button></div>}</>}
  </>}
  {tab==="apps"&&<>
   <button className="nexus-button" disabled={busy} onClick={()=>void run<Link[]>("services_links",{appId:null},setLinks)}>Найти приложения</button>
   {links?.length===0&&<p className="apps-muted">Совпадений в снимке App Manager нет. Откройте или обновите «Приложения» для заполнения списка.</p>}
   {links?.map(link=><article className="apps-record" key={link.id}><strong>{link.name}</strong><small>{link.evidence}</small><button className="nexus-button" onClick={()=>c.openAppFromService(link.id)}>В диспетчер приложений</button></article>)}
  </>}
  </div>
 </aside>;
}
function Nodes({nodes,onSelect}:{nodes:Node[];onSelect:(name:string)=>void}){
 if(!nodes.length)return <p className="apps-muted">В этой выборке записей нет.</p>;
 const label=(n:Node)=><><button className="svc-link" disabled={!n.display} onClick={e=>{e.preventDefault();onSelect(n.name);}}>{n.display??n.name}</button>
  <small> · {n.marker?marks[n.marker]:status(n.state)}</small></>;
 return <ul className="svc-tree">{nodes.map((n,i)=><li key={n.name+i}>{n.children.length?<details><summary>{label(n)}</summary><Nodes nodes={n.children} onSelect={onSelect}/></details>:label(n)}</li>)}</ul>;
}