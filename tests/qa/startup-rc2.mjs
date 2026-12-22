import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";

export async function runStartupQa({ cdp, run, wait, click, delay, logPath }) {
  await mkdir(logPath, { recursive: true });
  const row = "document.querySelector('[data-startup-id]')";
  const startup = () => click("Автозагрузка");
  const overview = () => click("Обзор системы");
  let group = [];
  await cdp("Performance.enable");
  assert(await run("document.querySelector('nav').closest('aside').textContent.includes('2.1.0')"));
  for (const count of [100, 500, 1000]) {
    await run(`qa.prepareStartup(${count})`);
    const started = performance.now();
    await startup();
    await wait(`document.querySelectorAll('[data-startup-id]').length === ${count}`);
    const rowsMs = performance.now() - started;
    await wait(`${row}?.querySelector('img')`);
    const firstIconMs = performance.now() - started;
    await delay(120);
    const calls = await run("qa.startupTraffic");
    const batches = calls.filter(entry => entry.method === "get_startup_visuals");
    assert(batches.length && batches.every(entry => entry.size <= 24));
    assert(batches.reduce((n, batch) => n + batch.size, 0) < count);
    const memory = await cdp("Performance.getMetrics");
    await overview();
    await wait("document.querySelector('[data-view=dashboard]')");
    const reopen = performance.now();
    await startup();
    await wait(`document.querySelectorAll('[data-startup-id]').length === ${count}`);
    group.push({ count, rowsMs, firstIconMs, reopenMs: performance.now() - reopen,
      jsHeapBytes: memory.metrics.find(metric => metric.name === "JSHeapUsedSize").value, calls });
    await overview();
    await wait("document.querySelector('[data-view=dashboard]')");
  }

  await run("qa.prepareStartup(100); qa.deferStartup = true");
  await startup();
  await wait("qa.startupDelay && document.querySelector('[data-startup-id]')");
  await run("[...document.querySelectorAll('main button')].find(button => button.textContent.includes('Обновить список')).click()");
  await wait("qa.startupTraffic.filter(entry => entry.method === 'get_startup_items').length === 2 && !document.querySelector('section[aria-busy=true]')");
  await run("qa.startupDelay()");
  await wait(`${row}?.querySelector('img')`);
  assert(!await run("document.querySelector('main').innerText.includes('Устаревший ответ')"));
  assert(!await run("document.querySelectorAll('[data-startup-id]')[1].querySelector('img')"));
  const sorter = "document.querySelector('select[aria-label=\"Сортировка автозагрузки\"]')";
  const search = "document.querySelector('input[aria-label=\"Поиск по названию, пути или источнику\"]')";
  await run(`(() => { const input = ${search}; Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(input, "Тестовое"); input.dispatchEvent(new Event("input", {bubbles:true})); })()`);
  assert.equal(await run(`${search}.value`), "Тестовое");
  await run(`${sorter}.value = "location"; ${sorter}.dispatchEvent(new Event("change", {bubbles:true}))`);
  const activeRow = "document.querySelector('[data-startup-id]:has([role=switch])')";
  const [first, wasEnabled] = await run(`[${activeRow}.dataset.startupId,${activeRow}.querySelector('[role=switch]').getAttribute('aria-checked')]`);
  const scroller = "Array.from((function*(){for (let node=document.querySelector('[data-startup-id]');node;node=node.parentElement) yield node})()).find(node=>node.scrollHeight>node.clientHeight && /auto|scroll/.test(getComputedStyle(node).overflowY))";
  const scroll = await run(`(() => {const node=${scroller}; node.scrollTop=160; return node.scrollTop})()`);
  assert(scroll > 0);
  await run(`${activeRow}.querySelector('[role=switch]').click()`);
  await wait(`${activeRow}?.querySelector('[role=switch]')?.getAttribute('aria-checked') === '${wasEnabled === "true" ? "false" : "true"}'`);
  assert.equal(await run(`${activeRow}.dataset.startupId`), first);
  assert.equal(await run(`${activeRow}.dataset.selected`), "true");
  assert.equal(await run(`${sorter}.value`), "location");
  assert.equal(await run(`${search}.value`), "Тестовое");
  assert.equal(await run(`${scroller}.scrollTop`), scroll);
  await run(`(${scroller}).scrollTop=0`);

  for (const theme of ["aurora", "obsidian", "emerald", "amethyst", "crimson", "arctic"]) {
    for (const [width, dpr] of [[900, 1.25], [1460, 2]]) {
      await cdp("Emulation.setDeviceMetricsOverride", { width, height: 780, deviceScaleFactor: dpr, mobile: false });
      await run(`localStorage.setItem('aurora.appearance.v1', JSON.stringify({theme: '${theme}', startup:false})); window.dispatchEvent(new StorageEvent('storage',{key:'aurora.appearance.v1'}));`);
      await wait(`document.documentElement.dataset.auroraTheme === '${theme}' && ${activeRow}?.querySelector('img')`);
      assert(await run("document.documentElement.scrollWidth <= document.documentElement.clientWidth + 1"));
      if (width === 1460) {
        const { data } = await cdp("Page.captureScreenshot", { format: "png" });
        await writeFile(join(logPath, `startup-${theme}.png`), Buffer.from(data, "base64"));
      }
    }
  }
  await writeFile(join(logPath, "startup-performance.json"), JSON.stringify(group, null, 2));
  console.log("Startup: 100/500/1000 entries, stale IPC discarded, mutation preserves sort and selection, six themes.");
  await cdp("Emulation.setDeviceMetricsOverride", { width: 900, height: 620, deviceScaleFactor: 1, mobile: false });
  await overview();
}
