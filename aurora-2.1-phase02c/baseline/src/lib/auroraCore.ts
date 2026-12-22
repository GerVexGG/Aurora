export type OperationKind = "storage_scan" | "storage_duplicates" | "storage_similar_images" | "storage_hash" | "storage_export" | "cleanup_preview" | "zip_create" | "polling_change" | "polling_rollback";
export type OperationStatus = "queued" | "running" | "cancelling" | "cancelled" | "completed" | "completed_with_warnings" | "failed" | "interrupted";
export type RollbackState = "available" | "unavailable" | "conflict" | "in_progress" | "restored" | "partially_restored" | "failed";
export type ErrorCategory = "access_denied" | "not_found" | "unsupported" | "invalid_input" | "timeout" | "cancelled" | "conflict" | "resource_busy" | "dependency_unavailable" | "partial_failure" | "internal_error";
export type ReportFormat = "json" | "csv" | "html";

export interface CoreError {
  code: string;
  message: string;
  source: string;
  category: ErrorCategory;
  retryable: boolean;
  os_code: number | null;
}

export interface Operation {
  id: string;
  module: string;
  kind: OperationKind;
  title: string;
  status: OperationStatus;
  created_at: number;
  started_at: number | null;
  finished_at: number | null;
  progress: number | null;
  stage: string;
  can_cancel: boolean;
  result: { summary: string; processed: number; errors: number; bytes: number | null } | null;
  error: CoreError | null;
  warnings: string[];
  rollback: RollbackState;
}

export interface HistoryFilter {
  module?: string;
  query: string;
  status?: OperationStatus;
  from?: number;
  to?: number;
  offset: number;
  limit: number;
}
export interface AutoExport { directory: string; format: ReportFormat }
export interface HistoryPage {
  items: Operation[];
  total: number;
  retention_days: number;
  auto_export: AutoExport | null;
  notice: string | null;
}
export interface RollbackPreview { state: RollbackState; current: number | null; restore: number | null }

export const operationLabels: Record<OperationStatus, string> = {
  queued: "В очереди", running: "Выполняется", cancelling: "Отмена", cancelled: "Отменена",
  completed: "Завершена", completed_with_warnings: "С предупреждениями", failed: "Ошибка", interrupted: "Прервана",
};
export const rollbackLabels: Record<RollbackState, string> = {
  available: "Доступно", unavailable: "Недоступно", conflict: "Обнаружено изменение", in_progress: "Выполняется",
  restored: "Восстановлено", partially_restored: "Частично восстановлено", failed: "Ошибка восстановления",
};
export const operationModules: Record<string, string> = {
  storage: "Накопители", cleanup: "Центр очистки", scripts: "Скрипты и архивы", settings: "Настройки",
};

export function isActive(status: OperationStatus) {
  return status === "queued" || status === "running" || status === "cancelling";
}

export function message(error: unknown) {
  if (typeof error === "object" && error !== null && "message" in error && typeof error.message === "string") {
    return error.message;
  }
  return String(error);
}

export function duration(op: Operation, now: number) {
  if (op.started_at === null) return "—";
  const seconds = Math.max(0, Math.floor(((op.finished_at ?? now) - op.started_at) / 1000));
  const minutes = Math.floor(seconds / 60);
  return minutes > 0 ? minutes + " мин " + (seconds % 60) + " с" : seconds + " с";
}

export function filterTime(value: string, end: boolean): number | undefined {
  if (!value) return undefined;
  const time = new Date(value + "T00:00:00");
  if (!Number.isFinite(time.getTime())) return undefined;
  if (end) time.setDate(time.getDate() + 1);
  return time.getTime() - Number(end);
}

