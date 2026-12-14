// Separate from timing runs because these checks deliberately read layout.
// PORT=14949 node e2e/perf/animation-continuity.mjs
import assert from "node:assert/strict";
import { chromium } from "playwright-core";
import { previewIds } from "../preview/index.mjs";

const looks = ["pixel-dark", "relay-dark", "sky-light", "lens-dark", "night-dark",
  "horizon-dark", "pixel-light", "sky-dark", "lens-light", "terminal-dark"];
const route = "/spaces/" + previewIds.space("tokyo") + "/channels/" + previewIds.channel("tokyo", "general");
const query = new URLSearchParams({ scenario: "voice-connected", route, locale: "en", quality: "full", look: looks[0] });
const browser = await chromium.launch({ headless: true });
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.goto("http://127.0.0.1:" + (process.env.PORT || 14949) + "/?" + query);
  const composer = page.getByPlaceholder("Message #general").first();
  await composer.fill("unsent continuity check");
  await page.evaluate(() => {
    const find = part => document.querySelector('[data-scope=shell][data-part=' + part + ']');
    const nodes = ["layout", "nav", "stage", "context"].map(find);
    const detached = [];
    const watch = new MutationObserver(records => {
      for (const record of records) for (const node of record.removedNodes) {
        for (const kept of nodes) if (node.contains(kept)) detached.push(kept.dataset.part);
      }
    });
    watch.observe(find("root"), { subtree: true, childList: true });
    window.check = { nodes, detached, watch };
  });
  for (const look of [...looks.slice(1), looks[0]]) {
    const result = await page.evaluate(async look => {
      const { nodes, detached } = window.check;
      let unready = false;
      const sample = () => {
        if (!document.documentElement.classList.contains("hub-look-" + look)) return;
        const kit = look.split("-")[0];
        const sheet = document.querySelector('link[data-hub-styles="' + kit + '"][data-hub-styles-ready]');
        if (!sheet?.sheet || nodes.some(node => !node.isConnected || !node.clientWidth)) unready = true;
      };
      let frame;
      const tick = () => { sample(); frame = requestAnimationFrame(tick); };
      tick();
      await window.__HUB_PREVIEW__.setLook(look);
      cancelAnimationFrame(frame);
      sample();
      return { detached, unready, applied: document.documentElement.classList.contains("hub-look-" + look) };
    }, look);
    assert.deepEqual(result, { detached: [], unready: false, applied: true }, look);
    assert.equal(await composer.inputValue(), "unsent continuity check");
    console.log(look, "retained grid, panels and draft");
  }
  await page.evaluate(() => window.check.watch.disconnect());
  await page.locator('button[aria-label="Invite people"]:visible').first().click();
  await page.locator("[data-invite-flow]").waitFor();
  await page.keyboard.press("Escape");
  await page.locator("[data-invite-flow]").waitFor({ state: "detached" });
  await page.locator('button[aria-label^="Preview shibuya"]').first().evaluate(node => node.click());
  await page.locator('[data-scope="viewer-image"][data-state="ready"]').waitFor();
  await page.keyboard.press("Escape");
  await page.locator("[data-viewer]").waitFor({ state: "detached" });
  assert.equal(await composer.inputValue(), "unsent continuity check");
  assert.deepEqual(errors, []);
} finally {
  await browser.close();
}
