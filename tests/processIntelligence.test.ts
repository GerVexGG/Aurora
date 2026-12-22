import assert from "node:assert/strict";
import test from "node:test";
import { choices, exactKey, exactProcess, lineSegments, nearestPoint, perMinute } from "../src/lib/processIntelligence.ts";

test("history needs exact creation and group targets deduplicate by PID and FILETIME", () => {
  const process = { pid: 33, name: "test.exe", creation_filetime: "134102912345678901" };
  const namesake = { ...process, creation_filetime: "134102912345678902" };
  assert.equal(exactProcess({ pid: 33 }), null);
  assert.equal(exactProcess({ pid: 33, creation_filetime: "0" }), null);
  assert.equal(exactProcess({ pid: 0, creation_filetime: process.creation_filetime }), null);
  assert.notEqual(exactKey(process), exactKey(namesake));
  assert.deepEqual(choices([process, process, namesake]), [process, namesake]);
});

test("zero is plotted and unavailable points and elapsed gaps split the line", () => {
  const points = [
    { at: 100, value: 0, gap: false }, { at: 200, value: null, gap: false },
    { at: 300, value: 2, gap: false }, { at: 900, value: 4, gap: true },
    { at: 950, value: 1, gap: false },
  ];
  assert.deepEqual(lineSegments(points).map(segment => segment.map(point => point.value)), [[0], [2], [4, 1]]);
  assert.equal(nearestPoint(points, 350), 2);
  assert.equal(nearestPoint(points, 930), 4);
  assert.equal(nearestPoint([], 101), -1);
});

test("comparison normalizes accumulated amounts over covered time", () => {
  assert.equal(perMinute(0, 5_000), 0);
  assert.equal(perMinute(9_000, 30_000), 18_000);
  assert.equal(perMinute(0, 0), null);
  assert.equal(perMinute(null, 10_000), null);
});
