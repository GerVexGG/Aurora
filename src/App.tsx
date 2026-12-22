import auroraMark from "../public/aurora.svg";
import { Component, Suspense, useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { motion, MotionConfig } from "framer-motion";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useNexusController } from "./hooks/useNexusController";
import { WorkspaceSession } from "./hooks/useWorkspaceState";
import { TitleBar } from "./components/TitleBar";
import { CoreOperationsProvider } from "./hooks/useCoreOperations";
import { OperationsIndicator } from "./components/modules/OperationsModule";
import { ModuleFinder } from "./components/shell/ModuleFinder";
import { Sidebar } from "./components/shell/Sidebar";
import { groupFor, pages, type Tab } from "./components/shell/navigation";
import { useAppearance } from "./hooks/useAppearance";
import { getMotion } from "./lib/auroraAppearance";
import { ToolDestinationContext, ToolNavigation } from "./hooks/useToolDestination";
import { tools, type Destination, type Tool } from "./lib/toolDirectory";
import { OperationToasts } from "./components/shell/OperationToasts";
import { ToolGuide } from "./components/shell/ToolGuide";
import { Feedback } from "./components/ui/Feedback";
import "./AuroraShell.css";
import "./AuroraTheme.css";

class PageBoundary extends Component<{ children: ReactNode; returnToDashboard?: () => void }, { failed: boolean }> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  render() {
    if (this.state.failed) {
      const back = this.props.returnToDashboard;
      return <Feedback kind="error" title="Раздел недоступен"
        detail="Не удалось загрузить раздел. Если ошибка повторится, перезапустите приложение."
        action={back ? { label: "К обзору", run: back } : undefined} />;
    }
    return <Suspense fallback={<Feedback kind="skeleton" title="Загрузка раздела…"/>}>{this.props.children}</Suspense>;
  }
}

export default function App() {
  const c = useNexusController();
  const { activeTab } = c;
  const appearance=useAppearance();
  const motionMode=getMotion();
  const [splash,setSplash]=useState(()=>appearance.startup&&motionMode==="full");
  const [guide,setGuide]=useState<{tool?:Tool}>();
  const [target,setTarget]=useState<{destination:Destination;tool?:Tool}>();
  const navigate=(destination:Destination,tool?:Tool)=>{
    if(destination.tab==="processes"&&destination.pane)c.setProcessPane(destination.pane);
    setTarget({destination:{...destination},tool});
    c.setActiveTab(destination.tab);
  };
  useEffect(()=>{if(target&&target.destination.tab!==activeTab)setTarget(undefined);},[activeTab,target]);
  const main = useRef<HTMLElement>(null);
  const positions = useRef<Partial<Record<Tab, number>>>({});
  const [session] = useState(() => new Map<string, unknown>());
  const [visitedScripts, setVisitedScripts] = useState(false);
  const [finderOpen, setFinderOpen] = useState(false);
  const openFinder = useCallback(() => setFinderOpen(true), []);

  useEffect(() => {
    void invoke("main_window_ready").catch(console.error);
    const timer=window.setTimeout(()=>setSplash(false),1160);
    return ()=>window.clearTimeout(timer);
  }, []);

  useEffect(() => {
    function handleShortcut(event: KeyboardEvent) {
      if (!event.ctrlKey || event.altKey || event.code !== "KeyK" || document.querySelector("dialog[open]")) return;
      event.preventDefault();
      openFinder();
    }
    window.addEventListener("keydown", handleShortcut);
    return () => window.removeEventListener("keydown", handleShortcut);
  }, [openFinder]);

  useLayoutEffect(() => {
    if (main.current) main.current.scrollTop = positions.current[activeTab] ?? 0;
    if (activeTab === "scripts") setVisitedScripts(true);
  }, [activeTab]);

  const ActivePage = pages[activeTab].component;
  const ScriptsPage = pages.scripts.component;
  return (
    <CoreOperationsProvider>
    <MotionConfig reducedMotion={motionMode==="full"?"never":"always"} transition={motionMode==="disabled"?{duration:0}:undefined}>
      <WorkspaceSession.Provider value={session}>
        <ToolNavigation.Provider value={navigate}>
        <ToolDestinationContext.Provider value={target?.destination??null}>
        <div className="nexus-shell av-shell" data-visible={c.windowVisible} data-view={activeTab}
          onPointerDown={()=>{if(splash)setSplash(false);}} onKeyDown={()=>{if(splash)setSplash(false);}}>
          <Sidebar
            activeTab={activeTab} setActiveTab={c.setActiveTab} handleWindowClose={c.handleWindowClose}
            thermalWarnings={c.thermalWarnings} suspendedPids={c.suspendedPids} brokenStartupCount={c.brokenStartupCount}
            isScanning={c.isScanning} isScanningCleanup={c.isScanningCleanup} isCleaning={c.isCleaning}
            timerState={c.timerState} remainingSeconds={c.remainingSeconds}
          />
          <div className="av-workspace">
            <TitleBar group={groupFor(activeTab)} label={pages[activeTab].label}
              isElevatedAdmin={c.isElevatedAdmin} adminError={c.adminError}
              onRestartAsAdmin={c.handleRestartAsAdmin} onToggleMaximize={c.handleWindowToggleMaximize}
              onMinimize={c.handleWindowMinimize} onFindModule={openFinder} onHelp={()=>{
                const id=main.current?.querySelector<HTMLElement>("[data-tool-id]")?.dataset.toolId;
                setGuide({tool:(id?tools.find(tool=>tool.id===id):undefined)??(target?.destination.tab===activeTab?target?.tool:undefined)});
              }}
              operationsIndicator={<OperationsIndicator open={() => c.setActiveTab("operations")}/>}
              canGoBack={c.canGoBack} canGoForward={c.canGoForward} onNavigate={c.go}
              onHideToTray={() => {
                void invoke("hide_to_tray").catch(() => getCurrentWindow().hide()).catch(console.error);
              }}
            />
            <main ref={main} aria-label={pages[activeTab].label} className="nexus-main av-main"
              onScroll={(event) => { positions.current[activeTab] = event.currentTarget.scrollTop; }}>
              {activeTab !== "scripts" && <div key={activeTab} className="nexus-view av-page">
                <PageBoundary returnToDashboard={activeTab === "dashboard" ? undefined : () => c.setActiveTab("dashboard")}>
                  <ActivePage c={c} />
                </PageBoundary>
              </div>}
              {(visitedScripts || activeTab === "scripts") && <div key="scripts" hidden={activeTab !== "scripts"} className="nexus-view av-page">
                <PageBoundary returnToDashboard={() => c.setActiveTab("dashboard")}>
                  <ScriptsPage c={c} />
                </PageBoundary>
              </div>}
            </main>
          </div>
          {splash&&appearance.startup&&motionMode==="full"&&<motion.div className="av-startup" aria-hidden="true"
            initial={{opacity:1}} animate={{opacity:0}} transition={{delay:.56,duration:.48}} onAnimationComplete={()=>setSplash(false)}>
            <img src={auroraMark} alt=""/>
          </motion.div>}
          {finderOpen && <ModuleFinder activate={navigate} dismiss={() => setFinderOpen(false)} />}
          {guide && <ToolGuide tab={activeTab} preferred={guide.tool} dismiss={()=>setGuide(undefined)} navigate={tool=>navigate(tool.destination,tool)} />}
          <OperationToasts/>
        </div>
        </ToolDestinationContext.Provider>
        </ToolNavigation.Provider>
      </WorkspaceSession.Provider>
    </MotionConfig>
    </CoreOperationsProvider>
  );
}
