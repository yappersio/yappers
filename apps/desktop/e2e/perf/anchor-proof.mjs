// Current-product scroll preservation proof, normal motion and timers, no UI unit tests.
import { chromium } from 'playwright-core';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { LAZY_LOOKS } from '../preview/lazy-preview.mjs';
import { previewIds } from '../preview/index.mjs';
const here = path.dirname(fileURLToPath(import.meta.url));
const arg = (key, fallback) => {
  const index = process.argv.indexOf(key);
  return index < 0 ? fallback : process.argv[index + 1];
};
const port = Number(arg('--port', '5177'));
const out = path.resolve(here, '../preview/out', arg('--out', 'hardening-2026-10-08/anchor-after'));
const looks = arg('--look', LAZY_LOOKS.join(',')).split(',');
await mkdir(out, { recursive: true });
const browser = await chromium.launch({ channel: 'msedge', headless: true });
const route = (space, channel) => `/spaces/${previewIds.space(space)}/channels/${previewIds.channel(space, channel)}`;
const large = { spaceId: previewIds.space('crowd-large-space'),
  channelId: previewIds.channel('crowd-large-space', 'general') };
const rows = [];
async function snapshot(page, key = null) {
  return page.evaluate((key) => {
    const viewport = [...document.querySelectorAll('.hub-scope-shell .hub-scope-timeline.hub-part-viewport')]
      .find((node) => node.getBoundingClientRect().height > 0 &&
        getComputedStyle(node).visibility !== 'hidden');
    if (!viewport) throw new Error('Visible timeline viewport missing');
    const frame = viewport.getBoundingClientRect();
    const candidates = [...viewport.querySelectorAll('[data-scope="message-row"][data-part="row"]')];
    const row = key === null ? candidates.find((node) => node.getBoundingClientRect().bottom > frame.top) :
      candidates.find((node) => node.dataset.key === key);
    return { key: row?.dataset.key ?? null, offset: row ? row.getBoundingClientRect().top - frame.top : null,
      top: viewport.scrollTop, height: viewport.clientHeight, scrollHeight: viewport.scrollHeight,
      bottomDistance: viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight,
      windowed: viewport.closest('[data-scope="timeline"][data-part="root"]').hasAttribute('data-windowed'),
      mountedItems: viewport.querySelectorAll('[data-scope="timeline"][data-part="item"]').length };
  }, key);
}
function compare(before, after, label, issues) {
  if (before.key === null || after.key !== before.key || after.offset === null ||
      Math.abs(after.offset - before.offset) > 2) issues.push(`${label}: anchor lost or offset moved >2px`);
}
try {
  for (const look of looks) {
    const context = await browser.newContext({ viewport: { width: 1024, height: 720 }, locale: 'tr-TR',
      deviceScaleFactor: 1 });
    const page = await context.newPage(), errors = [], issues = [], steps = [];
    page.setDefaultTimeout(20000);
    page.on('pageerror', (error) => errors.push(error.message));
    await page.addInitScript(() => performance.setResourceTimingBufferSize(10000));
    async function record(name, value) {
      steps.push({ name, ...value });
      await page.screenshot({ path: path.join(out, `${look}--tr--1024--${name}.png`) });
    }
    try {
      const query = new URLSearchParams({ scenario: 'shell-switcher-many', locale: 'tr', look,
        route: route('crowd-large-space', 'general'), quality: 'full', run: 'none' });
      await page.goto(`http://127.0.0.1:${port}/?${query}`);
      await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
      await page.evaluate(() => window.__HUB_PREVIEW__.ready);
      await page.evaluate(async ({ spaceId, channelId }) => {
        const resources = performance.getEntriesByType('resource');
        const load = (name) => import(resources.find((entry) =>
          entry.name.includes(`/scopedSpaces/${name}.ts`)).name);
        const [state, query] = await Promise.all([load('scopedSpaceQueryStore'), load('scopedChannelMessagesQuery')]);
        window.__ANCHOR_PROOF__ = { store: state.scopedSpaceQueryStore, query, spaceId, channelId,
          key: `messages:${spaceId}:${channelId}` };
        for (let count = 0; count < 10; count++) {
          const proof = window.__ANCHOR_PROOF__;
          if (proof.store.getState().entries[proof.key].messages.length >= 400) break;
          await query.loadOlderScopedChannelMessages(proof.store, spaceId, channelId);
        }
      }, large);
      await page.waitForTimeout(1500);
      const initial = await snapshot(page);
      if (initial.bottomDistance > 2) issues.push('Initial bottom stick failed');
      await record('bottom', { initial });
      await page.evaluate(() => {
        const viewport = document.querySelector('.hub-scope-shell .hub-scope-timeline.hub-part-viewport');
        viewport.scrollTop = Math.max(0, viewport.scrollHeight - 4 * viewport.clientHeight);
      });
      await page.waitForTimeout(500);
      const before = await snapshot(page);
      if (before.bottomDistance <= before.height) issues.push('Scroll-out did not leave bottom');
      await page.evaluate(async () => {
        const p = window.__ANCHOR_PROOF__;
        await p.query.loadOlderScopedChannelMessages(p.store, p.spaceId, p.channelId);
      });
      await page.waitForTimeout(1000);
      const paginated = await snapshot(page, before.key);
      compare(before, paginated, 'Pagination/window activation', issues);
      if (!paginated.windowed) issues.push('Pagination did not cross400-message window threshold');
      await record('pagination', { before, after: paginated });
      const added = await page.evaluate((key) => {
        const viewport = document.querySelector('.hub-scope-shell .hub-scope-timeline.hub-part-viewport');
        const row = [...viewport.querySelectorAll('[data-scope="message-row"][data-part="row"]')]
          .find((node) => node.dataset.key === key);
        const item = row?.closest('[data-scope="timeline"][data-part="item"]');
        const siblings = [...viewport.querySelectorAll('[data-scope="timeline"][data-part="item"]')];
        const previous = siblings[siblings.indexOf(item) - 1];
        if (!previous) throw new Error('Mounted group above reader missing');
        previous.style.paddingBottom = '96px';
        return previous.dataset.key;
      }, before.key);
      await page.waitForTimeout(750);
      const resized = await snapshot(page, before.key);
      compare(paginated, resized, 'Row resize above reader', issues);
      await record('row-resize', { before: paginated, after: resized, resizedGroup: added });
      await page.evaluate((key) => {
        const item = [...document.querySelectorAll('.hub-scope-shell [data-scope="timeline"][data-part="item"]')]
          .find((node) => node.dataset.key === key);
        item?.style.removeProperty('padding-bottom');
      }, added);
      await page.waitForTimeout(500);
      const preWidth = await snapshot(page);
      await page.setViewportSize({ width: 1200, height: 720 });
      await page.waitForTimeout(1000);
      const wide = await snapshot(page, preWidth.key);
      compare(preWidth, wide, 'Width change', issues);
      await page.setViewportSize({ width: 1024, height: 720 });
      await page.waitForTimeout(1000);
      const narrow = await snapshot(page, preWidth.key);
      compare(preWidth, narrow, 'Width restoration', issues);
      await record('width', { before: preWidth, wide, after: narrow });
      const client = await context.newCDPSession(page);
      await client.send('Emulation.setDeviceMetricsOverride', { width: 1024, height: 720,
        deviceScaleFactor: 1.25, mobile: false });
      await page.waitForTimeout(1000);
      const scaled = await snapshot(page, preWidth.key);
      compare(narrow, scaled, 'Scale125%', issues);
      await record('scale125', { before: narrow, after: scaled });
      await client.send('Emulation.setDeviceMetricsOverride', { width: 1024, height: 720,
        deviceScaleFactor: 1, mobile: false });
      await page.waitForTimeout(500);
      const alternate = look.startsWith('sky') ? 'lens-light' : 'sky-light';
      const preLook = await snapshot(page);
      await page.evaluate((look) => window.__HUB_PREVIEW__.setLook(look), alternate);
      await page.waitForTimeout(1000);
      const changedLook = await snapshot(page, preLook.key);
      compare(preLook, changedLook, 'Look change', issues);
      await page.evaluate((look) => window.__HUB_PREVIEW__.setLook(look), look);
      await page.waitForTimeout(1000);
      const restoredLook = await snapshot(page, preLook.key);
      compare(preLook, restoredLook, 'Look restoration', issues);
      await record('look', { before: preLook, alternate, changedLook, after: restoredLook });
      const preLeave = await snapshot(page);
      await page.evaluate((route) => window.__HUB_PREVIEW__.navigate(route), route('tokyo', 'general'));
      await page.waitForTimeout(1500);
      await page.evaluate((route) => window.__HUB_PREVIEW__.navigate(route), route('crowd-large-space', 'general'));
      await page.waitForTimeout(1800);
      const returned = await snapshot(page, preLeave.key);
      compare(preLeave, returned, 'Activity/restored Space position', issues);
      await record('restored', { before: preLeave, after: returned });
      await page.locator('.hub-scope-shell [data-scope="timeline"][data-part="jump"][data-state="open"]:visible')
        .first().click();
      await page.waitForTimeout(1200);
      const jumped = await snapshot(page);
      if (jumped.bottomDistance > 2) issues.push('Jump to newest did not reach bottom');
      await page.evaluate(() => {
        const rows = document.querySelectorAll('.hub-scope-shell [data-scope="timeline"][data-part="item"]');
        rows[rows.length - 1].style.paddingBottom = '64px';
      });
      await page.waitForTimeout(750);
      const bottomResize = await snapshot(page);
      if (bottomResize.bottomDistance > 2) issues.push('Pinned row growth lost bottom stick');
      await record('jump-bottom-resize', { jumped, bottomResize });
    } catch (error) { issues.push(error.message); }
    finally { await context.close(); }
    issues.push(...errors);
    const row = { look, locale: 'tr', viewport: '1024x720', errors, issues, pass: issues.length === 0, steps };
    rows.push(row);
    await writeFile(path.join(out, `${look}.json`), JSON.stringify(row, null, 2) + '\n');
    await writeFile(path.join(out, 'report.json'), JSON.stringify({ port,
      source: arg('--source-hash', '7acb+HubTimeline:60b4366a'), pass: rows.every((row) => row.pass),
      passed: rows.filter((row) => row.pass).length, total: rows.length, rows }, null, 2) + '\n');
    console.log(`${row.pass ? 'PASS' : 'FAIL'} ${look}`, issues);
  }
} finally { await browser.close(); }
if (rows.some((row) => !row.pass)) process.exitCode = 1;
