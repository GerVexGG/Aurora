export const diagnosticAreas = [
  ["overview", "Обзор"],
  ["firmware", "BIOS и UEFI"],
  ["cpu", "Процессор"],
  ["memory", "Память"],
  ["graphics", "Графика и PCIe"],
  ["storage", "Состояние накопителей"],
  ["security", "Защита Windows"],
  ["drivers", "Драйверы"],
  ["sensors", "Датчики"],
] as const;

export type DiagnosticArea = typeof diagnosticAreas[number][0];
export const availabilityLabels = {
  available: "Доступно", stale: "Снимок устарел", access_denied: "Отказано в доступе",
  driver_missing: "Драйвер отсутствует", driver_blocked: "Драйвер заблокирован",
  unsupported: "Источник не поддерживается", initialization_failed: "Ошибка инициализации",
  service_unavailable: "Источник недоступен", timeout: "Истекло время ожидания", unknown: "Причина не установлена",
};
type Availability = keyof typeof availabilityLabels;

export const findingLabels = {
  healthy: "В норме", warning: "Внимание", critical: "Критично", information: "Информация",
  unavailable: "Данные недоступны", inconclusive: "Недостаточно данных", not_tested: "Проверка не выполнялась",
};

export interface DiagnosticMetric {
  label: string;
  value: string | null;
  unit: string | null;
  source: string;
  status: Availability;
  reason: string | null;
  measured_at: number | null;
}
export interface DiagnosticDevice { title: string; metrics: DiagnosticMetric[] }
export interface DiagnosticFinding {
  title: string;
  category: string;
  status: keyof typeof findingLabels;
  source: string;
  evidence: string;
  explanation: string;
  confidence: string;
  limitations: string;
  recommendation: string;
}
export interface DiagnosticSection {
  schema: 1;
  area: DiagnosticArea;
  at: number;
  inventory_at: number | null;
  partial: boolean;
  devices: DiagnosticDevice[];
  findings: DiagnosticFinding[];
  timings: { source: string; duration_ms: number; status: Availability }[];
  elapsed_ms: number;
}
export interface DiagnosticCache {
  section: DiagnosticSection | null;
  summary: { sections: number; confirmed: number; attention: number };
  section_bytes: number;
}
export interface DriverRow {
  index: number;
  name: string;
  class: string | null;
  category: string;
  manufacturer: string | null;
  version: string | null;
  date: string | null;
  provider: string | null;
  signer: string | null;
  signed: boolean | null;
  code: number | null;
}
export interface DriverPage { revision: string; rows: DriverRow[]; total: number; page: number; per_page: number }

const bytes = new Intl.NumberFormat("ru-RU", { maximumFractionDigits: 2 });
export const sampleWindowMs = 5000;

export function metricStatus(metric: DiagnosticMetric, observedAt: number): Availability {
  if (metric.status === "available" && metric.measured_at !== null && observedAt - metric.measured_at >= sampleWindowMs) {
    return "stale";
  }
  return metric.status;
}

export function metricValue(metric: DiagnosticMetric, observedAt?: number): string {
  const status = observedAt === undefined ? metric.status : metricStatus(metric, observedAt);
  if (status !== "available" || metric.value === null) return "Н/Д";
  if (metric.unit === "Б") {
    const value = Number(metric.value);
    const unit = value >= 1024 ** 4 ? ["ТиБ", 1024 ** 4] as const :
      value >= 1024 ** 3 ? ["ГиБ", 1024 ** 3] as const : null;
    if (unit && Number.isFinite(value)) return `${bytes.format(value / unit[1])} ${unit[0]}`;
  }
  return metric.unit ? `${metric.value} ${metric.unit}` : metric.value;
}

export function deviceStatus(code: number | null) {
  if (code === null) return "Статус Н/Д";
  if (code === 0) return "Код 0 · ошибок нет";
  if (code === 28) return "Код 28 · драйвер не установлен";
  return `Код ${code} · требуется проверка`;
}
