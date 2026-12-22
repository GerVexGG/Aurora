import test from "node:test";
import assert from "node:assert/strict";
import { settleStoragePage, sizeBounds } from "../src/lib/storageInsights.ts";

test("Largest Files presets exclude the exact threshold", () => {
  assert.deepEqual(sizeBounds("100", "", ""), { min: 100 * 1024 ** 2 + 1, max: null });
  assert.deepEqual(sizeBounds("1024", "", ""), { min: 1024 ** 3 + 1, max: null });
  assert.deepEqual(sizeBounds("5120", "", ""), { min: 5 * 1024 ** 3 + 1, max: null });
});

test("Largest Files supports open-ended and fractional ranges, and rejects invalid ranges", () => {
  assert.deepEqual(sizeBounds("range", "", "0.25"), { min: null, max: 256 * 1024 });
  assert.deepEqual(sizeBounds("range", "0", ""), { min: 0, max: null });
  for (const [min, max] of [["2", "1"], ["-1", "5"], ["Infinity", ""], ["abc", "1"]]) {
    assert.equal(sizeBounds("range", min, max), undefined);
  }
});

test("a page from a superseded scan or filter cannot replace the latest IPC response", async () => {
  const old = new AbortController();
  let completeOld!: (value: string) => void;
  const oldReply = settleStoragePage(new Promise<string>(resolve => { completeOld = resolve; }), old.signal);
  old.abort();
  const current = new AbortController();
  assert.deepEqual(await settleStoragePage(Promise.resolve("current page"), current.signal), { data: "current page" });
  completeOld("stale page");
  assert.equal(await oldReply, undefined);
  assert.equal(await settleStoragePage(Promise.reject(new Error("stale error")), old.signal), undefined);
});
