export type InstallKind = "win32" | "msi" | "msix";
export type Filter = "all" | "desktop" | "packages" | "user" | "system" | "large" | "recent" | "incomplete";
export type Sort = "name" | "size" | "date";

export interface Application {
  id: string;
  name: string;
  publisher: string | null;
  version: string | null;
  kind: InstallKind;
  architecture: string | null;
  date: string | null;
  installed_ms: number | null;
  bytes: number | null;
  location: string | null;
  scope: string;
  identifier: string | null;
  source: string;
  system: boolean;
  component: string | null;
  management: "registered" | "restricted" | "windows" | "unknown";
}
export interface Inventory {
  revision: string;
  entries: Application[];
  warnings: string[];
  skipped: number;
  elapsed_ms: number;
}
export const kinds: Record<InstallKind, string> = { win32: "Win32", msi: "MSI", msix: "AppX / MSIX" };
const compareText = new Intl.Collator("ru", { numeric: true, sensitivity: "base" }).compare;
function dateValue(app: Application) {
  return app.installed_ms ?? (app.date ? Date.parse(app.date) : null);
}
export function shownDate(app: Application) {
  const value = dateValue(app);
  return value === null || !Number.isFinite(value) ? "Н/Д" :
    new Date(value).toLocaleDateString("ru-RU", app.date ? { timeZone: "UTC" } : undefined);
}
export function applications(rows: Application[], query: string, filter: Filter, sort: Sort, descending: boolean, now = Date.now()) {
  const term = query.trim().toLowerCase();
  const earliest = now - 30 * 86_400_000;
  return rows.filter((app) => {
    if (term && ![app.name, app.publisher, app.version].some((part) => part?.toLowerCase().includes(term))) return false;
    const date = dateValue(app);
    switch (filter) {
      case "desktop": return app.kind !== "msix";
      case "packages": return app.kind === "msix";
      case "user": return app.scope === "Текущий пользователь";
      case "system": return app.system;
      case "large": return (app.bytes ?? 0) >= 1024 ** 3;
      case "recent": return date !== null && date >= earliest && date <= now;
      case "incomplete": return !app.version || !app.publisher || app.bytes === null || !app.location;
      default: return true;
    }
  }).sort((a, b) => {
    if (sort === "name") return (descending ? -1 : 1) * compareText(a.name, b.name) || a.id.localeCompare(b.id);
    const x = sort === "date" ? dateValue(a) : a.bytes, y = sort === "date" ? dateValue(b) : b.bytes;
    if (x === null || y === null) return Number(x === null) - Number(y === null) || compareText(a.name, b.name) || a.id.localeCompare(b.id);
    return (descending ? -1 : 1) * (x - y) || compareText(a.name, b.name) || a.id.localeCompare(b.id);
  });
}
