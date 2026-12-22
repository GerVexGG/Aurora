import { statSync } from "node:fs";
import { execSync } from "node:child_process";

const sourceFiles = ["Program.cs", "nexus-hwmon.csproj"];
const sourceTime = Math.max(...sourceFiles.map((name) =>
  statSync(new URL(name, import.meta.url)).mtimeMs
));
const runtimeFiles = [
  "aurora-hwmon.exe", "aurora-hwmon.dll", "aurora-hwmon.deps.json",
  "aurora-hwmon.runtimeconfig.json", "hostfxr.dll", "hostpolicy.dll",
  "coreclr.dll", "System.Private.CoreLib.dll", "LibreHardwareMonitorLib.dll",
];
const bundle = new URL("../src-tauri/hwmon/", import.meta.url);
const published = runtimeFiles.every((name) => statSync(new URL(name, bundle), {
  throwIfNoEntry: false,
})?.isFile());
const assemblyTime = statSync(new URL("aurora-hwmon.dll", bundle), {
  throwIfNoEntry: false,
})?.mtimeMs ?? 0;
if (!published || assemblyTime < sourceTime) {
  execSync("npm run build:sidecar", { stdio: "inherit" });
}
