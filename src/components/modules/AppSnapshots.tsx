import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { message } from "../../lib/auroraCore";
type Snapshot = { id: string; created_at: number; count: number; partial: boolean };
type Change = { kind: string; name: string; publisher: string | null; before: string | null; after: string | null; metadata_changed: boolean };
type Comparison = { partial: boolean; changes: Change[] };
const labels: Record<string, string> = { new: "Новая запись", missing: "Запись исчезла", version: "Изменилась версия", metadata: "Изменились сведения" };
export function AppSnapshots({ revision, busy }: { revision?: string; busy: boolean }) {
  const [list, setList] = useState<Snapshot[]>([]);
  const [before, setBefore] = useState("");
  const [after, setAfter] = useState("");
  const [changes, setChanges] = useState<Comparison>();
  const [page, setPage] = useState(0);
  const [removing, setRemoving] = useState<string>();
  const [working, setWorking] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    let alive = true;
    void invoke<Snapshot[]>("apps_snapshot_list").then((value) => { if (alive) setList(value); })
      .catch((error) => { if (alive) setError(message(error)); });
    return () => { alive = false; };
  }, []);
  async function run(work: () => Promise<void>) {
    setError("");
    setWorking(true);
    try { await work(); } catch (error) { setError(message(error)); } finally { setWorking(false); }
  }
  const refresh = async () => setList(await invoke<Snapshot[]>("apps_snapshot_list"));
  const size = 50;
  return <section className="nexus-panel apps-snapshots" aria-label="Снимки приложений">
    <h2>Снимки инвентаризации</h2>
    <p className="apps-muted">Сохраняются сведения из открытого списка. Обновите его перед созданием снимка актуального состояния. Максимум восемь снимков.</p>
    <div className="apps-actions">
      <button type="button" className="nexus-button" disabled={!revision || busy || working || list.length >= 8} onClick={() => void run(async () => {
        await invoke("apps_snapshot_save", { revision }); await refresh();
      })}>Создать снимок</button>
      <span className="apps-muted">{list.length} / 8</span>
    </div>
    {error && <p className="nexus-message nexus-message--error" role="alert">{error}</p>}
    {list.map((snapshot) => <div className="apps-record" key={snapshot.id}>
      <strong>{new Date(snapshot.created_at).toLocaleString("ru-RU")}</strong>
      <span>{snapshot.count} записей{snapshot.partial && " · частичный охват"}</span>
      {removing !== snapshot.id ?
        <button type="button" className="nexus-button" disabled={working} onClick={() => setRemoving(snapshot.id)}>Удалить снимок</button> :
        <div className="apps-actions">
          <button type="button" className="nexus-button" disabled={working} onClick={() => void run(async () => {
            await invoke("apps_snapshot_delete", { id: snapshot.id });
            if (before === snapshot.id) setBefore("");
            if (after === snapshot.id) setAfter("");
            setChanges(undefined); setRemoving(undefined); await refresh();
          })}>Подтвердить удаление снимка</button>
          <button type="button" className="nexus-button" onClick={() => setRemoving(undefined)}>Закрыть</button>
        </div>}
    </div>)}
    {list.length >= 2 && <div className="apps-actions">
      {([[before, setBefore, "Первый снимок"], [after, setAfter, "Второй снимок"]] as const).map(([value, set, label]) =>
        <label key={label}>{label} <select className="nexus-button" value={value} disabled={working} onChange={(event) => {
          set(event.target.value); setChanges(undefined);
        }}>
          <option value="">Выберите время</option>
          {list.map((snapshot) => <option key={snapshot.id} value={snapshot.id}>{new Date(snapshot.created_at).toLocaleString("ru-RU")}</option>)}
        </select></label>)}
      <button type="button" className="nexus-button" disabled={working || !before || !after || before === after} onClick={() => void run(async () => {
        setChanges(await invoke<Comparison>("apps_snapshot_compare", { first: before, second: after })); setPage(0);
      })}>Сравнить снимки</button>
    </div>}
    {changes && <div className="apps-snapshot-results">
      <h3>Изменения · {changes.changes.length}</h3>
      {changes.partial && <p className="apps-warning">Охват различается или мог быть неполным. Сверьте источники перед интерпретацией.</p>}
      <p className="apps-muted">Исчезновение записи само по себе не подтверждает удаление программы.</p>
      {changes.changes.slice(page * size, (page + 1) * size).map((row, index) =>
        <article key={index} className="apps-record"><strong>{row.name} · {labels[row.kind]}</strong>
          <span>{row.publisher ?? "Издатель Н/Д"} · {row.before ?? "Н/Д"} → {row.after ?? "Н/Д"}</span>
          {row.kind === "version" && row.metadata_changed && <small>Также изменились сведения об установке.</small>}
        </article>)}
      {changes.changes.length > size && <div className="apps-actions">
        <button className="nexus-button" type="button" disabled={page === 0} onClick={() => setPage(page - 1)}>Назад</button>
        <span>{page + 1} / {Math.ceil(changes.changes.length / size)}</span>
        <button className="nexus-button" type="button" disabled={(page + 1) * size >= changes.changes.length} onClick={() => setPage(page + 1)}>Далее</button>
      </div>}
    </div>}
  </section>;
}
