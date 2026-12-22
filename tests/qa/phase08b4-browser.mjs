import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { readFile, mkdtemp, rm } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { basename, dirname, extname, join, resolve, sep } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { runStartupQa } from "./startup-rc2.mjs";

const root = resolve(process.argv[2]);
const browser = process.argv[3];
const manifest = JSON.parse(await readFile(join(root, ".vite", "manifest.json"), "utf8"));
const failedChunk = "/" + manifest["src/components/modules/NetworkModule.tsx"].file;
let failNetworkChunk = false;
const requests = [];
const server = createServer(async (req, res) => {
  const path = new URL(req.url, "http://127.0.0.1").pathname;
  requests.push(path);
  try {
    if (failNetworkChunk && path === failedChunk) {
      res.writeHead(503).end();
      return;
    }
    const file = resolve(root, "." + (path === "/" ? "/index.html" : path));
    if (!file.startsWith(root + sep)) throw Error("Invalid path");
    const types = { ".js": "text/javascript", ".html": "text/html", ".css": "text/css", ".svg": "image/svg+xml" };
    res.writeHead(200, { "Content-Type": types[extname(file)] || "application/octet-stream", "Cache-Control": "no-store" });
    res.end(await readFile(file));
  } catch {
    if (!res.headersSent) res.writeHead(404);
    res.end();
  }
});
await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
const origin = "http://127.0.0.1:" + server.address().port;
const profile = await mkdtemp(join(tmpdir(), "nexus-08b4-headless-"));
const child = spawn(browser, [
  "--headless", "--remote-debugging-port=0", "--no-first-run", "--no-default-browser-check",
  "--disable-background-networking", "--disable-sync", "--disable-component-update",
  "--user-data-dir=" + profile, "--window-size=1200,800", "about:blank",
], { stdio: "ignore", windowsHide: true });
const childExit = new Promise(resolve => child.once("exit", resolve));
const check = async (task, timeout = 8000) => {
  const deadline = performance.now() + timeout;
  while (performance.now() < deadline) {
    const result = await task();
    if (result) return result;
    await delay(30);
  }
  throw Error("Timed out: " + task.toString());
};
let ws;
try {
  const activePort = await check(async () => {
    try { return (await readFile(join(profile, "DevToolsActivePort"), "utf8")).split("\n")[0]; } catch { return ""; }
  });
  const tabs = await (await fetch("http://127.0.0.1:" + activePort + "/json")).json();
  ws = new WebSocket(tabs.find(tab => tab.type === "page").webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
  let count = 0;
  const pending = new Map();
  const faults = [];
  ws.onmessage = event => {
    const message = JSON.parse(event.data);
    if (message.method === "Log.entryAdded" && message.params.entry.level === "error") faults.push(message.params.entry.text);
    if (message.method === "Runtime.exceptionThrown") faults.push(message.params.exceptionDetails.exception?.description ?? message.params.exceptionDetails.text);
    if (!message.id) return;
    const waiter = pending.get(message.id);
    pending.delete(message.id);
    if (message.error) waiter.reject(message.error);
    else waiter.resolve(message.result);
  };
  const cdp = (method, params = {}) => new Promise((resolve, reject) => {
    pending.set(++count, { resolve, reject });
    ws.send(JSON.stringify({ method, params, id: count }));
  });
  const run = async expression => {
    const result = await cdp("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
    if (result.exceptionDetails) throw Error(result.exceptionDetails.exception?.description || expression);
    return result.result.value;
  };
  const wait = async expression => { try { return await check(() => run("Boolean(" + expression + ")")); } catch { throw Error(expression + " " + await run("JSON.stringify({url:location.href,body:document.body?.innerText.slice(-700),calls:window.qa?.calls})") + " " + JSON.stringify(faults)); } };
  const click = label => run("document.querySelector('nav button[aria-label=' + CSS.escape(" + JSON.stringify(label) + ") + ']').click()");
  await cdp("Page.enable");
  await cdp("Runtime.enable");
  await cdp("Log.enable");
  const mock = () => {
    if (location.protocol !== "http:" || location.hostname !== "127.0.0.1") return;
    localStorage.setItem("aurora.appearance.v1", JSON.stringify({ theme: "aurora", startup: false }));
    let next = 0;
    const handlers = new Map();
    const events = new Map();
    const calls = {};
    const historyRequest = [];
    const operation = {
      id: "fixture", module: "storage", kind: "storage_scan",
      title: "ПроверкаСверхдлинногоРусскогоНазванияОперацииБезПробеловДляГраницПанелиИРезультата",
      status: "completed", created_at: 1732000000000, finished_at: 1732000000001, started_at: null,
      progress: 100, stage: "Готово", can_cancel: false, result: null, error: null, warnings: [], rollback: "unavailable",
    };
    const page = (items = [operation]) => ({ items, total: items.length, retention_days: 30, auto_export: null, notice: null });
    const metrics = { cpu_usage: 0, ram_total_gb: 32, ram_used_gb: 6, ram_percentage: 18, disk_total_gb: 0, disk_free_gb: 0,
      disk_percentage: 0, swap_total_gb: 0, swap_used_gb: 0, net_rx_kbps: 0, net_tx_kbps: 0, net_ping_ms: null };
    const hw = { is_admin: false, sidecar_online: false, generation: 4, cpu: { name: "Тест", package_temp_c: null, core_temps: [] },
      gpus: [], motherboard_temps: [], system_fans: [], storage_temps: [] };
    const mock = {
      calls, historyRequest, page, workers: { started: 0, stopped: 0 }, metricsRequests: [],
      emit(event, payload) {
        for (const handler of events.get(event) ?? []) handlers.get(handler)?.({ event, id: handler, payload });
      },
    };
    mock.startupItems = [];
    mock.startupTraffic = [];
    const startupIcons = ["#147d93", "#6546b1", "#257c4a"].map(color => {
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = 32;
      const ctx = canvas.getContext("2d");
      ctx.fillStyle = color;
      ctx.beginPath();
      ctx.roundRect(2, 2, 28, 28, 7);
      ctx.fill();
      ctx.strokeStyle = "#ffffff";
      ctx.lineWidth = 2;
      ctx.strokeRect(8, 10, 16, 12);
      ctx.fillStyle = "#ffffff";
      ctx.fillRect(8, 12, 16, 2);
      return canvas.toDataURL("image/png").split(",")[1];
    });
    mock.startupDelay = null;
    mock.prepareStartup = count => {
      mock.startupItems = Array.from({ length: count }, (_, index) => ({
        id: "reg|HKCU_RUN|fixture-" + index, name: "Тестовое приложение " + String(index).padStart(4, "0"),
        command: "Пример " + index, clean_path: "C:/Пример/Тест " + index + ".exe",
        location: index % 2 ? "Папка Автозагрузка" : "HKCU (Реестр)",
        enabled: index % 2 === 0, file_exists: index !== 1, phantom: false,
      }));
      mock.startupTraffic = [];
    };
    window.qa = mock;
    const BrowserWorker = window.Worker;
    window.Worker = class extends BrowserWorker {
      constructor(...args) { super(...args); mock.workers.started++; }
      postMessage(...args) { if (!mock.deferWorker) super.postMessage(...args); }
      terminate() { mock.workers.stopped++; super.terminate(); }
    };
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: async value => { mock.clipboard = value; } },
    });
    window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
    window.__TAURI_INTERNALS__ = {
      metadata: { currentWindow: { label: location.search ? "tray_hud" : "main" }, currentWebview: { label: "main" } },
      transformCallback(handler) { handlers.set(++next, handler); return next; },
      unregisterCallback(id) { handlers.delete(id); },
      async invoke(cmd, args = {}) {
        calls[cmd] = (calls[cmd] ?? 0) + 1;
        if (cmd === "plugin:event|listen") {
          const existing = events.get(args.event) ?? new Set();
          existing.add(args.handler); events.set(args.event, existing);
          return args.handler;
        }
        if (cmd === "plugin:event|unlisten") { events.get(args.event)?.delete(args.eventId); return; }
        if (cmd === "plugin:window|is_visible") return !location.search;
        if (cmd === "plugin:window|is_minimized" || cmd === "plugin:window|is_maximized") return false;
        if (cmd === "core_history") return new Promise((resolve, reject) => historyRequest.push({ resolve, reject }));
        if (cmd === "get_settings") return { polling_rate_ms: 1000 };
        if (cmd === "get_startup_items") {
          const started = performance.now();
          const json = JSON.stringify(mock.startupItems);
          mock.startupTraffic.push({ method: cmd, bytes: new TextEncoder().encode(json).length,
            marshalMs: performance.now() - started });
          return JSON.parse(json);
        }
        if (cmd === "get_startup_visuals") {
          const response = Object.fromEntries(args.ids.map(id => [id, {
            icon: startupIcons[Number(id.split("-").at(-1)) % startupIcons.length],
            company: "Издатель тестового файла",
          }]));
          mock.startupTraffic.push({ method: cmd, size: args.ids.length,
            bytes: new TextEncoder().encode(JSON.stringify(response)).length });
          if (mock.deferStartup) {
            mock.deferStartup = false;
            return new Promise(resolve => { mock.startupDelay = () => resolve(Object.fromEntries(
              Object.entries(response).map(([id, visual]) => [id, {...visual, company:"Устаревший ответ"}])
            )); });
          }
          return response;
        }
        if (cmd === "toggle_startup_item") {
          const item = mock.startupItems.find(item => item.id === args.id);
          if (!item) throw Error("Missing test item");
          item.enabled = args.enable;
          return { status:"applied", item: { ...item }, detail:null };
        }
        if (cmd === "get_system_metrics") {
          if (mock.deferMetrics) return new Promise(resolve => {
            mock.metricsRequests.push(cpu_usage => resolve({ ...metrics, cpu_usage }));
          });
          return metrics;
        }
        if (cmd === "get_hardware_telemetry") return hw;
        if (cmd === "get_hwmon_status") return { status: "offline", restart_count: 0, generation: 4 };
        if (cmd === "unified_registry" || /^(core_operations|get_process_list|get_processes|get_startup_items|get_available_drives|list_scripts)$/.test(cmd)) return [];
        if (/^(get_network_snapshot|network_snapshot)$/.test(cmd)) return { adapters: [], connections: [] };
        return null;
      },
    };
  };
  await cdp("Page.addScriptToEvaluateOnNewDocument", { source: "(" + mock + ")()" });
  await cdp("Emulation.setDeviceMetricsOverride", { width: 900, height: 620, deviceScaleFactor: 1, mobile: false });
  const firstNavigation = await cdp("Page.navigate", { url: origin });
  assert.equal(firstNavigation?.errorText, undefined, JSON.stringify(firstNavigation));
  await wait("document.querySelector('[data-view=dashboard]') && document.querySelector('main').innerText.length > 80");
  assert(!requests.includes(failedChunk), "Network must not start in Dashboard");
  console.log("Chrome " + await run("navigator.userAgent"));
  console.log("Dashboard IPC before any module", await run("JSON.stringify(qa.calls)"));
  if (process.argv[4]) await runStartupQa({ cdp, run, wait, click, delay, logPath: process.argv[4] });

  await click("История операций");
  await wait("qa.historyRequest.length === 1");
  await run("qa.historyRequest[0].reject('Временный отказ тестового профиля')");
  await wait("document.querySelector('main').innerText.includes('Временный отказ тестового профиля')");
  await run("qa.emit('aurora-core:history')");
  await wait("qa.historyRequest.length === 2");
  await run("qa.historyRequest[1].resolve(qa.page())");
  await wait("document.querySelector('main').innerText.includes('ПроверкаСверхдлинного') && !document.querySelector('main').innerText.includes('Временный отказ')");
  await run("qa.emit('aurora-core:history')");
  await wait("qa.historyRequest.length === 3");
  await run("qa.emit('aurora-core:history')");
  await wait("qa.historyRequest.length === 4");
  await run("qa.historyRequest[3].resolve(qa.page()); qa.historyRequest[2].reject('Устаревшая ошибка')");
  await delay(120);
  assert(!await run("document.querySelector('main').innerText.includes('Устаревшая ошибка')"));

  const themes = ["aurora", "obsidian", "emerald", "amethyst", "crimson", "arctic"];
  const widths = [900, 960, 1200, 1460, 1920];
  for (const [index, width] of widths.entries()) {
    const height = width === 900 ? 620 : 800;
    for (const dpr of [1, 1.25, 1.5, 2]) {
      await cdp("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: dpr, mobile: false });
      await cdp("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
      for (const theme of themes) {
        await run("localStorage.setItem('aurora.appearance.v1'," + JSON.stringify(JSON.stringify({ theme, startup: false })) +
          "); window.dispatchEvent(new StorageEvent('storage',{key:'aurora.appearance.v1'}))");
        const result = await run("(()=>{const main=document.querySelector('main');const r=document.documentElement;const dialog=document.querySelector('dialog[open]');return [r.dataset.auroraTheme,r.dataset.auroraMotion,devicePixelRatio,r.scrollWidth,r.clientWidth,main.scrollWidth,main.clientWidth,!!dialog]})()");
        assert.equal(result[0], theme);
        assert.equal(result[1], "reduced");
        assert.equal(result[2], dpr);
        assert(result[3] <= result[4] + 1 && result[5] <= result[6] + 1, JSON.stringify({ width, theme, result }));
      }
    }
    if (index === 0) {
      await cdp("Input.dispatchKeyEvent", { type: "rawKeyDown", key: "k", code: "KeyK", modifiers: 2, windowsVirtualKeyCode: 75 });
      await cdp("Input.dispatchKeyEvent", { type: "keyUp", key: "k", code: "KeyK", modifiers: 2, windowsVirtualKeyCode: 75 });
      await wait("document.querySelector('[role=dialog]') || document.querySelector('dialog[open]')");
      await cdp("Input.dispatchKeyEvent", { type: "rawKeyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
      await cdp("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
      await wait("!document.querySelector('[role=dialog]') && !document.querySelector('dialog[open]')");
    }
  }
  console.log("History recovered and ignored stale error; 120 History layout checks and keyboard modal passed.");
  const timings = {};
  for (const [label, tab] of [
    ["Аппаратные датчики", "hardware"], ["Накопители", "storage"], ["Сетевой монитор", "network"],
    ["Процессы", "processes"], ["Приложения", "apps"], ["Службы", "services"],
    ["Диагностика системы", "diagnostics"], ["Инструменты", "toolbox"],
  ]) {
    timings[tab] = [];
    for (let i = 0; i < 4; i++) {
      const begin = performance.now();
      await click(label);
      await wait("document.querySelector('[data-view=" + tab + "] main')?.innerText.length > 80 && !document.querySelector('main').innerText.includes('Загрузка раздела…')");
      timings[tab].push(Math.round(performance.now() - begin));
      assert(await run("document.querySelector('main').scrollWidth <= document.querySelector('main').clientWidth + 1"));
      await click("Обзор системы");
      await wait("document.querySelector('[data-view=dashboard]')");
    }
  }
  console.log("Mock navigation ms", JSON.stringify(timings));
  console.log("Module IPC counts", await run("JSON.stringify(qa.calls)"));
  assert.equal(await run("qa.calls.probe_game_routes ?? 0"), 0);

  await click("Инструменты");
  await wait("document.querySelector('[data-view=toolbox] .tool-card-open')");
  const toolButton = name => "[...document.querySelectorAll('main button')].find(button=>button.innerText.trim().startsWith(" + JSON.stringify(name) + "))";
  await run(toolButton("Редактор JSON") + ".click()");
  await wait("document.querySelector('main textarea')");
  const setText = text => run("(()=>{const field=document.querySelector('main textarea');Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype,'value').set.call(field," +
    JSON.stringify(text) + ");field.dispatchEvent(new Event('input',{bubbles:true}));})()");
  await setText('{"поле":"🙂"}');
  await run(toolButton("Форматировать") + ".click()");
  await wait("document.querySelectorAll('main textarea')[1]?.value.includes('🙂')");
  await run(toolButton("Копировать") + ".click()");
  await wait("qa.clipboard?.includes('поле')");
  assert.equal(await run("qa.workers.started === qa.workers.stopped"), true);
  await run("qa.deferWorker=true");
  await setText('{"поле":[' + "0,".repeat(10000) + "1]}");
  await run(toolButton("Форматировать") + ".click()");
  await wait("qa.workers.started > qa.workers.stopped");
  await click("Обзор системы");
  await wait("qa.workers.started === qa.workers.stopped");
  console.log("Toolbox: Unicode JSON worker, mock clipboard and worker termination on navigation.");

  await cdp("Page.navigate", { url: origin + "/?view=tray" });
  await delay(500);
  await wait("document.body.innerText.includes('Локальные метрики')");
  await delay(2300);
  assert.equal(await run("qa.calls.get_system_metrics ?? 0"), 0);
  assert.equal(await run("qa.calls['plugin:window|is_visible'] ?? 0"), 1);
  await run("qa.deferMetrics=true");
  await run("qa.emit('aurora-tray-hud-visibility', true)");
  await wait("qa.metricsRequests.length === 1");
  await run("qa.emit('aurora-tray-hud-visibility', false)");
  await delay(2300);
  assert.equal(await run("qa.calls.get_system_metrics"), 1);
  await run("qa.emit('aurora-tray-hud-visibility', true)");
  assert.equal(await run("qa.calls.get_system_metrics"), 1);
  await run("qa.metricsRequests[0](93)");
  await wait("qa.metricsRequests.length === 2");
  assert(!await run("document.querySelector('dl').textContent.includes('93%')"));
  await run("qa.metricsRequests[1](11)");
  await wait("document.querySelector('dl').textContent.includes('11%')");
  console.log("Tray: zero hidden metrics, one initial window-state check, and no stale sample after reopening.");

  failNetworkChunk = true;
  await cdp("Network.enable");
  await cdp("Network.setCacheDisabled", { cacheDisabled: true });
  await cdp("Page.navigate", { url: origin });
  await wait("document.querySelector('[data-view=dashboard] nav')");
  await click("Сетевой монитор");
  await wait("document.querySelector('main').innerText.includes('Раздел недоступен')");
  await run("[...document.querySelectorAll('main button')].find(b=>b.textContent.includes('К обзору')).click()");
  await wait("document.querySelector('[data-view=dashboard]')");
  assert(faults.every(value => value.includes("503")), JSON.stringify(faults));
  console.log("Lazy import failure recovered to Dashboard.");
} finally {
  ws?.close();
  server.closeAllConnections();
  await new Promise(resolve => server.close(resolve));
  child.kill();
  await Promise.race([childExit, delay(2000)]);
  if (dirname(profile) === resolve(tmpdir()) && basename(profile).startsWith("nexus-08b4-headless-")) { await rm(profile, { recursive: true, force: true }).catch(() => {}); }
}
