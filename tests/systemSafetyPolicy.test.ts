import { strict as assert } from "node:assert";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const source = (path: string) => readFileSync(new URL("../" + path, import.meta.url), "utf8");

test("A08-IPC-001 keeps the tray allowlist separate from main system actions", () => {
  const matrix = source("src-tauri/permissions/window-roles.toml");
  const commands = (role: string) => {
    const block = matrix.split('identifier = "' + role + '"')[1]?.split("[[permission]]")[0];
    assert.ok(block);
    return [...block.split("commands.allow = [")[1].matchAll(/"([a-z_]+)"/g)].map(match => match[1]);
  };
  const main = JSON.parse(source("src-tauri/capabilities/default.json"));
  const tray = JSON.parse(source("src-tauri/capabilities/tray.json"));
  const config = JSON.parse(source("src-tauri/tauri.conf.json"));
  assert.deepEqual(config.app.security.capabilities, [main.identifier, tray.identifier]);
  assert.deepEqual(main.windows, ["main"]);
  assert.deepEqual(tray.windows, ["tray_hud"]);
  assert.equal(tray.remote, undefined);
  assert.deepEqual(tray.permissions, [
    "core:event:allow-listen", "core:event:allow-unlisten",
    "core:window:allow-is-visible", "tray-app",
  ]);
  const allowedTray = commands("tray-app");
  assert.deepEqual(allowedTray, ["app_exit", "get_system_metrics", "hide_tray_hud", "restore_from_tray"]);
  const registered = source("src-tauri/src/lib.rs").split("tauri::generate_handler![")[1].split("])")[0];
  const registeredNames = new Set([...registered.matchAll(/^\s*(?:\w+::)*(\w+),?\s*$/gm)].map(match => match[1]));
  const mainCommands = commands("main-app");
  const system = commands("main-system-actions");
  for (const name of [...mainCommands, ...system, ...allowedTray]) assert.ok(registeredNames.has(name), name);
  for (const name of ["run_user_script_details", "system_power_action", "cancel_power_timer", "execute_cleanup", "set_ethernet_tuned"]) {
    assert.ok(system.includes(name), name);
    assert.ok(!mainCommands.includes(name) && !allowedTray.includes(name), name);
  }
  assert.ok(![...mainCommands, ...system, ...allowedTray].includes("schedule_shutdown"));
});

test("Startup visuals use only inventoried main-window IDs and bounded batches", () => {
  const matrix = source("src-tauri/permissions/window-roles.toml");
  const tray = matrix.split('identifier = "tray-app"')[1].split("[[permission]]")[0];
  assert.match(matrix, /"get_startup_visuals"/);
  assert.doesNotMatch(tray, /get_startup_visuals/);
  const backend = source("src-tauri/src/startup.rs");
  assert.match(backend, /ids: Vec<String>/);
  assert.match(backend, /ids\.len\(\) > BATCH_SIZE/);
  assert.match(backend, /snapshot\.items\.get\(&id\)/);
});

test("A08-SYS-007 PowerShell launch paths defer execution policy to Windows", () => {
  for (const path of ["src-tauri/src/scripts.rs", "src-tauri/src/scripts_elevated.ps1", "src-tauri/src/scripts_windows.rs"]) {
    assert.doesNotMatch(source(path), /-ExecutionPolicy|Set-ExecutionPolicy/i);
  }
});

test("A08-NET-003 Drop retains text in memory and uses explicit recipient controls", () => {
  const server = source("src-tauri/src/drop_server.rs").split("#[cfg(test)]\nmod tests")[0];
  const module = source("src/components/modules/DropModule.tsx");
  assert.doesNotMatch(server, /messages\.txt|copy_to_clipboard|clipboard/);
  assert.match(module, /onClick=\{\(\) => void saveText\(item\.body\)\}/);
  assert.match(module, /onClick=\{\(\) => void copy\(item\.body, item\.id\)\}/);
});

test("A08-NET-009 Dashboard requires opt-in and the tray cannot request routes", () => {
  const dashboard = source("src/components/modules/DashboardModule.tsx");
  const tray = source("src/components/TrayHud.tsx");
  assert.match(dashboard, /externalEnabled, setExternalEnabled\] = useState\(false\)/);
  assert.match(dashboard, /if \(!externalEnabled \|\| !diagnosticsOpen/);
  assert.doesNotMatch(tray, /probe_game_routes/);
});
