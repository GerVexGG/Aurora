import { useState, useMemo, useCallback, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { StartupItem } from "../lib/studio";
import { message } from "../lib/auroraCore";

export type StartupFilterType = "all" | "on" | "off";

type ToggleResult = {
  status: "applied" | "unchanged" | "partial" | "failed" | "unconfirmed";
  item: StartupItem | null;
  detail: string | null;
};

export function useStartupManager() {
  const [startupItems, setStartupItems] = useState<StartupItem[]>([]);
  const [startupSearch, setStartupSearch] = useState<string>("");
  const [startupFilter, setStartupFilter] = useState<StartupFilterType>("all");
  const [startupLoading, setStartupLoading] = useState<boolean>(false);
  const [startupPendingId, setStartupPendingId] = useState<string | null>(null);
  const [startupError, setStartupError] = useState<string | null>(null);
  const [startupNotice, setStartupNotice] = useState<string | null>(null);
  const [startupRevision, setStartupRevision] = useState(0);
  const busy = useRef(false);

  const fetchStartupItems = useCallback(async () => {
    if (busy.current) return;
    busy.current = true;
    setStartupLoading(true);
    setStartupError(null);
    setStartupNotice(null);
    try {
      const items = await invoke<StartupItem[]>("get_startup_items");
      setStartupItems(items);
      setStartupRevision(revision => revision + 1);
    } catch (err) {
      console.error("Ошибка чтения автозагрузки:", err);
      setStartupError(String(err));
    } finally {
      busy.current = false;
      setStartupLoading(false);
    }
  }, []);

  const handleToggleStartupItem = useCallback(async (item: StartupItem) => {
    if (
      busy.current ||
      item.phantom ||
      (!item.id.startsWith("reg|") &&
        !item.id.startsWith("dir|") &&
        !item.id.startsWith("folder|") &&
        !item.id.startsWith("msix|"))
    ) {
      return;
    }
    busy.current = true;
    setStartupPendingId(item.id);
    const nextEnabled = !item.enabled;
    setStartupError(null);
    setStartupNotice(null);

    try {
      const reply = await invoke<ToggleResult>("toggle_startup_item", { id: item.id, enable: nextEnabled });
      setStartupItems(previous => previous.map(entry => entry.id === item.id ? reply.item ?? entry : entry));
      if (reply.status === "unchanged") setStartupNotice(reply.detail);
      if (reply.status !== "applied" && reply.status !== "unchanged") {
        const status = {
          partial: "Изменение выполнено частично. Список показывает последнее подтверждённое состояние.",
          failed: "Изменение не подтверждено. Состояние записи перечитано.",
          unconfirmed: "Новое состояние не удалось подтвердить. Обновите список.",
        }[reply.status];
        setStartupError([status, reply.detail].filter(Boolean).join(" "));
      }
    } catch (error) {
      setStartupError(message(error));
      // A rejected command can mean the displayed identity is stale.
      try {
        setStartupItems(await invoke<StartupItem[]>("get_startup_items"));
        setStartupRevision(revision => revision + 1);
      } catch (refreshError) {
        setStartupError(message(error) + " Обновить список не удалось. " + message(refreshError));
      }
    } finally {
      busy.current = false;
      setStartupPendingId(null);
    }
  }, []);

  const handleDeleteStartupItem = useCallback(async (item: StartupItem) => {
    if (busy.current) return;
    busy.current = true;
    setStartupPendingId(item.id);
    setStartupError(null);
    setStartupNotice(null);
    try {
      await invoke("remove_startup_entry", {
        entryId: item.id,
        source: item.location,
      });
      setStartupItems((prev) => prev.filter((entry) => entry.id !== item.id));
    } catch (err) {
      console.error("Ошибка удаления записи автозагрузки:", err);
      setStartupError(String(err));
    } finally {
      busy.current = false;
      setStartupPendingId(null);
    }
  }, []);

  const handleOpenItemLocation = useCallback(async (item: StartupItem) => {
    setStartupError(null);
    try {
      await invoke("open_item_location", {
        path: item.clean_path || item.command,
      });
    } catch (err) {
      console.error("Ошибка открытия папки:", err);
      setStartupError(String(err));
    }
  }, []);

  const totalStartupCount = useMemo(() => startupItems.length, [startupItems]);
  const activeStartupCount = useMemo(
    () => startupItems.filter((i) => i.enabled && !i.phantom).length,
    [startupItems]
  );
  const brokenStartupCount = useMemo(
    () => startupItems.filter((i) => !i.file_exists).length,
    [startupItems]
  );

  // Мемоизация фильтрации автозагрузки по [startupItems, startupSearch, startupFilter]
  const filteredStartupItems = useMemo<StartupItem[]>(() => {
    const q = startupSearch.trim().toLowerCase();
    return startupItems.filter((item) => {
      if (startupFilter === "on" && (!item.enabled || item.phantom)) {
        return false;
      }
      if (startupFilter === "off" && (item.enabled || item.phantom)) {
        return false;
      }
      if (!q) return true;
      return (
        item.name.toLowerCase().includes(q) ||
        item.clean_path.toLowerCase().includes(q) ||
        item.command.toLowerCase().includes(q) ||
        item.location.toLowerCase().includes(q)
      );
    });
  }, [startupItems, startupSearch, startupFilter]);

  return {
    // Основные состояния и методы по спецификации useStartupManager
    startupItems,
    setStartupItems,
    startupSearch,
    setStartupSearch,
    startupFilter,
    setStartupFilter,
    startupLoading,
    startupRevision,
    startupPendingId,
    setStartupLoading,
    startupError,
    startupNotice,
    setStartupError,
    fetchStartupItems,
    handleToggleStartupItem,
    handleDeleteStartupItem,
    handleOpenItemLocation,

    // Совместимые поля и алиасы для useNexusController / StartupModule
    handleToggleStartup: handleToggleStartupItem,
    handleRemoveStartup: handleDeleteStartupItem,
    totalStartupCount,
    activeStartupCount,
    brokenStartupCount,
    filteredStartupItems,
  };
}
