import { spawnSync } from "node:child_process";
import { existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, renameSync, rmdirSync, rmSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const tauri = join(root, "src-tauri");
const project = join(root, "hwmon-sidecar", "nexus-hwmon.csproj");
const configuration = join(tauri, "tauri.conf.json");
const bundle = join(tauri, "hwmon");

export function expectedResources() {
  const { resources } = JSON.parse(readFileSync(configuration, "utf8")).bundle;
  if (!Array.isArray(resources) || !resources.length || resources.some(path => !/^hwmon\/[A-Za-z0-9_.-]+\.(exe|dll|json)$/.test(path))) {
    throw new Error("Expected explicit Sidecar resource paths in Tauri configuration.");
  }
  const names = resources.map(path => path.slice("hwmon/".length));
  if (new Set(names.map(name => name.toLowerCase())).size !== names.length) {
    throw new Error("Duplicate Sidecar resource paths.");
  }
  return names;
}

export function validatePublished(directory, expected) {
  if (!lstatSync(directory).isDirectory()) throw new Error("Expected a real Sidecar directory: " + directory);
  const entries = readdirSync(directory, { withFileTypes: true });
  const names = new Set(entries.filter(entry => entry.isFile()).map(entry => entry.name));
  const allowed = new Set(expected);
  const missing = expected.filter(name => !names.has(name));
  const extra = entries.filter(entry => !entry.isFile() || !allowed.has(entry.name)).map(entry => entry.name);
  if (missing.length || extra.length) {
    throw new Error("Sidecar inventory mismatch. Missing: " + (missing.join(", ") || "none") +
      ". Extra: " + (extra.join(", ") || "none") + ".");
  }
}

function buildDotnet(directory, work) {
  const result = spawnSync("dotnet", ["publish", project, "--configuration", "Release",
    "--runtime", "win-x64", "--self-contained", "true", "--output", directory,
    "--artifacts-path", work, "-p:RestoreLockedMode=true"], { cwd: root, stdio: "inherit" });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error("Sidecar publication failed (" + (result.status ?? result.signal) + ").");
}

function replaceBundle(next, previous, expected) {
  if (!existsSync(bundle)) {
    renameSync(next, bundle);
    return;
  }
  validatePublished(bundle, expected);
  renameSync(bundle, previous);
  try {
    renameSync(next, bundle);
  } catch (error) {
    renameSync(previous, bundle);
    throw error;
  }
}

function publish(ifNeeded) {
  const expected = expectedResources();
  const lock = join(tauri, ".hwmon-publish-lock");
  mkdirSync(lock);
  try {
    if (ifNeeded && existsSync(bundle)) {
      validatePublished(bundle, expected);
      const inputs = [configuration, project, join(root, "global.json"),
        join(dirname(project), "Program.cs"), join(dirname(project), "packages.lock.json")];
      const newestInput = Math.max(...inputs.map(path => lstatSync(path).mtimeMs));
      if (lstatSync(join(bundle, "aurora-hwmon.dll")).mtimeMs >= newestInput) return;
    }
    const staging = mkdtempSync(join(tauri, ".hwmon-staging-"));
    const next = join(staging, "publish");
    const previous = join(staging, "previous");
    let replaced = false;
    try {
      buildDotnet(next, join(staging, "dotnet"));
      validatePublished(next, expected);
      replaceBundle(next, previous, expected);
      replaced = true;
      console.log("Prepared " + expected.length + " validated Sidecar resources.");
    } finally {
      if (replaced || !existsSync(previous)) {
        rmSync(staging, { recursive: true, force: true });
      } else {
        console.error("Previous Sidecar preserved at " + previous);
      }
    }
  } finally {
    rmdirSync(lock);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  publish(process.argv.includes("--if-needed"));
}
