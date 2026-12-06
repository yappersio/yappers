// Behaviour proof for the chat timeline's scrolling (2026-12-06, the windowing and scroll-cost
// work): real wheel input on the dev preview (the older-page loads go through the query module, as
// `anchor-proof.mjs` does). Checks the open pins the newest message, the reader's row holds its
// place while older pages land (crossing the windowing threshold) and while the width changes,
// hover comes back once a wheel scroll rests, the jump pill returns to the newest message, and a
// search result's jump centres its row.
//
//   node e2e/perf/timeline-behaviour.mjs --port 1447 [--looks sky-dark,relay-dark]

import { chromium } from "playwright-core";

import { previewIds } from "../preview/index.mjs";

const arg = (key, fallback) => {
  const index = process.argv.indexOf(key);
  return index < 0 ? fallback : process.argv[index + 1];
};
const port = Number(arg("--port", "1447"));
const looks = arg("--looks", "sky-dark").split(",");
const olderPages = Number(arg("--older", "8"));
const VIEWPORT = ".hub-scope-shell .hub-scope-timeline.hub-part-viewport";
const spaceId = previewIds.space("crowd-large-space");
const channelId = previewIds.channel("crowd-large-space", "general");
const route = `/spaces/${spaceId}/channels/${channelId}`;

async function snapshot(page, key = null) {
  return page.evaluate(({ selector, key }) => {
    const viewport = [...document.querySelectorAll(selector)].find((node) => node.clientHeight > 0);
    const frame = viewport.getBoundingClientRect();
    const rows = [...viewport.querySelectorAll('[data-scope="message-row"][data-part="row"]')];
    const row = key === null ? rows.find((node) => node.getBoundingClientRect().bottom > frame.top + 1)
      : rows.find((node) => node.dataset.key === key);
    const root = viewport.closest('[data-scope="timeline"][data-part="root"]');
    return {
      key: row?.dataset.key ?? null,
      offset: row === undefined ? null : Math.round((row.getBoundingClientRect().top - frame.top) * 10) / 10,
      bottomDistance: Math.round(viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight),
      messages: Number(root.dataset.messageCount),
      windowed: root.hasAttribute("data-windowed"),
      items: viewport.querySelectorAll('[data-scope="timeline"][data-part="item"]').length,
    };
  }, { selector: VIEWPORT, key });
}

function held(before, after, label, issues) {
  if (before.key === null || after.key !== before.key || after.offset === null || Math.abs(after.offset - before.offset) > 2) {
    issues.push(`${label}: row ${before.key}@${before.offset} -> ${after.key}@${after.offset}`);
  }
}

const browser = await chromium.launch({
  executablePath: "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
  headless: true,
});
let failed = false;
try {
  for (const look of looks) {
    const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, locale: "en-US", colorScheme: "dark" });
    const page = await context.newPage();
    page.setDefaultTimeout(20_000);
    const issues = [];
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await page.addInitScript(() => performance.setResourceTimingBufferSize(10_000));
    try {
      const query = new URLSearchParams({ scenario: "spaces-members-500-timeline", run: "none", look, locale: "en", quality: "full", route });
      await page.goto(`http://127.0.0.1:${port}/?${query}`);
      await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
      await page.evaluate(() => window.__HUB_PREVIEW__.ready);
      await page.evaluate(async ({ spaceId, channelId }) => {
        const resources = performance.getEntriesByType("resource");
        const load = (name) => import(resources.find((entry) => entry.name.includes(`/scopedSpaces/${name}.ts`)).name);
        const [state, query] = await Promise.all([load("scopedSpaceQueryStore"), load("scopedChannelMessagesQuery")]);
        window.__TIMELINE_PROOF__ = {
          older: () => query.loadOlderScopedChannelMessages(state.scopedSpaceQueryStore, spaceId, channelId),
        };
      }, { spaceId, channelId });
      await page.waitForTimeout(1_500);

      const opened = await snapshot(page);
      if (opened.bottomDistance > 2) issues.push(`open: not at the newest (${opened.bottomDistance}px)`);

      await page.locator(VIEWPORT).first().hover();
      for (let step = 0; step < 6; step += 1) {
        await page.mouse.wheel(0, -200);
        await page.waitForTimeout(40);
      }
      await page.waitForTimeout(500);
      const scrolled = await snapshot(page);
      if (scrolled.bottomDistance <= 100) issues.push("wheel up did not leave the bottom");

      // Hover returns once the wheel rests, without moving the mouse.
      const scrolling = await page.evaluate(() =>
        document.querySelector('[data-scope="timeline"][data-part="root"][data-scrolling]') !== null);
      if (scrolling) issues.push("data-scrolling still set 500 ms after the wheel");
      // A point over the middle of the first row in view.
      const point = await page.evaluate((selector) => {
        const viewport = [...document.querySelectorAll(selector)].find((node) => node.clientHeight > 0);
        const frame = viewport.getBoundingClientRect();
        const row = [...viewport.querySelectorAll('[data-scope="message-row"][data-part="row"]')]
          .find((node) => node.getBoundingClientRect().top > frame.top + 4);
        const box = row.getBoundingClientRect();
        return { x: box.left + box.width / 2, y: box.top + Math.min(box.height / 2, 12) };
      }, VIEWPORT);
      const rowsAt = await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.closest('[data-scope="message-row"]') !== null, point);
      if (!rowsAt) issues.push("no row under a row's own centre once the scroll rested (hit-testing still off)");
      await page.mouse.move(point.x, point.y);
      await page.mouse.move(point.x + 1, point.y + 1);
      await page.waitForTimeout(100);
      const hoveredAfterMove = await page.evaluate(() =>
        [...document.querySelectorAll(":hover")].some((node) => node.matches('[data-scope="message-row"][data-part="row"]')));
      if (!hoveredAfterMove) issues.push("no row hovered after the scroll rested and the mouse moved");

      // Older pages land above the reader: the row holds its place, across the windowing threshold.
      let before = await snapshot(page);
      const pages = [];
      for (let count = 0; count < olderPages; count += 1) {
        await page.evaluate(() => window.__TIMELINE_PROOF__.older());
        await page.waitForTimeout(700);
        const after = await snapshot(page, before.key);
        held(before, after, `older page ${count + 1} (${after.messages} msgs${after.windowed ? ", windowed" : ""})`, issues);
        pages.push(`${after.messages}${after.windowed ? "w" : ""}/${after.items}`);
        before = await snapshot(page);
      }

      // Wheel through the history, then a width change holds the reader's row.
      for (let step = 0; step < 25; step += 1) {
        await page.mouse.wheel(0, -240);
        await page.waitForTimeout(20);
      }
      await page.waitForTimeout(600);
      const preWidth = await snapshot(page);
      await page.setViewportSize({ width: 1100, height: 800 });
      await page.waitForTimeout(1_000);
      held(preWidth, await snapshot(page, preWidth.key), "width change", issues);
      await page.setViewportSize({ width: 1280, height: 800 });
      await page.waitForTimeout(1_000);

      // The jump pill returns to the newest message.
      await page.locator('.hub-scope-shell [data-scope="timeline"][data-part="jump"][data-state="open"]').first().click();
      await page.waitForTimeout(1_500);
      const jumped = await snapshot(page);
      if (jumped.bottomDistance > 2) issues.push(`jump pill: ${jumped.bottomDistance}px short of the newest`);

      // A search result far up the history: the jump centres its row, even across rows never measured.
      await page.locator('[data-scope="space-search-field"][data-part="trigger"]').first().click();
      const field = page.locator('[data-scope="space-search-field"][data-part="field"] input').first();
      await field.fill("turnout");
      await field.press("Enter");
      const results = page.locator('[data-scope="space-search-result"][data-part="row"]');
      await results.nth(20).waitFor({ state: "visible" });
      await results.nth(20).click();
      await page.waitForTimeout(1_200);
      const centred = await page.evaluate((selector) => {
        const viewport = [...document.querySelectorAll(selector)].find((node) => node.clientHeight > 0);
        const row = viewport.querySelector('[data-scope="message-row"][data-highlighted]');
        if (row === null) return "no highlighted row";
        const box = row.getBoundingClientRect();
        const frame = viewport.getBoundingClientRect();
        const off = (box.top + box.height / 2) - (frame.top + frame.height / 2);
        const atEdge = viewport.scrollTop < 1 || viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight < 1;
        return Math.abs(off) <= 30 || atEdge ? null : `jump target ${Math.round(off)}px off centre`;
      }, VIEWPORT);
      if (centred !== null) issues.push(`search jump: ${centred}`);

      console.log(`${issues.length === 0 && errors.length === 0 ? "PASS" : "FAIL"} ${look}: pages ${pages.join(" ")}`);
    } catch (error) {
      issues.push(error.message.split("\n")[0]);
    } finally {
      await context.close();
    }
    for (const issue of [...issues, ...errors]) console.log(`  ${issue}`);
    if (issues.length > 0 || errors.length > 0) failed = true;
  }
} finally {
  await browser.close();
}
if (failed) process.exitCode = 1;
