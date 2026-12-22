import { test } from "node:test";
import assert from "node:assert/strict";
import { applications, shownDate, type Application } from "../src/lib/appManager.ts";

function row(id: string, display: Partial<Application> = {}): Application {
  return {
    id, name: id, publisher: null, version: null, kind: "win32", architecture: null,
    date: null, installed_ms: null, bytes: null, location: null,
    scope: "Все пользователи", identifier: null, source: "HKLM", system: false,
    component: null, management: "unknown", ...display,
  };
}

test("App Manager preserves duplicate names and distinct zero versus unknown sizes", () => {
  const rows = [row("x", { name: "Одинаковое", bytes: null }), row("y", { name: "Одинаковое", bytes: 0 }),
    row("z", { name: "Приложение", bytes: 5 })];
  assert.deepEqual(applications(rows, "", "all", "size", false).map(x => x.id), ["y", "z", "x"]);
  assert.deepEqual(applications(rows, "", "all", "size", true).map(x => x.id), ["z", "y", "x"]);
});

test("App Manager searches Unicode and preserves scope, package and date predicates", () => {
  const now = Date.UTC(2026, 10, 30);
  const native = row("a", { publisher: "Издатель с Ё", version: "v0", date: "2026-11-29" });
  const packaged = row("b", { publisher: "Издатель", version: "2", kind: "msix", scope: "Текущий пользователь", system: true, installed_ms: now });
  const future = row("c", { date: "2026-12-01" });
  const rows = [native, packaged, future];
  assert.deepEqual(applications(rows, "  С ё", "recent", "name", false, now), [native]);
  assert.deepEqual(applications(rows, "v0", "desktop", "date", true, now), [native]);
  assert.deepEqual(applications(rows, "", "packages", "date", true, now), [packaged]);
  assert.deepEqual(applications(rows, "", "user", "date", true, now), [packaged]);
  assert.deepEqual(applications(rows, "", "system", "date", true, now), [packaged]);
  assert.deepEqual(applications(rows, "", "recent", "date", true, now), [packaged, native]);
  assert.equal(shownDate(row("u")), "Н/Д");
  assert.equal(shownDate(native), "29.11.2026");
});
