const REVIEW_REQUIRED = new Set(["recycle_bin", "shader_cache", "crash_dumps", "system_crash_dumps", "windows_update"]);

type CategorySelection = {
  id: string;
  size_bytes: number;
  files_count: number;
  requires_admin: boolean;
  mode?: "delete" | "preview" | "windows";
  eligible_count?: number;
};

export function requiresCleanupReview(id: string): boolean {
  return REVIEW_REQUIRED.has(id) || ["user_temp","system_temp","installer_logs","aurora_reports"].includes(id);
}

export function canSelectCleanup(category: CategorySelection, isElevated: boolean): boolean {
  return (category.mode === undefined || category.mode === "delete") &&
    (category.eligible_count === undefined ? (category.size_bytes > 0 || category.files_count > 0) : category.eligible_count > 0) &&
    (!category.requires_admin || isElevated);
}

export function recommendedCleanupIds(categories: CategorySelection[], isElevated: boolean): string[] {
  return categories
    .filter((category) => canSelectCleanup(category, isElevated) && !requiresCleanupReview(category.id))
    .map((category) => category.id);
}
