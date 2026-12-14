// Complement the direct-switch trace with an actual picker activation.
// Run on each revision using the same fresh context and fixed dwell time.
import assert from "node:assert/strict";
import { chromium } from "playwright-core";
import { writeFile } from "node:fs/promises";

const label = process.argv[2];
assert.match(label ?? "", /^[\w-]+$/);
const port = process.env.PORT ?? 14949;
const browser = await chromium.launch({ headless: true });
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  await page.addInitScript(() => performance.setResourceTimingBufferSize(20000));
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  const params = new URLSearchParams({
    scenario: "default", route: "/settings/appearance", locale: "en", look: "sky-light", quality: "full", run: "none",
  });
  await page.goto("http://127.0.0.1:" + port + "/?" + params);
  const trigger = '[data-scope=experience-picker] [data-part=item-input][value=relay]';
  await page.waitForSelector(trigger, { state: "attached" });
  await page.waitForTimeout(2500);
  const stats = await page.evaluate(async trigger => {
    const root = document.documentElement;
    const styles = () => Array.from(document.querySelectorAll("link[data-hub-styles]"), link => link.dataset.hubStyles);
    const before = styles();
    const samples = [];
    const frame = () => new Promise(requestAnimationFrame);
    const start = await frame();
    let last = start;
    let unready = 0;
    // A keyboard/assistive activation without pointer hover lead time.
    document.querySelector(trigger).click();
    while (true) {
      const now = await frame();
      samples.push(+(now - last).toFixed(2));
      last = now;
      const applied = root.classList.contains("hub-look-relay-dark");
      if (applied && !document.querySelector('link[data-hub-styles="relay"][data-hub-styles-ready]')?.sheet) unready++;
      if (applied && performance.getEntriesByName("hub:switch:settled").length) break;
      if (now - start > 12000) throw Error("Picker failed to commit");
    }
    const resources = performance.getEntriesByType("resource").filter(entry => entry.initiatorType === "script");
    const mark = key => Math.round(performance.getEntriesByName("hub:switch:" + key).at(-1).startTime - start);
    return {
      before, after: styles(), unready, samples, ready: mark("ready"), settled: mark("settled"),
      max: Math.max(...samples), slow: samples.filter(ms => ms > 33).length,
      scripts: resources.filter(entry => entry.startTime >= start).length,
      preloadedScripts: resources.filter(entry => entry.startTime < start && entry.name.includes("/experiences/relay/")).length,
    };
  }, trigger);
  assert.deepEqual(errors, []);
  assert.deepEqual(stats.before.sort(), ["completion", "sky"]);
  assert.ok(stats.after.includes("relay"));
  assert.equal(stats.unready, 0);
  await writeFile("../../target/perf/" + label + ".json", JSON.stringify(stats, null, 2));
  console.log(label, stats.ready, stats.settled, stats.max, stats.scripts, stats.preloadedScripts);
} finally {
  await browser.close();
}
