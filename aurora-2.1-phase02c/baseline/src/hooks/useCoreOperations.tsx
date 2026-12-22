import { createContext, useContext, useEffect, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { message, type Operation } from "../lib/auroraCore";

const CoreOperations = createContext<{ items: Operation[]; error: string }>({ items: [], error: "" });

export function CoreOperationsProvider({ children }: { children: ReactNode }) {
  const [data, setData] = useState<{ items: Operation[]; error: string }>({ items: [], error: "" });
  useEffect(() => {
    let active = true;
    let pending = false;
    let refreshAgain = false;
    async function refresh() {
      if (!active) return;
      if (pending) { refreshAgain = true; return; }
      pending = true;
      try {
        const items = await invoke<Operation[]>("core_operations");
        if (active) setData({ items, error: "" });
      } catch (error) {
        if (active) setData(previous => ({ ...previous, error: message(error) }));
      } finally {
        pending = false;
        if (refreshAgain) { refreshAgain = false; void refresh(); }
      }
    }
    const subscription = listen("aurora-core:changed", () => { void refresh(); });
    void subscription.then(refresh).catch(error => {
      if (active) setData(previous => ({ ...previous, error: message(error) }));
    });
    return () => {
      active = false;
      void subscription.then(stop => stop()).catch(() => {});
    };
  }, []);
  return <CoreOperations.Provider value={data}>{children}</CoreOperations.Provider>;
}

export function useCoreOperations() {
  return useContext(CoreOperations);
}

