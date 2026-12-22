export type SensorState = "normal" | "warning" | "unavailable" | "stale";

export type CpuPackageUnavailable =
  | "pawnio_not_installed"
  | "pawnio_access_denied"
  | "pawnio_blocked"
  | "pawnio_device_unavailable"
  | "sensor_no_reading"
  | "unknown";

interface SensorCheck {
  name: string;
  value: number | null | undefined;
  limit: number;
  direction: "minimum" | "maximum";
  unit: string;
  stale: boolean;
  reason?: string;
}

export function cpuPackageUnavailableReason({
  sample, online, driverBlocked, reason,
}: {
  sample: boolean;
  online: boolean;
  driverBlocked: boolean;
  reason?: CpuPackageUnavailable | null;
}) {
  if (driverBlocked) return "Windows заблокировала драйвер датчиков";
  if (!sample) return "Ожидание аппаратной телеметрии";
  if (!online) return "Служба датчиков недоступна";
  switch (reason) {
    case "pawnio_not_installed": return "Драйвер PawnIO не установлен.";
    case "pawnio_access_denied": return "Windows отказала текущему процессу в доступе к PawnIO.";
    case "pawnio_blocked": return "Windows заблокировала загрузку драйвера PawnIO.";
    case "pawnio_device_unavailable": return "Устройство PawnIO недоступно.";
    default: return "Датчик пакета не вернул достоверное показание.";
  }
}

export function summarizeSensors(checks: readonly SensorCheck[]) {
  const counts: Record<SensorState, number> = { normal: 0, warning: 0, unavailable: 0, stale: 0 };
  const readings = checks.map(check => {
    const { value, limit, direction, stale } = check;
    let state: SensorState;
    if (value == null || !Number.isFinite(value) || !Number.isFinite(limit)) state = "unavailable";
    else if (stale) state = "stale";
    else state = (direction === "minimum" ? value < limit : value >= limit) ? "warning" : "normal";
    counts[state]++;
    return { ...check, state };
  });
  return { counts, readings, evaluated: counts.normal + counts.warning };
}
