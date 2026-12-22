import type { ReactNode } from "react";
import { AlertCircle, CircleCheck, CircleOff, Clock, Database, Info, Loader2, LockKeyhole, TriangleAlert, XCircle } from "lucide-react";

const state = {
  loading:[Loader2,"Загрузка…"],
  skeleton:[Loader2,"Загрузка данных…"],
  empty:[Database,"Данных пока нет"],
  error:[AlertCircle,"Произошла ошибка"],
  accessDenied:[LockKeyhole,"Доступ ограничен"],
  unavailable:[CircleOff,"Источник недоступен"],
  partial:[TriangleAlert,"Доступна часть данных"],
  cancelled:[XCircle,"Операция отменена"],
  stale:[Clock,"Показаны данные предыдущего снимка"],
  success:[CircleCheck,"Операция завершена"],
  info:[Info,"Информация"],
} as const;
export type FeedbackKind=keyof typeof state;
export function Feedback({kind,title,detail,source,action}:{kind:FeedbackKind;title?:string;detail?:ReactNode;source?:string;action?:{label:string;run:()=>void}}) {
  const [Icon,label]=state[kind];
  const busy=kind==="loading"||kind==="skeleton";
  return <div className="av-feedback nexus-message" data-kind={kind} role={kind==="error"?"alert":"status"} aria-busy={busy||undefined}>
    <Icon size={17} aria-hidden="true" className={busy?"animate-spin":undefined}/>
    <div><strong>{title??label}</strong>{detail&&<p>{detail}</p>}{source&&<small>{source}</small>}
      {kind==="skeleton"&&<span className="av-skeleton" aria-hidden="true"/>}</div>
    {action&&<button type="button" className="nexus-button" onClick={action.run}>{action.label}</button>}
  </div>;
}
