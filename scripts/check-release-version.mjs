import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const read = path => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
const json = path => JSON.parse(read(path));
const app = json("package.json");
const npmLock = json("package-lock.json");
const cargoPackage = read("src-tauri/Cargo.toml").split(/\n\[/, 2)[0];
const cargoLock = read("src-tauri/Cargo.lock").split("[[package]]")
  .find(section => section.match(/^name = "aurora"\s*$/m));
const cargoVersion = text => text?.match(/^version = "([^"\r\n]+)"\s*$/m)?.[1];
const sidecar = read("hwmon-sidecar/nexus-hwmon.csproj").match(/<Version>([^<]+)<\/Version>/)?.[1];
const configured = {
  "package-lock.json": npmLock.version,
  "npm root package": npmLock.packages?.[""]?.version,
  "Cargo.toml": cargoVersion(cargoPackage),
  "Cargo.lock": cargoVersion(cargoLock),
  "tauri.conf.json": json("src-tauri/tauri.conf.json").version,
  "nexus-hwmon.csproj": sidecar,
};
assert.match(app.version, /^\d+\.\d+\.\d+$/, "Expected a three-part product version");
for (const [source, version] of Object.entries(configured)) {
  assert.equal(version, app.version, `${source} must match package.json`);
}
console.log(`AURORA ${app.version}: all product version fields agree.`);
