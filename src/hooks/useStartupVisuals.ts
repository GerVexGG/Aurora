import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { StartupItem } from "../lib/studio";

export type StartupVisual = { icon: string | null; company: string | null };
const EMPTY: StartupVisual = { icon: null, company: null };
const CACHE_LIMIT = 160;

export function useStartupVisuals(items: StartupItem[], revision: number) {
  const list = useRef<HTMLDivElement>(null);
  const [visible, setVisible] = useState<string[]>([]);
  const [cache, setCache] = useState(new Map<string, StartupVisual>());
  const [settled, setSettled] = useState(0);
  const pending = useRef(false);
  const epoch = useRef(0);
  const key = (item: StartupItem) => JSON.stringify([revision, item.id, item.command, item.clean_path]);

  useLayoutEffect(() => {
    epoch.current++;
    const container = list.current;
    if (!container) return;
    const observed = new Set<string>();
    let active = true;
    const observer = new IntersectionObserver(entries => {
      if (!active) return;
      for (const { target, isIntersecting } of entries) {
        const id = (target as HTMLElement).dataset.startupId;
        if (id !== undefined) {
          if (isIntersecting) observed.add(id);
          else observed.delete(id);
        }
      }
      setVisible([...observed].slice(0, 96));
    }, { rootMargin: "160px" });
    container.querySelectorAll("[data-startup-id]").forEach(row => observer.observe(row));
    return () => { active = false; observer.disconnect(); epoch.current++; };
  }, [items, revision]);

  useEffect(() => {
    if (pending.current) return;
    const inView = new Set(visible);
    const batch = items.filter(item => inView.has(item.id) && item.file_exists && !item.phantom && !cache.has(key(item))).slice(0, 24);
    if (!batch.length) return;
    const issued = epoch.current;
    pending.current = true;
    void invoke<Record<string, StartupVisual>>("get_startup_visuals", { ids: batch.map(item => item.id) })
      .catch(() => ({} as Record<string, StartupVisual>))
      .then(result => {
        if (epoch.current !== issued) return;
        setCache(previous => {
          const next = new Map(previous);
          for (const item of batch) {
            next.set(key(item), Object.prototype.hasOwnProperty.call(result, item.id) ? result[item.id] : EMPTY);
          }
          for (const cachedKey of next.keys()) {
            if (next.size <= CACHE_LIMIT) break;
            next.delete(cachedKey);
          }
          return next;
        });
      })
      .finally(() => {
        pending.current = false;
        setSettled(value => value + 1);
      });
  }, [items, revision, visible, cache, settled]);

  return { list, visualFor: (item: StartupItem) => cache.get(key(item)) ?? EMPTY };
}
