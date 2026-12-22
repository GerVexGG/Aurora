import test from "node:test";
import assert from "node:assert/strict";
import { duration, filterTime, isActive, message, type Operation } from "../src/lib/auroraCore.ts";

test("operation UI separates queued, cancelled, and terminal outcomes", () => {
  assert.equal(isActive("queued"), true);
  assert.equal(isActive("cancelling"), true);
  assert.equal(isActive("cancelled"), false);
  assert.equal(isActive("completed_with_warnings"), false);
  const operation = { started_at: 1000, finished_at: 5000 } as Operation;
  assert.equal(duration(operation, 100_000), "4 с");
  assert.equal(duration({ ...operation, started_at: null }, 100), "—");
});

test("history date boundaries cover a full local day and present structured errors", () => {
  const start = new Date(2026, 10, 27).getTime();
  const end = new Date(2026, 10, 28).getTime() - 1;
  assert.equal(filterTime("2026-11-27", false), start);
  assert.equal(filterTime("2026-11-27", true), end);
  assert.equal(filterTime("", true), undefined);
  assert.equal(message({ code: "invalid_input", message: "Неверный ID" }), "Неверный ID");
});

