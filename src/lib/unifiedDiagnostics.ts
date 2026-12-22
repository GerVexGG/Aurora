import type { WorkspaceTab } from "./workspaceNavigation";
export type Mode = "quick" | "full" | "custom";
export const modes: Record<Mode, string> = { quick: "Быстрая", full: "Полная", custom: "Выборочная" };
export const statuses = {
  critical: "Критично", warning: "Внимание", healthy: "В норме", information: "Информация",
  unavailable: "Н/Д", inconclusive: "Недостаточно данных", not_tested: "Не проверено",
};
export type Status = keyof typeof statuses;
export const executions = {
  completed: "Завершена", partial: "Частично", unavailable: "Источник недоступен", timed_out: "Таймаут",
  failed: "Ошибка проверки", cancelled: "Отменена", not_run: "Не запускалась",
};
export type Execution = keyof typeof executions;
export interface Check {
  id: string; title: string; category: string; source: string; quick: boolean;
  timeout_secs: number; dependencies: string[]; permission: string; rule_version: number;
}
export interface Finding {
  key: string; status: Status; title: string; evidence: string; source: string; at: number;
  explanation: string; confidence: string; limits: string; action: string;
}
export interface SystemEvent { provider: string; id: number; level: number; first: string; last: string; count: number; meaning: string }
export interface ResultRow {
  id: string; route: WorkspaceTab; rule: number; elapsed_ms: number;
  data: { execution: Execution; findings: Finding[]; events: { groups: SystemEvent[]; unavailable_channels: number; capped_channels: number } | null };
}
export interface Scan { id: string; mode: Mode; started_at: number; elapsed_ms: number; cancelled: boolean; rules_version: number; checks: ResultRow[] }
export interface Summary {
  id: string; mode: Mode; at: number; elapsed_ms: number; total: number; attempted: number; incomplete: number;
  critical: number; warning: number; cancelled: boolean; differences: number | null;
}
export interface Listing { days: number; limit: number; items: Summary[] }
export interface Change { check: string; kind: "coverage" | "rules" | "changed" | "new" | "not_observed"; title: string; before: string | null; after: string | null }

export function planned(registry: Check[], mode: Mode, selected: string[], external: boolean) {
  const chosen = new Set(registry.filter(check => {
    if (mode === "quick") return check.quick;
    if (check.id === "external_network" && !external) return false;
    return mode === "full" || selected.includes(check.id);
  }).map(check => check.id));
  let size: number;
  do {
    size = chosen.size;
    for (const check of registry) if (chosen.has(check.id)) check.dependencies.forEach(id => chosen.add(id));
  } while (size < chosen.size);
  return registry.filter(check => chosen.has(check.id));
}

export function counters(scan: Scan) {
  const findings = scan.checks.flatMap(row => row.data.findings);
  return {
    critical: findings.filter(f => f.status === "critical").length,
    warning: findings.filter(f => f.status === "warning").length,
    incomplete: scan.checks.filter(row => row.data.execution !== "completed").length,
    attempted: scan.checks.filter(row => row.data.execution !== "not_run").length,
    completed: scan.checks.filter(row => row.data.execution === "completed").length,
  };
}
