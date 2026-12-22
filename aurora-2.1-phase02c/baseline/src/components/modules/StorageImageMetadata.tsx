import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Copy, Download } from "lucide-react";
import type { ToolFile } from "./StorageIntelligence";
import { message } from "../../lib/auroraCore";
import { copyTextToClipboard } from "../../lib/studio";

interface Field { name: string; value: string }
interface Metadata {
  format: string; width: number; height: number; decoded_bits_per_pixel: number;
  created: number | null; modified: number | null; icc_bytes: number | null; orientation: number | null;
  status: "ok" | "partial" | "read_error" | "absent";
  fields: Field[]; raw: Field[]; xmp: string | null; iptc: string | null;
}
const formatDate = new Intl.DateTimeFormat("ru", { dateStyle: "medium", timeStyle: "short" });
const labels: Record<Metadata["status"], string> = {
  ok: "Метаданные прочитаны", partial: "Метаданные прочитаны частично",
  read_error: "Ошибка чтения метаданных", absent: "Дополнительные метаданные отсутствуют",
};

export function StorageImageMetadata({ scanId, file }: { scanId: number; file: ToolFile }) {
  const [data, setData] = useState<Metadata | null>(null);
  const [error, setError] = useState("");
  const [note, setNote] = useState("");
  const [privateFields, setPrivateFields] = useState(false);
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    let active = true;
    void invoke<Metadata>("storage_image_metadata", { scanId, id: file.id })
      .then(value => { if (active) setData(value); })
      .catch(cause => { if (active) setError(message(cause)); });
    return () => { active = false; };
  }, [file.id, scanId]);

  async function save() {
    setSaving(true);
    setNote("");
    setError("");
    try {
      const directory = await invoke<string | null>("archive_pick_folder", { title: "Сохранить отчёт о метаданных" });
      if (!directory) return;
      const path = await invoke<string>("storage_metadata_export", { scanId, id: file.id, directory, sensitive: privateFields });
      setNote(path);
    } catch (cause) { setError(message(cause)); }
    finally { setSaving(false); }
  }

  function renderField(field: Field) {
    return <div className="avs-meta-field" key={field.name}>
      <dt>{field.name}</dt><dd>{field.value}</dd>
      <button type="button" className="nexus-button" aria-label={"Копировать " + field.name} onClick={() => {
        void copyTextToClipboard(field.value).then(() => setNote("Скопировано · " + field.name)).catch(cause => setError(message(cause)));
      }}><Copy size={13} /></button>
    </div>;
  }

  return <div className="avs-meta">
    <small title={file.path}>{file.path}</small>
    {!data && !error && <p role="status">Читаем метаданные…</p>}
    {error && <p className="nexus-message nexus-message--error" role="alert">{error}</p>}
    {data && <>
      <p role="status" className={data.status === "partial" || data.status === "read_error" ? "avs-tool-warning" : ""}>{labels[data.status]}</p>
      <dl>{[
        ["Формат", data.format], ["Разрешение", data.width + " × " + data.height],
        ["Бит на пиксель после декодирования", String(data.decoded_bits_per_pixel)],
        ["Ориентация EXIF", data.orientation == null ? "" : String(data.orientation)],
        ["Встроенный ICC", data.icc_bytes == null ? "" : data.icc_bytes + " Б"],
        ["Файл создан", data.created == null ? "" : formatDate.format(data.created)],
        ["Файл изменён", data.modified == null ? "" : formatDate.format(data.modified)],
      ].filter(([, value]) => value !== "").map(([name, value]) => renderField({ name, value }))}
      {data.fields.map(renderField)}</dl>
      {(data.raw.length > 0 || data.xmp || data.iptc) && <details>
        <summary>Исходные теги</summary>
        <dl>{data.raw.map((field, index) => renderField({ ...field, name: field.name + " · " + (index + 1) }))}
          {data.xmp && renderField({ name: "XMP", value: data.xmp })}
          {data.iptc && renderField({ name: "IPTC (hex)", value: data.iptc })}
        </dl>
      </details>}
      <div className="avs-tool-actions">
        <label><input type="checkbox" checked={privateFields} disabled={saving} onChange={event => setPrivateFields(event.target.checked)} />
          {" "}Включить исходные теги, GPS и сведения об авторе в CSV</label>
        <button type="button" className="nexus-button" disabled={saving} onClick={() => void save()}><Download size={14} /> Экспорт метаданных</button>
      </div>
      {note && <p role="status">{note}</p>}
    </>}
  </div>;
}

