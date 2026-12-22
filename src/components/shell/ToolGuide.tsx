import { useEffect, useRef, useState } from "react";
import { X } from "lucide-react";
import { glossary, tools, type Tool } from "../../lib/toolDirectory";
import { pages, type Tab } from "./navigation";

const termsByTab:Partial<Record<Tab,readonly string[]>>={
  dashboard:["CPU Load"], processes:["CPU Load","Private Memory","Working Set","Process I/O"],
  hardware:["CPU Load","NVMe Composite Temperature","PCIe","XMP","Resizable BAR"],
  diagnostics:["Diagnostic Confidence","NVMe Composite Temperature","SMART","PCIe","XMP","Resizable BAR"],
  network:["DNS latency","P95","Packet Loss"], storage:["Scan Coverage","Logical Size","Allocated Size","Hard Links","SMART"],
  apps:["Digital Signature"],
};

export function ToolGuide({tab,preferred,dismiss,navigate}:{tab:Tab;preferred?:Tool;dismiss:()=>void;navigate:(tool:Tool)=>void}) {
  const dialog=useRef<HTMLDialogElement>(null);
  const local=tools.filter(entry=>entry.destination.tab===tab);
  const [active,setActive]=useState(preferred?.id??local[0]?.id??"");
  const tool=local.find(entry=>entry.id===active);
  const [allTerms,setAllTerms]=useState(false);
  const terms=allTerms?glossary:glossary.filter(([title])=>termsByTab[tab]?.includes(title));
  useEffect(()=>{
    const trigger=document.activeElement;
    const element=dialog.current;
    element?.showModal();
    return ()=>{element?.close();if(trigger instanceof HTMLElement)trigger.focus();};
  },[]);
  return <dialog ref={dialog} className="av-guide" aria-labelledby="aurora-guide-title" onCancel={dismiss}
    onClick={event=>{if(event.target===dialog.current)dismiss();}}>
    <div className="av-guide-sheet">
      <header><h2 id="aurora-guide-title">Справка · {pages[tab].label}</h2>
        <button type="button" className="nexus-button" onClick={dismiss} aria-label="Закрыть справку" autoFocus><X size={17}/></button></header>
      {local.length>1&&<label>Инструмент <select value={active} onChange={event=>setActive(event.target.value)}>{local.map(entry=><option key={entry.id} value={entry.id}>{entry.title}</option>)}</select></label>}
      {tool&&<section aria-labelledby="aurora-tool-title"><h3 id="aurora-tool-title">{tool.title}</h3>
        <dl>{[["Когда применять",tool.purpose],["Источник",tool.source],["Как читать результат",tool.interpretation],
        ["Права",tool.permissions],["Ограничения",tool.limits],["Влияние",tool.impact],["Экспорт",tool.export]].map(([label,body])=><div key={label}><dt>{label}</dt><dd>{body}</dd></div>)}</dl>
        {tool.related.length>0&&<div className="av-guide-links">{tool.related.map(id=>tools.find(item=>item.id===id)).filter(item=>item!==undefined).map(item=>
          <button key={item.id} type="button" className="nexus-button" onClick={()=>{navigate(item);dismiss();}}>{item.title}</button>)}</div>}
      </section>}
      <section><h3>Термины</h3><dl>{terms.map(([title,body])=><div key={title}><dt>{title}</dt><dd>{body}</dd></div>)}</dl>
        <button type="button" className="nexus-button" aria-pressed={allTerms} onClick={()=>setAllTerms(!allTerms)}>{allTerms?"Термины раздела":"Все термины"}</button></section>
    </div>
  </dialog>;
}
