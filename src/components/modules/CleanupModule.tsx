import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ModuleHeader } from "../ui/ModuleHeader";
import { AlertTriangle, Folder, RefreshCw, Shield, Trash2 } from "lucide-react";
import { formatBytes, type CleanupCategory, type CleanupReport, type CleanupSkips } from "../../lib/studio";
import { canSelectCleanup, recommendedCleanupIds, requiresCleanupReview } from "../../lib/cleanupSelection";
import { isActive, message, type ReportFormat } from "../../lib/auroraCore";
import { useCoreOperations } from "../../hooks/useCoreOperations";
import type { NexusController } from "../../hooks/useNexusController";
import type { SelectedFile } from "../../hooks/useCleanupCenter";
import { UtilityConfirmDialog } from "../ui/UtilityConfirmDialog";
import { CleanupObjects } from "./CleanupObjects";
import { CleanupInspector } from "./CleanupInspector";
import "./AppManager.css";

const tabs={overview:"Обзор",files:"Файлы",components:"Компоненты Windows",leftovers:"Остатки приложений",results:"Результаты"};
type Tab=keyof typeof tabs;
const skipLabels:Record<keyof CleanupSkips,string>={
 access:"Отказ в доступе",busy:"Занято",protected:"Исключено правилами",error:"Ошибка",missing:"Исчезло",
 changed:"Изменилось",unverified:"Результат не подтверждён",duplicate:"Совпавшая идентичность",
};
const skips=(row:CleanupSkips)=>Object.entries(row).filter(([,value])=>value>0)
 .map(([key,value])=>skipLabels[key as keyof CleanupSkips]+" "+value.toLocaleString("ru-RU")).join(" · ");

function CategoryRow({category,checked,disabled,onToggle,openSettings}:{
 category:CleanupCategory;checked:boolean;disabled:boolean;onToggle:()=>void;openSettings:()=>void;
}){
 return <div className="avs-category grid grid-cols-[auto_minmax(0,1fr)_auto] items-start gap-3 px-4 py-3">
  <input aria-label={category.name} type="checkbox" checked={checked} disabled={disabled} onChange={onToggle} className="mt-1 size-4 accent-[#00cadd]"/>
  <div className="min-w-0 text-sm">
   <strong>{category.name}</strong><p className="apps-muted">{category.description}</p>
   <p className="mt-1 text-xs">{category.effect}</p>
   <p className="mt-1 flex items-center gap-1 apps-muted"><Folder size={12}/>{category.paths_hint}</p>
   <p className="apps-muted">{category.kind} · {category.mode==="delete"?"Удаление по подтверждённому снимку":category.mode==="windows"?"Штатное обслуживание":"Только анализ"}
      {category.min_age_days>0&&" · от "+category.min_age_days+" дн."}</p>
   {category.requires_admin&&<p className="mt-1 flex items-center gap-1 text-xs text-amber-200"><Shield size={12}/> Для удаления или чтения части данных нужны права администратора</p>}
   {category.partial&&<p className="apps-warning">{category.coverage==="unavailable"?"Категория недоступна":"Частичное покрытие"}</p>}
   {category.coverage==="empty"&&<p className="apps-muted">Подходящих файлов нет</p>}
   {skips(category.skipped)&&<p className="apps-muted">{skips(category.skipped)}</p>}
   {category.mode==="windows"&&<button className="nexus-button mt-2" onClick={openSettings}>Открыть память Windows</button>}
  </div>
  <div className="text-right text-xs tabular-nums">
    <p>{category.coverage==="unavailable"?"Файлы Н/Д":category.files_count.toLocaleString("ru-RU")+" файл."}</p>
    <p>{category.coverage==="unavailable"?"Логический размер Н/Д":formatBytes(category.size_bytes)+" логически"}</p>
    <p className="apps-muted">{category.allocated_bytes===null?"Выделенное место Н/Д":formatBytes(category.allocated_bytes)+" выделено"}</p>
  </div>
 </div>;
}

export function CleanupModule({c}:{c:NexusController}){
 const {preview,cleanupCategories,selectedCleanupIds,setSelectedCleanupIds,isScanningCleanup,isCleaning,
   confirmCleanupOpen,setConfirmCleanupOpen,cleanupReport,cleanupError,handleScanCleanup,handleToggleCleanupCategory,
   handleExecuteCleanup,isElevatedAdmin,verified,verifyError}=c;
 const [tab,setTab]=useState<Tab>("overview"),[file,setFile]=useState<SelectedFile>(),[error,setError]=useState(""),[notice,setNotice]=useState("");
 const {items}=useCoreOperations();
 const operations=items.filter(item=>["cleanup","services","apps"].includes(item.module)&&isActive(item.status));
 const busy=isScanningCleanup||isCleaning;
 const selected=cleanupCategories.filter(category=>selectedCleanupIds.includes(category.id)&&canSelectCleanup(category,isElevatedAdmin));
 const estimate=selected.reduce((sum,category)=>sum+category.estimate_bytes,0);
 const selection=file?[cleanupCategories.find(category=>category.id===file.category)].filter(x=>x!==undefined):selected;
 const apply=async()=>{
   const single=file;setFile(undefined);setTab("results");
   await handleExecuteCleanup(single);
 };
 return <div className="avs-module avs-cleanup w-full space-y-4">
  <ModuleHeader module="cleanup" title="Центр очистки" description="Предварительный анализ, файлы и обслуживание Windows" actions={
   <button type="button" className="nexus-button" disabled={busy} onClick={()=>void handleScanCleanup()}>
    <RefreshCw size={15} className={isScanningCleanup?"animate-spin":undefined}/>{isScanningCleanup?"Проверка…":"Проверить систему"}
   </button>}/>
  <nav className="nexus-panel apps-toolbar" aria-label="Разделы центра очистки">
   {Object.entries(tabs).map(([id,name])=><button className="nexus-button" key={id} aria-pressed={tab===id} onClick={()=>{setTab(id as Tab);setError("");setNotice("");}}>{name}</button>)}
  </nav>
  {operations.map(op=><div className="nexus-panel apps-toolbar" role="status" key={op.id}>{op.title} · {op.stage}
   {op.progress!==null&&<progress value={op.progress} max={100} aria-label={op.title}/>}
   {op.can_cancel&&op.status!=="cancelling"&&<button className="nexus-button" onClick={()=>void invoke("core_cancel_operation",{id:op.id}).catch(e=>setError(message(e)))}>Отменить</button>}
  </div>)}
  {(cleanupError||error)&&<p role="alert" className="nexus-message nexus-message--error">{cleanupError||error}</p>}
  {notice&&<p role="status" className="apps-note">{notice}</p>}
  {tab==="overview"&&(!preview?<div className="avs-cleanup-welcome"><Folder size={22}/><div>
     <h2>{isScanningCleanup?"Анализируем категории":"Данные ещё не проверены"}</h2>
     <p className="apps-muted">Запустите проверку для списка файлов и оценки выделенного места.</p>
    </div></div>:<div className="avs-cleanup-workspace">
   <section className="nexus-panel divide-y divide-[#202B38]" aria-label="Категории очистки">
    <div className="avs-cleanup-total"><h2>Категории очистки</h2><span>{preview.elapsed_ms.toLocaleString("ru-RU")} мс</span></div>
    {cleanupCategories.map(category=><CategoryRow key={category.id} category={category} checked={selectedCleanupIds.includes(category.id)}
     disabled={busy||!canSelectCleanup(category,isElevatedAdmin)} onToggle={()=>handleToggleCleanupCategory(category.id)}
     openSettings={()=>void invoke("cleanup_windows",{page:"storage"}).then(()=>setNotice("Открыты Параметры Windows.")).catch(e=>setError(message(e)))}/>)}
   </section>
   <aside className="nexus-panel avs-cleanup-review">
    <h3>Оценка по выбранному снимку</h3><strong>{formatBytes(estimate)}</strong>
    <p>{selected.length} категорий · {selected.reduce((sum,c)=>sum+c.eligible_count,0)} файлов</p>
    <p>Эта оценка отражает выделенное место. Фактическое изменение свободного места измеряется отдельно.</p>
    <button className="nexus-button" disabled={busy||!recommendedCleanupIds(cleanupCategories,isElevatedAdmin).length}
      onClick={()=>setSelectedCleanupIds(recommendedCleanupIds(cleanupCategories,isElevatedAdmin))}>Выбрать воспроизводимый кеш</button>
    <button className="nexus-button" disabled={busy} onClick={()=>setTab("files")}>Посмотреть файлы</button>
    <button className="nexus-button nexus-button--danger" disabled={busy||!selected.length}
      onClick={()=>{setFile(undefined);setConfirmCleanupOpen(true);}}><Trash2 size={15}/> Очистить выбранное</button>
   </aside>
  </div>)}
  {tab==="files"&&(preview?<CleanupObjects key={preview.id} preview={preview.id} categories={cleanupCategories} busy={busy}
     onSelect={file=>{setFile(file);setConfirmCleanupOpen(true);}}/>:<p className="apps-muted">Сначала запустите предварительный анализ.</p>)}
  {(tab==="components"||tab==="leftovers")&&<CleanupInspector mode={tab} c={c}/>}
  {tab==="results"&&(cleanupReport?<Results report={cleanupReport} verified={verified} verifyError={verifyError} busy={busy} onRepeat={()=>void handleScanCleanup()}/>
   :<p className="apps-muted" role="status">{isCleaning?"Выполняется подтверждённая очистка…":"Результаты очистки появятся здесь."}</p>)}
  {confirmCleanupOpen&&selection.length>0&&<UtilityConfirmDialog title={file?"Удалить этот файл?":"Удалить файлы выбранных категорий?"}
   confirmLabel="Подтвердить удаление" onCancel={()=>{setConfirmCleanupOpen(false);setFile(undefined);}} onConfirm={()=>void apply()}>
   <p>Удаление необратимо. AURORA повторно проверит идентичность файлов из снимка.</p>
   {file&&<p className="break-all">{file.name}</p>}
   <p>Оценка выделенного места · {formatBytes(file?.allocated??estimate)}</p>
   <ul className="space-y-2">{selection.map(category=><li key={category.id}><strong>{category.name}</strong>
    {requiresCleanupReview(category.id)&&<AlertTriangle className="inline ml-2" size={13}/>}<p>{category.effect}</p></li>)}</ul>
  </UtilityConfirmDialog>}
 </div>;
}

function Results({report,verified,verifyError,busy,onRepeat}:{
 report:CleanupReport;verified:boolean;verifyError:string|null;busy:boolean;onRepeat:()=>void;
}){
 const [format,setFormat]=useState<ReportFormat>("json"),[note,setNote]=useState(""),[saving,setSaving]=useState(false);
 async function save(){
  setSaving(true);setNote("");
  try{
   const directory=await invoke<string|null>("archive_pick_folder",{title:"Папка сводки очистки"});
   if(directory){const path=await invoke<string>("core_export",{ids:[report.id],directory,replace:false,format});setNote("Сводка сохранена · "+path);}
  }catch(e){setNote(message(e));}finally{setSaving(false);}
 }
 const omitted=report.categories.reduce((sum,c)=>sum+Object.values(c.skipped).reduce((n,value)=>n+value,0),0);
 const errors=report.categories.reduce((sum,c)=>sum+c.skipped.error+c.skipped.access+c.skipped.unverified,0);
 return <section className="nexus-panel apps-snapshots" aria-label="Результат очистки">
  <h2>{report.cancelled?"Очистка остановлена":omitted?"Очистка завершилась с пропусками":"Очистка завершена"}</h2>
  <p>Обработано {report.requested-report.unprocessed} из {report.requested} · удалено {report.deleted} · пропущено {omitted} · ошибок и неподтверждённых {errors} · осталось {report.unprocessed}</p>
  <p>{formatBytes(report.logical_bytes)} логический объём удалённых файлов · {formatBytes(report.allocated_bytes)} выделено у этих файлов до удаления · {report.elapsed_ms} мс</p>
  {report.drive_changes.map(d=><p key={d.drive}>Свободное место {d.drive} · {formatBytes(d.before)} → {formatBytes(d.after)}. Измерение включает параллельные изменения Windows.</p>)}
  {report.categories.map(row=><article key={row.id} className="apps-record"><strong>{row.name}</strong><span>Подтверждено удаление {row.deleted} файлов</span>{skips(row.skipped)&&<span>{skips(row.skipped)}</span>}</article>)}
  {verified&&<p role="status">Предварительный анализ после очистки обновлён.</p>}
  {verifyError&&<p className="apps-warning">Повторная проверка не завершилась · {verifyError}</p>}
  <div className="apps-actions">
   <button className="nexus-button" disabled={busy} onClick={onRepeat}>Проверить ещё раз</button>
   <select className="nexus-button" aria-label="Формат сводки очистки" onChange={e=>setFormat(e.target.value as ReportFormat)} value={format}><option value="json">JSON</option><option value="csv">CSV</option><option value="html">HTML</option></select>
   <button className="nexus-button" disabled={saving} onClick={()=>void save()}>Экспорт безопасной сводки</button>
  </div>
  {note&&<p role="status" className="apps-note">{note}</p>}
 </section>;
}
