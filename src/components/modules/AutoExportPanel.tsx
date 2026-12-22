import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { message, operationModules, type HistoryPage, type ReportFormat } from "../../lib/auroraCore";
import { formats, reportDraft, reportKinds, reportSettings, type ReportDraft } from "../../lib/reportPreferences";
import { Feedback } from "../ui/Feedback";

const date=new Intl.DateTimeFormat("ru",{dateStyle:"medium",timeStyle:"short"});
const displayPath=(path:string)=>path.startsWith("\\\\?\\")?path.slice(4):path;
export function AutoExportPanel() {
  const [page,setPage]=useState<HistoryPage>();
  const [draft,setDraft]=useState<ReportDraft>();
  const [error,setError]=useState("");
  const [saved,setSaved]=useState(false);
  const [busy,setBusy]=useState(false);
  const load=useCallback(()=>invoke<HistoryPage>("core_history",{filter:{query:"",offset:0,limit:1}}),[]);
  useEffect(()=>{
    let live=true;
    let generation=0;
    function refresh() {
      const current=++generation;
      void load().then(value=>{
        if(live&&current===generation){
          setPage(value);
          setDraft(old=>old??reportDraft(value.auto_export));
        }
      }).catch(failure=>{if(live&&current===generation)setError(message(failure));});
    }
    refresh();
    const subscription=listen("aurora-core:history",refresh);
    void subscription.catch(()=>{/* Manual reload remains available. */});
    return ()=>{live=false;void subscription.then(stop=>stop()).catch(()=>{});};
  },[load]);

  async function perform(action:()=>Promise<void>) {
    setBusy(true);
    setError("");
    setSaved(false);
    try {await action();} catch(failure){setError(message(failure));} finally{setBusy(false);}
  }

  if(!page||!draft)return <div className="nexus-panel p-4">{error
    ?<Feedback kind="error" title="Не удалось прочитать настройки экспорта" detail={error} action={{label:"Повторить",run:()=>void perform(async()=>{
      const value=await load();setPage(value);setDraft(reportDraft(value.auto_export));
    })}}/>
    :<Feedback kind="loading"/>}</div>;
  const change=(patch:Partial<ReportDraft>)=>{setDraft({...draft,...patch});setSaved(false);};
  const last=page.last_auto_export;
  return <form className="nexus-panel p-4 av-report-prefs" onSubmit={event=>{
    event.preventDefault();
    void perform(async()=>{
      await invoke("core_history_preferences",{retentionDays:page.retention_days,auto:reportSettings(draft),only:"auto_export"});
      const value=await load();setPage(value);setDraft(reportDraft(value.auto_export));setSaved(true);
    });
  }}>
    <h3 className="font-semibold">Автоматический экспорт отчётов</h3>
    <label className="av-setting-check"><input type="checkbox" checked={draft.enabled} onChange={event=>change({enabled:event.target.checked})}/> Автоматически сохранять сводки завершённых операций</label>
    {draft.enabled&&<>
      <div className="av-report-location">
        <span>Папка для отчётов</span><output className="break-all">{draft.directory?displayPath(draft.directory):"Папка не выбрана"}</output>
        <div><button type="button" className="nexus-button" disabled={busy} onClick={()=>void perform(async()=>{
          const directory=await invoke<string|null>("archive_pick_folder",{title:"Папка для автоматических отчётов"});
          if(directory)change({directory});
        })}>Выбрать папку</button></div>
      </div>
      <div className="av-report-fields">
        <label>Формат <select value={draft.format} onChange={event=>change({format:event.target.value as ReportFormat})}>{formats.map(format=><option key={format} value={format}>{format.toUpperCase()}</option>)}</select></label>
        <label>Максимум отчётов <input type="number" required min={1} max={500} value={Number.isFinite(draft.maxFiles)?draft.maxFiles:""} onChange={event=>change({maxFiles:event.target.valueAsNumber})}/></label>
        <label>Общий размер, МиБ <input type="number" required min={1} max={256} value={Number.isFinite(draft.maxMib)?draft.maxMib:""} onChange={event=>change({maxMib:event.target.valueAsNumber})}/></label>
      </div>
      <details><summary>Типы операций · {draft.kinds.length} из {reportKinds.length}</summary>
        {Object.entries(operationModules).map(([module,title])=><fieldset className="av-report-types my-2" key={module}>
          <legend>{title}</legend>
          {reportKinds.filter(([,group])=>group===module).map(([kind,,label])=><label className="av-setting-check" key={kind}><input type="checkbox"
            checked={draft.kinds.includes(kind)} onChange={event=>change({kinds:event.target.checked?[...draft.kinds,kind]:draft.kinds.filter(value=>value!==kind)})}/> {label}</label>)}
        </fieldset>)}
      </details>
      <p className="text-aurora-muted">Действующие лимиты учитывают автоматические отчёты в выбранной папке. При достижении лимита новый файл не создаётся.</p>
    </>}
    <div><button type="submit" className="nexus-button nexus-button--primary" disabled={busy}>Сохранить настройки экспорта</button></div>
    {error&&<Feedback kind="error" title="Не удалось обновить настройки экспорта" detail={error}/>}
    {saved&&<Feedback kind="success" title="Настройки экспорта сохранены"/>}
    {last?<Feedback kind={last.error?"partial":"success"} title={last.error?"Последний автоэкспорт не выполнен":"Последний автоматический отчёт"}
      detail={last.error??(last.path?displayPath(last.path):undefined)} source={date.format(last.at)}/>
      :<p className="text-aurora-muted">Автоматических отчётов пока нет.</p>}
  </form>;
}
