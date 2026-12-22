import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Feedback } from "../ui/Feedback";
import { ListChecks } from "lucide-react";
import { useCoreOperations } from "../../hooks/useCoreOperations";
import { duration, isActive, message, operationLabels, operationModules, rollbackLabels, type Operation } from "../../lib/auroraCore";

export function OperationsIndicator({ open }: { open: () => void }) {
  const { items } = useCoreOperations();
  const active = items.filter(item => isActive(item.status)).length;
  return <button className="av-search" type="button" title={"Центр операций · " + active + " активных"}
    aria-label={"Центр операций · " + active + " активных"} onClick={open}>
    <ListChecks size={15}/>{active > 0 && <kbd>{active}</kbd>}
  </button>;
}

export function OperationDetails({ operation, time }: { operation: Operation; time: number }) {
  return <section className="nexus-panel p-4 space-y-2" aria-label="Подробности операции">
    <h2 className="font-semibold">{operation.title}</h2>
    <p className="text-sm text-[var(--nexus-muted)]">{operationModules[operation.module] ?? operation.module} · {operationLabels[operation.status]} · {duration(operation, time)}</p>
    <p className="text-sm">{operation.stage}</p>
    {isActive(operation.status) && <div className="flex gap-3 items-center text-xs">
      {operation.progress === null ? <span>Прогресс не вычисляется</span> : <><progress className="accent-cyan-400" max={100} value={operation.progress}/><span>{operation.progress}%</span></>}
      {!operation.can_cancel && <span>Отмена на этом этапе недоступна</span>}
    </div>}
    {operation.result && <p className="text-sm">{operation.result.summary} Обработано {operation.result.processed.toLocaleString("ru")}. Ошибок {operation.result.errors.toLocaleString("ru")}.</p>}
    {operation.error&&<Feedback kind={
      operation.status==="cancelled"?"cancelled":
      operation.error.category==="access_denied"?"accessDenied":
      operation.error.category==="partial_failure"?"partial":
      operation.error.category==="dependency_unavailable"||operation.error.category==="unsupported"?"unavailable":"error"
    } detail={operation.error.message} source={operation.error.code}/>}
    {operation.warnings.length > 0 && <ul className="space-y-1 text-xs text-amber-200">{operation.warnings.map(warning => <li key={warning}>{warning}</li>)}</ul>}
    {!isActive(operation.status) && <p className="text-xs text-[var(--nexus-muted)]">Восстановление · {rollbackLabels[operation.rollback]}</p>}
  </section>;
}

export function OperationsModule() {
  const { items, error, loaded } = useCoreOperations();
  const [id, setId] = useState("");
  const [actionError, setActionError] = useState("");
  const [time, setTime] = useState(Date.now);
  const active = items.some(item => isActive(item.status));
  useEffect(() => {
    if (!active) return;
    const timer = window.setInterval(() => setTime(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [active]);
  const chosen = items.find(item => item.id === id) ?? items[0];
  async function cancel(id: string) {
    setActionError("");
    try { await invoke("core_cancel_operation", { id }); }
    catch (error) { setActionError(message(error)); }
  }
  return <div className="space-y-4">
    <h1 className="text-2xl font-semibold">Центр операций</h1>
    {error&&<Feedback kind={items.length?"stale":"unavailable"} title="Центр операций не получил новые данные" detail={error}/>}
    {actionError&&<Feedback kind="error" title="Действие не выполнено" detail={actionError}/>}
    {!items.length&&!error&&<Feedback kind={loaded?"empty":"skeleton"} title={loaded?"Операций в этой сессии пока нет.":"Загрузка операций…"}/>}
    <div className="grid gap-4 xl:grid-cols-2">
      {items.length > 0 && <ul className="nexus-panel p-3 space-y-1">
        {items.map(item => <li className="flex flex-wrap items-center gap-2" key={item.id}>
          <button type="button" className="nexus-button grow text-left" aria-pressed={chosen?.id === item.id} onClick={() => setId(item.id)}>
            <span className="flex grow flex-col gap-1"><b>{item.title}</b><small>{operationLabels[item.status]} · {duration(item, time)}</small></span>
          </button>
          {item.can_cancel && <button type="button" className="nexus-button" onClick={() => void cancel(item.id)}>Отменить</button>}
        </li>)}
      </ul>}
      {chosen && <OperationDetails operation={chosen} time={time}/>}
    </div>
  </div>;
}

