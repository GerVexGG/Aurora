import test from "node:test";
import assert from "node:assert/strict";
import { planned, counters, type Check, type Scan } from "../src/lib/unifiedDiagnostics.ts";

const check = (id: string, quick: boolean, dependencies: string[] = []): Check =>
  ({ id, title: id, category: "fixture", source: "fixture", quick, timeout_secs: 5, dependencies, permission: "test", rule_version: 1 });

test("preview excludes network access by default and includes dependencies when authorized", () => {
  const registry = [check("network", true), check("external_network", false, ["network"]), check("events", false)];
  assert.deepEqual(planned(registry, "quick", [], false).map(c => c.id), ["network"]);
  assert.deepEqual(planned(registry, "full", [], false).map(c => c.id), ["network", "events"]);
  assert.deepEqual(planned(registry, "custom", ["external_network"], false), []);
  assert.deepEqual(planned(registry, "custom", ["external_network"], true).map(c => c.id), ["network", "external_network"]);
});

test("an unavailable check does not increase the number of confirmed problems", () => {
  const scan: Scan = { id: "test", mode: "quick", started_at: 0, elapsed_ms: 0, rules_version: 1, cancelled: false,
    checks: [{ id: "cpu", route: "hardware", rule: 1, elapsed_ms: 0, data: { execution: "unavailable", findings: [], events: null } }] };
  assert.deepEqual(counters(scan), { critical: 0, warning: 0, incomplete: 1, attempted: 1, completed: 0 });
});

test("only attempted checks count as started and partial results do not count as complete", () => {
  const scan: Scan = { id: "fixture", mode: "custom", started_at: 1, elapsed_ms: 10, rules_version: 2, cancelled: true,
    checks: (["completed", "partial", "timed_out", "failed", "cancelled", "unavailable", "not_run"] as const).map(execution => ({
      id: execution, route: "hardware", rule: 1, elapsed_ms: 0, data: { execution, findings: [], events: null },
    })),
  };
  assert.deepEqual(counters(scan), { critical: 0, warning: 0, incomplete: 6, attempted: 6, completed: 1 });
});
