import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { message } from "../../lib/auroraCore";
import { status,startup } from "./ServicesManager";
type Snapshot={id:string;time:number;count:number;partial:boolean};
type Change={name:string;kind:string;before_state:number|null;after_state:number|null;before_start:number|null;after_start:number|null;configuration:boolean|null};
type Diff={changes:Change[];partial:boolean;rollback:string};
const kind:Record<string,string>={new:"Новая запись",missing:"Запись исчезла",startup:"Изменился запуск",configuration:"Изменилась конфигурация",runtime:"Изменилось состояние"};
export function ServiceSnapshots({revision}:{revision?:string}){
 const [list,setList]=useState<Snapshot[]>([]),[first,setFirst]=useState(""),[second,setSecond]=useState(""),[diff,setDiff]=useState<Diff>(),
 [removing,setRemoving]=useState<string>(),[busy,setBusy]=useState(false),[error,setError]=useState(""),[page,setPage]=useState(0);
 useEffect(()=>{let live=true;void invoke<Snapshot[]>("services_snapshots").then(x=>{if(live)setList(x);}).catch(e=>{if(live)setError(message(e));});return()=>{live=false;};},[]);
 const refresh=async()=>setList(await invoke("services_snapshots"));
 async function run(fn:()=>Promise<void>){setBusy(true);setError("");try{await fn();}catch(e){setError(message(e));}finally{setBusy(false);}}
 return <section className="nexus-panel apps-snapshots" aria-label="Снимки конфигурации SCM">
   <h2>Снимки конфигурации SCM</h2>
   <p className="apps-muted">Снимок повторно читает конфигурацию и состояние служб из открытой инвентаризации. Для проверки состава сначала обновите список. Хранится до восьми снимков.</p>
   {error&&<p role="alert" className="nexus-message nexus-message--error">{error}</p>}
   <div className="apps-actions"><button className="nexus-button" disabled={!revision||busy||list.length>=8} onClick={()=>void run(async()=>{
    await invoke("services_task",{revision,name:null,task:{type:"snapshot"}});await refresh();
   })}>Создать снимок служб</button><span>{list.length}/8</span></div>
   {list.map(s=><article className="apps-record" key={s.id}>
    <strong>{new Date(s.time).toLocaleString("ru-RU")}</strong><span>{s.count} записей{s.partial&&" · частичное покрытие"}</span>
    {removing===s.id?<div className="apps-actions"><button className="nexus-button" disabled={busy} onClick={()=>void run(async()=>{
     await invoke("services_snapshot_delete",{id:s.id});setRemoving(undefined);setDiff(undefined);if(first===s.id)setFirst("");if(second===s.id)setSecond("");await refresh();
    })}>Подтвердить удаление снимка</button><button className="nexus-button" onClick={()=>setRemoving(undefined)}>Отмена</button></div>
    :<button className="nexus-button" disabled={busy} onClick={()=>setRemoving(s.id)}>Удалить снимок</button>}
   </article>)}
   {list.length>=2&&<div className="apps-actions">
    {([[first,setFirst,"Ранний снимок"],[second,setSecond,"Поздний снимок"]] as const).map(([value,update,label])=><label key={label}>{label} <select className="nexus-button" value={value} disabled={busy} onChange={e=>{update(e.target.value);setDiff(undefined);}}>
      <option value="">Выберите</option>{list.map(s=><option value={s.id} key={s.id}>{new Date(s.time).toLocaleString("ru-RU")} · {s.id.slice(-4)}</option>)}</select></label>)}
    <button className="nexus-button" disabled={busy||!first||!second||first===second} onClick={()=>void run(async()=>{setDiff(await invoke("services_compare",{from:first,to:second}));setPage(0);})}>Сравнить снимки служб</button>
   </div>}
   {diff&&<div className="apps-snapshot-results">
    <h3>Различия · {diff.changes.length}</h3>{diff.partial&&<p className="apps-warning">В одном из снимков данные частичные.</p>}
    <p className="apps-muted">Сравнение служит для просмотра. Восстановление конфигурации служб недоступно.</p>
    {diff.changes.slice(page*40,(page+1)*40).map(r=><article className="apps-record" key={r.name}><strong>{r.name} · {kind[r.kind]}</strong>
      <span>{status(r.before_state)} → {status(r.after_state)}</span><small>{startup(r.before_start)} → {startup(r.after_start)}{r.configuration===true&&" · изменены параметры конфигурации"}</small></article>)}
    {diff.changes.length>40&&<div className="apps-actions"><button className="nexus-button" disabled={!page} onClick={()=>setPage(page-1)}>Назад</button>
     <span>{page+1} / {Math.ceil(diff.changes.length/40)}</span><button className="nexus-button" disabled={(page+1)*40>=diff.changes.length} onClick={()=>setPage(page+1)}>Далее</button></div>}
   </div>}
 </section>;
}
