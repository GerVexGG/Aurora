import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { NexusController } from "../../hooks/useNexusController";
import { formatBytes } from "../../lib/studio";
import { message } from "../../lib/auroraCore";

type Item={id:string;name:string;publisher:string|null;version:string|null;package:string|null;scope:string;bytes:number|null;class:string;assessment:string;basis:string;reinstall:string};
type Feature={id:string;name:string;state:string};
type Inventory={applications:Item[];features:Feature[]|null;partial:boolean;provisioning_available:boolean;elapsed_ms:number};
type Details={description:string|null;dependencies:string[]|null};
type Link={id:string;name:string;evidence:string};
type Leftovers={rows:{app_id:string;name:string;origin:string;target:string;status:string;basis:string;confidence:string;service:string|null;bytes:number|null}[];partial:boolean;elapsed_ms:number};
type CompareRow={key:string;name:string;state:string};
const labels:Record<string,string>={desktop:"Приложения Win32 / MSI",packaged:"Microsoft Store / MSIX",provisioned:"Предустановленные Microsoft",
 dependency:"Пакеты зависимостей",protected:"Защищённые или ограниченные",unknown:"Недостаточно данных",features:"Дополнительные компоненты Windows"};
const featureStates:Record<string,string>={enabled:"Включён",disabled:"Отключён",absent:"Удалена полезная нагрузка",unknown:"Н/Д"};
export function CleanupInspector({mode,c}:{mode:"components"|"leftovers";c:NexusController}){
 const [inventory,setInventory]=useState<Inventory>(),[leftovers,setLeftovers]=useState<Leftovers>(),[query,setQuery]=useState(""),[filter,setFilter]=useState("");
 const [page,setPage]=useState(0),[selected,setSelected]=useState<Item>(),[details,setDetails]=useState<Details|null>(),[links,setLinks]=useState<Link[]>();
 const [baseline,setBaseline]=useState<Inventory>(),[diff,setDiff]=useState<CompareRow[]>(),[showDiff,setShowDiff]=useState(false);
 const [busy,setBusy]=useState(false),[notice,setNotice]=useState(""),[error,setError]=useState("");
 const generation=useRef(0),pending=useRef(false);
 useEffect(()=>()=>{generation.current++;},[]);
 useEffect(()=>{setError("");setQuery("");setFilter("");setPage(0);setSelected(undefined);setShowDiff(false);},[mode]);
 async function run(work:()=>Promise<void>){
  if(pending.current)return;
  pending.current=true;
  const token=++generation.current;
  setBusy(true);setError("");setNotice("");
  try{await work();}catch(e){if(token===generation.current)setError(message(e));}
  finally{pending.current=false;if(token===generation.current)setBusy(false);}
 }
 async function windows(page:"apps"|"optional"|"storage"){
  await run(async()=>{await invoke("cleanup_windows",{page});setNotice("Открыты Параметры Windows. После возврата обновите данные.");});
 }
 async function scan(refresh:boolean){
  await run(async()=>{
   setSelected(undefined);setDetails(undefined);setLinks(undefined);setPage(0);setShowDiff(false);
   if(refresh||!(await invoke("apps_cached")))await invoke("apps_inventory");
   if(mode==="components"){
    const data=await invoke<Inventory>("cleanup_inventory");
    setInventory(data);
    setDiff(baseline?compare(baseline,data):undefined);
   }else{
    if(!(await invoke("services_cached")))await invoke("services_inventory");
    setLeftovers(await invoke<Leftovers>("cleanup_leftovers"));
   }
  });
 }
 const term=query.toLowerCase().trim(),limit=30;
 const applications=inventory?.applications.filter(r=>(!filter||r.class===filter)&&[r.name,r.version,r.publisher,r.package].some(v=>v?.toLowerCase().includes(term)))??[];
 const features=inventory?.features?.filter(r=>[r.id,r.name].some(v=>v.toLowerCase().includes(term)))??[];
 const matches=leftovers?.rows.filter(r=>[r.name,r.target,r.origin].some(v=>v.toLowerCase().includes(term)))??[];
 const total=showDiff&&diff?diff.length:mode==="leftovers"?matches.length:filter==="features"?features.length:applications.length;
 const pick=(item:Item)=>{setSelected(item);setDetails(undefined);setLinks(undefined);};
 return <section className="nexus-panel apps-snapshots" aria-label={mode==="components"?"Компоненты Windows":"Возможные остатки приложений"}>
  <h2>{mode==="components"?"Компоненты Windows":"Возможные остатки приложений"}</h2>
  <div className="apps-actions">
   <button className="nexus-button" disabled={busy} onClick={()=>void scan(Boolean(inventory||leftovers))}>
    {mode==="components"?"Анализировать компоненты Windows":"Проверить возможные остатки"}
   </button>
   {mode==="components"?<>
    <button className="nexus-button" disabled={busy} onClick={()=>void windows("apps")}>Установленные приложения Windows</button>
    <button className="nexus-button" disabled={busy} onClick={()=>void windows("optional")}>Дополнительные компоненты Windows</button>
    <button className="nexus-button" disabled={busy} onClick={()=>void windows("storage")}>Обслуживание хранилища</button>
   </>:<>
    <button className="nexus-button" onClick={()=>c.setActiveTab("apps")}>App Manager</button>
    <button className="nexus-button" onClick={()=>c.setActiveTab("services")}>Services Manager</button>
   </>}
  </div>
  {error&&<p className="nexus-message nexus-message--error" role="alert">{error}</p>}
  {notice&&<p className="apps-note" role="status">{notice}</p>}
  {busy&&<p className="apps-muted" role="status">Чтение сведений Windows…</p>}
  {mode==="components"&&<>
   <p className="apps-muted">Последствия оцениваются по данным регистрации и зависимостям. Возможность изменения определяет Windows.</p>
   {inventory&&<>
    <p role="status">{inventory.applications.length} приложений · {inventory.features?.length??"Н/Д"} дополнительных компонентов · {inventory.elapsed_ms} мс</p>
    {inventory.partial&&<p className="apps-warning">Охват частичный.{!inventory.provisioning_available&&" Провизия образа Windows недоступна."}{!inventory.features&&" Win32_OptionalFeature недоступен."}</p>}
    <div className="apps-actions">
     <button className="nexus-button" disabled={busy} onClick={()=>{setBaseline(inventory);setDiff(undefined);setShowDiff(false);}}>Запомнить текущий состав</button>
     {baseline&&<span className="apps-muted">Исходный снимок сохранён на время просмотра. После изменений снова запустите анализ.</span>}
     {diff&&<button className="nexus-button" aria-pressed={showDiff} onClick={()=>{setShowDiff(!showDiff);setPage(0);}}>Различия · {diff.length}</button>}
    </div>
    {showDiff&&diff&&<>
     {((baseline?.partial??false)||inventory.partial)&&<p className="apps-warning">Неполный охват может повлиять на состав сравнения.</p>}
     {diff.slice(page*limit,(page+1)*limit).map(row=><div className="apps-record" key={row.key}>{row.name} · {row.state}</div>)}
     {!diff.length&&<p className="apps-muted">Изменений в доступных данных нет.</p>}
    </>}
   </>}
  </>}
  {mode==="leftovers"&&<>
    <p className="apps-muted">Проверяются зарегистрированные пути приложений, автозагрузка и связанные цели SCM. Исчезновение файла не доказывает удаление программы.</p>
    {leftovers&&<p role="status">Кандидатов · {leftovers.rows.length}{leftovers.partial&&" · частичный охват"} · {leftovers.elapsed_ms} мс</p>}
  </>}
  {!showDiff&&((mode==="components"&&inventory)||(mode==="leftovers"&&leftovers))&&<div className="apps-actions">
    <input className="apps-input apps-search" aria-label="Поиск компонентов или остатков" value={query} onChange={e=>{setQuery(e.target.value);setPage(0);}} placeholder="Поиск"/>
    {mode==="components"&&<select className="nexus-button" aria-label="Тип компонента" value={filter} onChange={e=>{setFilter(e.target.value);setPage(0);setSelected(undefined);}}>
      <option value="">Все приложения</option>{Object.entries(labels).map(([value,label])=><option value={value} key={value}>{label}</option>)}</select>}
  </div>}
  {mode==="components"&&!showDiff&&inventory&&<>
    {filter==="features"?features.slice(page*limit,(page+1)*limit).map(r=><article className="apps-record" key={r.id}>
      <strong>{r.name}</strong><span>{r.id} · {featureStates[r.state]}</span><small>Win32_OptionalFeature · Возможна потеря функций, зависящих от компонента.</small>
    </article>):applications.slice(page*limit,(page+1)*limit).map(r=><article className="apps-record" key={r.id}>
      <button className="nexus-button" aria-pressed={r.id===selected?.id} disabled={busy} onClick={()=>pick(r)}>{r.name}</button>
      <span>{labels[r.class]}{r.version&&" · "+r.version}{r.publisher&&" · "+r.publisher}</span><small>{r.assessment}</small>
    </article>)}
    {selected&&<section className="apps-record" aria-label="Сведения о компоненте">
     <strong>{selected.name}</strong><span>{selected.package??"Идентификатор пакета Н/Д"} · {selected.scope} · {selected.bytes===null?"Размер Н/Д":formatBytes(selected.bytes)}</span>
     <p>{selected.assessment} · {selected.basis}</p><p>{selected.reinstall}</p>
     <div className="apps-actions">
      <button className="nexus-button" disabled={busy||!selected.package} onClick={()=>void run(async()=>setDetails(await invoke("cleanup_component",{id:selected.id})))}>Прочитать зависимости пакета</button>
      <button className="nexus-button" disabled={busy} onClick={()=>void run(async()=>{
       if(!(await invoke("services_cached")))await invoke("services_inventory");
       setLinks(await invoke("services_links",{name:null,appId:selected.id}));
      })}>Связанные службы</button>
      <button className="nexus-button" onClick={()=>c.openAppFromService(selected.id)}>Открыть в App Manager</button>
     </div>
     {details!==undefined&&<><span>{details?.description??"Назначение в источнике отсутствует."}</span>
      <span>{details?.dependencies?.length?details.dependencies.join(", "):details?.dependencies?"Пакет не вернул зависимостей.":"Список зависимостей недоступен."}</span></>}
     {links?.length===0&&<p className="apps-muted">Подтверждённых совпадений пути SCM нет.</p>}
     {links?.map(link=><button className="nexus-button" key={link.id} title={link.evidence} onClick={()=>c.openService({name:link.id})}>{link.name}</button>)}
    </section>}
  </>}
  {mode==="leftovers"&&matches.slice(page*limit,(page+1)*limit).map((row,i)=><article className="apps-record" key={row.app_id+row.target+i}>
    <strong>{row.name} · {row.status==="missing"?"Объект отсутствует":"Доступ ограничен"}</strong>
    <span>{row.target}</span><small>{row.origin} · {row.basis} · {row.confidence} · {row.bytes===null?"Размер Н/Д":formatBytes(row.bytes)}</small>
    <div className="apps-actions"><button className="nexus-button" onClick={()=>c.openAppFromService(row.app_id)}>Открыть в App Manager</button>
      {row.service&&<button className="nexus-button" onClick={()=>c.openService({name:row.service??undefined})}>Открыть службу</button>}</div>
  </article>)}
  {total>limit&&<div className="apps-actions"><button className="nexus-button" disabled={!page} onClick={()=>setPage(page-1)}>Назад</button>
    <span>{page+1} / {Math.ceil(total/limit)}</span><button className="nexus-button" disabled={(page+1)*limit>=total} onClick={()=>setPage(page+1)}>Далее</button></div>}
 </section>;
}
function compare(before:Inventory,after:Inventory):CompareRow[]{
 const entries=(data:Inventory)=>[
  ...data.applications.map(row=>({key:"app/"+row.id,name:row.name,state:[row.version,row.scope,row.class].join("|")})),
  ...(before.features&&after.features?(data.features??[]).map(row=>({key:"feature/"+row.id,name:row.name,state:row.state})):[]),
 ];
 const previous=new Map(entries(before).map(row=>[row.key,row]));
 const result:CompareRow[]=[];
 for(const row of entries(after)){
  const old=previous.get(row.key);
  if(!old)result.push({...row,state:"Появилась регистрация"});
  else if(row.state!==old.state)result.push({...row,state:"Изменилась версия, состояние или регистрация"});
  previous.delete(row.key);
 }
 return [...result,...[...previous.values()].map(row=>({...row,state:"Запись исчезла из доступного снимка"}))];
}
