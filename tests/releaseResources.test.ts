import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { expectedResources, validatePublished } from "../hwmon-sidecar/ensure-published.mjs";

test("Sidecar staging rejects missing or unexpected files before packaging", () => {
  const listed = expectedResources();
  assert(listed.includes("aurora-hwmon.exe") && listed.includes("hostfxr.dll"));
  const directory = mkdtempSync(join(tmpdir(), "aurora-sidecar-inventory-"));
  try {
    const expected = ["runtime.dll"];
    assert.throws(() => validatePublished(directory, expected), /Missing: runtime\.dll/);
    writeFileSync(join(directory, "runtime.dll"), "fixture");
    assert.doesNotThrow(() => validatePublished(directory, expected));
    writeFileSync(join(directory, "historical.zip"), "fixture");
    assert.throws(() => validatePublished(directory, expected), /Extra: historical\.zip/);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
