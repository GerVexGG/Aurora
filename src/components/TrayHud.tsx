import auroraMark from "../../public/aurora.svg";
import { useEffect, useState } from "react";
import { ArrowUpRight, Power, TriangleAlert } from "lucide-react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { Metrics } from "../lib/studio";
import "../AuroraShell.css";

export function TrayHud() {
  const [metrics, setMetrics] = useState<Metrics | null>(null);
  const [error, setError] = useState("");

  useEffect(() => {
    const hud = getCurrentWindow();
    let alive = true;
    let visible = false;
    let generation = 0;
    let timer: number | undefined;
    let acquiredFocus = false;
    let pending = false;

    async function pull(requestGeneration: number) {
      if (!alive || !visible || generation !== requestGeneration || pending) return;
      pending = true;
      try {
        const sample = await invoke<Metrics>("get_system_metrics");
        if (alive && visible && generation === requestGeneration) {
          setMetrics(sample);
          setError("");
        }
      } catch (err) {
        if (alive && visible && generation === requestGeneration) {
          setMetrics(null);
          setError(String(err));
        }
      } finally {
        pending = false;
        if (alive && visible) {
          if (generation === requestGeneration) {
            timer = window.setTimeout(() => void pull(requestGeneration), 2000);
          } else {
            void pull(generation);
          }
        }
      }
    }

    function visibility(shown: boolean) {
      if (!alive || visible === shown) return;
      visible = shown;
      const requestGeneration = ++generation;
      window.clearTimeout(timer);
      setMetrics(null);
      setError("");
      if (visible) void pull(requestGeneration);
    }

    const visibilityListener = hud.listen<boolean>("aurora-tray-hud-visibility", ({ payload }) => visibility(payload));
    const focusListener = hud.onFocusChanged(({ payload }) => {
      if (!alive) return;
      if (payload) {
        acquiredFocus = true;
        visibility(true);
      } else if (acquiredFocus) {
        acquiredFocus = false;
        visibility(false);
        void invoke("hide_tray_hud").catch(err => {
          if (alive) setError(String(err));
        });
      }
    });
    void visibilityListener.then(async () => {
      const initialGeneration = generation;
      const shown = await hud.isVisible();
      if (generation === initialGeneration) visibility(shown);
    }).catch(err => { if (alive) setError(String(err)); });
    return () => {
      alive = false;
      window.clearTimeout(timer);
      for (const listener of [visibilityListener, focusListener]) {
        void listener.then(stop => stop()).catch(console.error);
      }
    };
  }, []);

  async function openMain() {
    setError("");
    try {
      await invoke("restore_from_tray");
    } catch (err) {
      setError(String(err));
    }
  }

  const samples = [
    { label: "Внешняя задержка", value: "Н/Д" },
    { label: "Процессор", value: metrics?.cpu_usage != null && Number.isFinite(metrics.cpu_usage) ? metrics.cpu_usage.toFixed(0) + "%" : "—" },
    { label: "Память", value: metrics && metrics.ram_total_gb > 0 ? metrics.ram_percentage.toFixed(0) + "%" : "—" },
  ];

  return (
    <div className="nexus-shell av-tray flex h-screen w-screen flex-col justify-between p-2.5">
      <div className="flex items-center justify-between gap-2 text-xs">
        <strong className="av-tray-brand"><img src={auroraMark} width="22" height="22" alt=""/> AURORA</strong>
        <span className="text-[11px] text-[var(--nexus-muted)]">Локальные метрики</span>
      </div>
      <dl className="grid grid-cols-2 gap-x-3 gap-y-1.5 rounded-lg border border-[var(--nexus-line)] bg-[var(--nexus-surface)] px-2.5 py-1.5">
        {samples.map((sample) => <div key={sample.label} className="min-w-0">
          <dt className="truncate text-[11px] text-[var(--nexus-muted)]">{sample.label}</dt>
          <dd className="font-mono text-xs font-semibold tabular-nums">{sample.value}</dd>
        </div>)}
      </dl>
      {error && <div role="alert" title={error} className="flex items-center gap-1 text-[11px] text-rose-200"><TriangleAlert size={12} /><span className="truncate">{error}</span></div>}
      <div className="flex gap-1.5">
        <button type="button" onClick={() => void openMain()} className="nexus-button nexus-button--primary flex-1"><ArrowUpRight size={14} /> Открыть AURORA</button>
        <button type="button" onClick={() => void invoke("app_exit").catch((err) => setError(String(err)))} className="nexus-button nexus-button--danger" title="Завершить AURORA"><Power size={13} /> Выход</button>
      </div>
    </div>
  );
}
