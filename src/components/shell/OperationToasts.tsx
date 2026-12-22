import { useEffect, useRef, useState } from "react";
import { useCoreOperations } from "../../hooks/useCoreOperations";
import { isActive, operationLabels, operationModules, type Operation } from "../../lib/auroraCore";
import { Feedback, type FeedbackKind } from "../ui/Feedback";

const tones = { completed:"success",completed_with_warnings:"partial",failed:"error",cancelled:"cancelled",interrupted:"partial" } satisfies Partial<Record<Operation["status"],FeedbackKind>>;
type Notice={ id:string; title:string; kind:FeedbackKind; expires:number };
export function safeOperationNotice(operation:Operation):Omit<Notice,"expires">|null {
  if (isActive(operation.status) || !Object.prototype.hasOwnProperty.call(tones,operation.status)) return null;
  const status=operation.status as keyof typeof tones;
  const module=Object.prototype.hasOwnProperty.call(operationModules,operation.module)?operationModules[operation.module]:"AURORA";
  return {id:operation.id,kind:tones[status],title:module+" · "+operationLabels[status]};
}

export function OperationToasts() {
  const {items,loaded}=useCoreOperations();
  const seen=useRef<Set<string>|null>(null);
  const [notices,setNotices]=useState<Notice[]>([]);
  useEffect(()=>{
    if(!loaded)return;
    const terminal=items.filter(item=>!isActive(item.status));
    const previous=seen.current;
    seen.current=new Set(terminal.map(item=>item.id));
    if(!previous)return;
    const expires=Date.now()+6500;
    const fresh=terminal.filter(item=>!previous.has(item.id)).map(safeOperationNotice).filter(item=>item!==null);
    if(fresh.length)setNotices(current=>[...current,...fresh.map(item=>({...item,expires}))].slice(-3));
  },[items,loaded]);
  useEffect(()=>{
    if(!notices.length)return;
    const timeout=window.setTimeout(()=>setNotices(items=>items.filter(item=>item.expires>Date.now())),Math.max(0,Math.min(...notices.map(item=>item.expires))-Date.now()));
    return ()=>window.clearTimeout(timeout);
  },[notices]);
  return <aside className="av-toast-region" aria-label="Уведомления об операциях">
    {notices.map(notice=><div key={notice.id}><Feedback kind={notice.kind} title={notice.title}
      action={{label:"Закрыть",run:()=>setNotices(items=>items.filter(item=>item.id!==notice.id))}}/></div>)}
  </aside>;
}
