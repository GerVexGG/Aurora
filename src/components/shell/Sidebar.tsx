import auroraMark from "../../../public/aurora.svg";
import { version as productVersion } from "../../../package.json";
import { memo, type ReactNode } from "react";
import { useAppearance } from "../../hooks/useAppearance";
import { saveAppearance } from "../../lib/auroraAppearance";
import { ChevronDown, Loader2, LogOut, PanelLeftClose } from "lucide-react";
import type { NexusController } from "../../hooks/useNexusController";
import { formatCountdown } from "../../lib/studio";
import { groups, pages, type Tab } from "./navigation";

function SidebarItem({ tab, current, activate, badge }: { tab: Tab; current: Tab; activate: (tab: Tab) => void; badge?: ReactNode }) {
  const { label, icon: Icon } = pages[tab];
  return (
    <button type="button" aria-label={label} title={label} onClick={() => activate(tab)} aria-current={current === tab ? "page" : undefined} className="av-nav-item">
      <Icon size={17} strokeWidth={1.65} aria-hidden="true" />
      <span className="av-nav-label min-w-0 flex-1 truncate text-left">{tab === "hardware" ? "Датчики" : label}</span>
      {badge}
    </button>
  );
}

type SidebarProps = Pick<NexusController, "activeTab" | "setActiveTab" | "handleWindowClose" |
  "thermalWarnings" | "suspendedPids" | "brokenStartupCount" | "isScanning" |
  "isScanningCleanup" | "isCleaning" | "timerState" | "remainingSeconds">;

export const Sidebar = memo(function Sidebar(c: SidebarProps) {
  const appearance = useAppearance();
  const warnings = c.thermalWarnings.length;
  const badges: Partial<Record<Tab, ReactNode>> = {
    hardware: warnings > 0 && <span className="nexus-nav-count nexus-nav-count--warning" title={c.thermalWarnings.join(" · ")} aria-label={"Температурных предупреждений: " + warnings}>{warnings}</span>,
    processes: c.suspendedPids.length > 0 && <span className="nexus-nav-count" title="Приостановленные процессы">{c.suspendedPids.length}</span>,
    startup: c.brokenStartupCount > 0 && <span className="nexus-nav-count nexus-nav-count--warning" title="Проблемные записи автозагрузки">{c.brokenStartupCount}</span>,
    storage: c.isScanning && <Loader2 size={13} className="shrink-0 animate-spin" aria-label="Сканирование" />,
    cleanup: (c.isScanningCleanup || c.isCleaning) && <Loader2 size={13} className="shrink-0 animate-spin" aria-label="Обработка" />,
    power: c.timerState && c.remainingSeconds > 0 && <span className="nexus-nav-count" title="Активный таймер">{formatCountdown(c.remainingSeconds)}</span>,
  };
  return (
    <aside className="av-rail">
      <div className="av-rail-head">
        <div data-tauri-drag-region className="av-brand">
          <img src={auroraMark} alt="" />
          <div><strong>AURORA</strong><small>System Suite <i/> {productVersion}</small></div>
        </div>
        <button type="button" className="av-rail-toggle" aria-label="Переключить ширину панели" title="Переключить ширину панели"
          onClick={event => {
            const shell=event.currentTarget.closest(".av-shell");
            if(!shell)return;
            const compact=getComputedStyle(shell).getPropertyValue("--av-compact").trim()==="1";
            saveAppearance({sidebar:compact?"expanded":"collapsed"});
          }}><PanelLeftClose size={17}/></button>
      </div>
      <nav aria-label="Разделы AURORA" className="av-nav">
        {groups.map(group => {
          const closed=appearance.closedGroups.includes(group.id);
          return <div key={group.id} className="av-nav-group">
            <button type="button" className="av-group-name" aria-expanded={!closed} aria-controls={"nav-"+group.id}
              onClick={()=>saveAppearance({closedGroups:closed?appearance.closedGroups.filter(id=>id!==group.id):[...appearance.closedGroups,group.id]})}>
              <ChevronDown size={11} aria-hidden="true"/>{group.label}
            </button>
            <div id={"nav-"+group.id} className="av-group-items" data-closed={closed}>
              {group.pages.map(tab=><SidebarItem key={tab} tab={tab} current={c.activeTab} activate={c.setActiveTab} badge={badges[tab]}/>)}
            </div>
          </div>;
        })}
      </nav>
      <div className="av-rail-footer">
        <button type="button" aria-label="Выход" title="Выход" onClick={() => void c.handleWindowClose()} className="av-nav-item av-nav-exit">
          <LogOut size={15} aria-hidden="true" /><span className="av-nav-label">Выход</span>
        </button>
      </div>
    </aside>
  );
});
