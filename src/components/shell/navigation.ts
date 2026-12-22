import { lazy, type ComponentType } from "react";
import type { LucideIcon } from "lucide-react";
import { Activity, AppWindow, ScanLine, Settings2, Cpu, HardDrive, LayoutDashboard, History, ListChecks, Wrench, Network, Power, Rocket, Settings, Smartphone, Terminal, Trash2 } from "lucide-react";
import type { NexusController } from "../../hooks/useNexusController";
import { DashboardModule } from "../modules/DashboardModule";
import { StartupModule } from "../modules/StartupModule";
import { PowerModule } from "../modules/PowerModule";
import { DropModule } from "../modules/DropModule";
import { SettingsModule } from "../modules/SettingsModule";
import { OperationsModule } from "../modules/OperationsModule";
import { HistoryModule } from "../modules/HistoryModule";

const AppManager = lazy(() => import("../modules/AppManager").then(module => ({ default: module.AppManager })));
const ServicesManager = lazy(() => import("../modules/ServicesManager").then(module => ({ default: module.ServicesManager })));
const CleanupModule = lazy(() => import("../modules/CleanupModule").then(module => ({ default: module.CleanupModule })));
const SystemDiagnostics = lazy(() => import("../modules/SystemDiagnostics").then(module => ({ default: module.SystemDiagnostics })));
const ProcessModule = lazy(() => import("../modules/ProcessModule").then(module => ({ default: module.ProcessModule })));
const StorageModule = lazy(() => import("../modules/StorageModule").then(module => ({ default: module.StorageModule })));
const HardwareModule = lazy(() => import("../modules/HardwareModule").then(module => ({ default: module.HardwareModule })));
const NetworkModule = lazy(() => import("../modules/NetworkModule").then(module => ({ default: module.NetworkModule })));
const ScriptsModule = lazy(() => import("../modules/ScriptsModule").then(module => ({ default: module.ScriptsModule })));
const Toolbox = lazy(() => import("../toolbox/Toolbox").then(module => ({ default: module.Toolbox })));

export type Tab = NexusController["activeTab"];

export const pages: Record<Tab, { label: string; icon: LucideIcon; component: ComponentType<{ c: NexusController }> }> = {
  dashboard: { label: "Обзор системы", icon: LayoutDashboard, component: DashboardModule },
  hardware: { label: "Аппаратные датчики", icon: Activity, component: HardwareModule },
  diagnostics: { label: "Диагностика системы", icon: ScanLine, component: SystemDiagnostics },
  processes: { label: "Процессы", icon: Cpu, component: ProcessModule },
  network: { label: "Сетевой монитор", icon: Network, component: NetworkModule },
  apps: { label: "Приложения", icon: AppWindow, component: AppManager },
  services: { label: "Службы", icon: Settings2, component: ServicesManager },
  startup: { label: "Автозагрузка", icon: Rocket, component: StartupModule },
  storage: { label: "Накопители", icon: HardDrive, component: StorageModule },
  cleanup: { label: "Центр очистки", icon: Trash2, component: CleanupModule },
  power: { label: "Питание", icon: Power, component: PowerModule },
  drop: { label: "AURORA Drop", icon: Smartphone, component: DropModule },
  scripts: { label: "Скрипты", icon: Terminal, component: ScriptsModule },
  toolbox: { label: "Инструменты", icon: Wrench, component: Toolbox },
  operations: { label: "Центр операций", icon: ListChecks, component: OperationsModule },
  history: { label: "История операций", icon: History, component: HistoryModule },
  settings: { label: "Настройки", icon: Settings, component: SettingsModule },
};

export const groups = [
  { id:"overview", label:"Обзор", pages:["dashboard"] },
  { id:"system", label:"Система", pages:["diagnostics","hardware","processes","apps","services","startup","power"] },
  { id:"maintenance", label:"Накопители и обслуживание", pages:["storage","cleanup"] },
  { id:"network", label:"Сеть", pages:["network","drop"] },
  { id:"tools", label:"Рабочие инструменты", pages:["toolbox","scripts"] },
  { id:"manage", label:"Управление AURORA", pages:["operations","history","settings"] },
] as const;

export function groupFor(tab: Tab) {
  return groups.find((group) => group.pages.some((page) => page === tab))?.label ?? "Рабочая область";
}
