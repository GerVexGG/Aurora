import test from "node:test";
import assert from "node:assert/strict";
import { deviceStatus, diagnosticAreas, metricValue, type DiagnosticMetric } from "../src/lib/systemDiagnostics.ts";

const reading = (change: Partial<DiagnosticMetric>): DiagnosticMetric => ({
  label: "Fixture", value: "0", unit: "°C", source: "Fixture provider", status: "available",
  reason: null, measured_at: null, ...change,
});

test("diagnostics distinguishes a measured zero from denied and stale readings", () => {
  assert.equal(metricValue(reading({})), "0 °C");
  assert.equal(metricValue(reading({ status: "access_denied", value: null })), "Н/Д");
  assert.equal(metricValue(reading({ status: "stale", value: "48" })), "Н/Д");
  assert.equal(metricValue(reading({ value: "48", measured_at: 1000 }), 6000), "Н/Д");
  assert.equal(metricValue(reading({ value: "48", measured_at: 1000 }), 5999), "48 °C");
});

test("transfer rates stay distinct from MHz and unverified device states remain unknown", () => {
  assert.equal(metricValue(reading({ value: "6400", unit: "MT/s" })), "6400 MT/s");
  assert.equal(metricValue(reading({ value: "3200", unit: "MHz" })), "3200 MHz");
  assert.equal(metricValue(reading({ value: String(32 * 1024 ** 3), unit: "Б" })), "32 ГиБ");
  assert.match(deviceStatus(28), /драйвер не установлен/);
  assert.match(deviceStatus(null), /Н\/Д/);
  assert.equal(new Set(diagnosticAreas.map(([id]) => id)).size, 9);
});
