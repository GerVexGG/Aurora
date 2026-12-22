export type Preset = "0" | "100" | "500" | "1024" | "5120" | "range";
const MIB = 1024 * 1024;

export function sizeBounds(preset: Preset, minText: string, maxText: string): { min: number | null; max: number | null } | undefined {
  if (preset !== "range") return { min: preset === "0" ? null : Number(preset) * MIB + 1, max: null };
  const toBytes = (value: string) => value.trim() === "" ? null : Math.round(Number(value) * MIB);
  const min = toBytes(minText), max = toBytes(maxText);
  if ([min, max].some(value => value !== null && (!Number.isSafeInteger(value) || value < 0)) ||
      (min != null && max != null && min > max)) return undefined;
  return { min, max };
}

export async function settleStoragePage<T>(
  request: Promise<T>,
  signal: AbortSignal,
): Promise<{ data: T } | { error: unknown } | undefined> {
  try {
    const data = await request;
    if (!signal.aborted) return { data };
  } catch (error) {
    if (!signal.aborted) return { error };
  }
}
