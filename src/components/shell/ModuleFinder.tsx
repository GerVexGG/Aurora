import { useEffect, useRef, useState } from "react";
import { ArrowUpRight, Search, X } from "lucide-react";
import { groupFor, pages, type Tab } from "./navigation";
import { searchTools, tools, type Destination, type Tool } from "../../lib/toolDirectory";

const modules = (Object.keys(pages) as Tab[]).map(tab=>({
  id:"module."+tab,title:pages[tab].label,keywords:tab+" "+groupFor(tab),
  purpose:groupFor(tab),destination:{tab} as Destination,
}));
export function ModuleFinder({dismiss,activate}:{dismiss:()=>void;activate:(target:Destination,tool?:Tool)=>void}) {
  const dialog=useRef<HTMLDialogElement>(null);
  const [query,setQuery]=useState("");
  const entries=searchTools<Tool|typeof modules[number]>([...modules,...tools],query);
  useEffect(()=>{
    const trigger=document.activeElement;
    const element=dialog.current;
    element?.showModal();
    return ()=>{element?.close();if(trigger instanceof HTMLElement)trigger.focus();};
  },[]);
  function select(entry:(typeof entries)[number]) {
    activate(entry.destination, "source" in entry ? entry : undefined);
    dismiss();
  }
  return <dialog ref={dialog} className="av-finder" aria-label="Поиск инструментов" onCancel={dismiss}
    onClick={event=>{if(event.target===dialog.current)dismiss();}}
    onKeyDown={event=>{
      if(!["ArrowDown","ArrowUp"].includes(event.key))return;
      const items=Array.from(dialog.current?.querySelectorAll<HTMLButtonElement>(".av-finder-list button")??[]);
      if(!items.length)return;
      event.preventDefault();
      const index=items.indexOf(document.activeElement as HTMLButtonElement);
      const next=event.key==="ArrowDown"?index+1:index<0?items.length-1:index-1;
      items[(next+items.length)%items.length].focus();
    }}>
    <div className="av-finder-content">
      <div className="av-finder-field"><Search size={19} aria-hidden="true"/><input autoFocus aria-label="Название инструмента или раздела" placeholder="Найти инструмент или раздел…" value={query} maxLength={140}
        onChange={event=>setQuery(event.target.value)}
        onKeyDown={event=>{if(event.key==="Enter"&&entries[0]){event.preventDefault();select(entries[0]);}}}/>
        <button type="button" aria-label="Закрыть поиск" onClick={dismiss}><X size={16}/></button>
      </div>
      <div className="av-finder-list">
        {entries.map(entry=>{const Icon=pages[entry.destination.tab].icon;
          return <button type="button" key={entry.id} onClick={()=>select(entry)}><Icon size={17} aria-hidden="true"/>
            <span><b>{entry.title}</b><small>{entry.purpose}</small></span><ArrowUpRight size={14} aria-hidden="true"/></button>;
        })}
        {!entries.length&&<p role="status">Инструменты и разделы не найдены</p>}
      </div>
    </div>
  </dialog>;
}
