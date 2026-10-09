// Bounded owned-page canary. Never connects to or clears the real hourly sessions.
import { chromium } from 'playwright-core';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { performance as wallClock } from 'node:perf_hooks';
import { previewIds } from '../preview/index.mjs';
const here = path.dirname(fileURLToPath(import.meta.url));
const arg = (key, fallback) => {
  const index = process.argv.indexOf(key);
  return index < 0 ? fallback : process.argv[index + 1];
};
const port = Number(arg('--port', '5175'));
const cycleLimit = Number(arg('--cycles', '0'));
const out = path.resolve(here, '../preview/out', arg('--out', 'hardening-2026-10-08/memory-owner-canary'));
await mkdir(out, { recursive: true });
const browser = await chromium.launch({ channel: 'msedge', headless: true });
const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1 });
const page = await context.newPage(), errors = [];
page.setDefaultTimeout(20000);
await page.addInitScript(() => performance.setResourceTimingBufferSize(10000));
page.on('pageerror', (error) => errors.push(error.message));
const client = await context.newCDPSession(page);
await client.send('Performance.enable');
await client.send('HeapProfiler.enable');
const channel = (space, name) => `/spaces/${previewIds.space(space)}/channels/${previewIds.channel(space, name)}`;
const looks = ['sky-light', 'sky-dark', 'night-dark', 'lens-light', 'lens-dark',
  'horizon-dark', 'pixel-light', 'pixel-dark', 'relay-dark'];
async function sample(name) {
  await client.send('HeapProfiler.collectGarbage');
  await client.send('HeapProfiler.collectGarbage');
  const [counters, metrics, dom] = await Promise.all([
    client.send('Memory.getDOMCounters'), client.send('Performance.getMetrics'),
    page.evaluate(() => ({ renderedNodes: document.querySelectorAll('*').length,
      measures: performance.getEntriesByType('measure').length,
      marks: performance.getEntriesByType('mark').length })),
  ]);
  const values = Object.fromEntries(metrics.metrics.map((metric) => [metric.name, metric.value]));
  return { name, counters, ...dom, heapUsedBytes: values.JSHeapUsedSize,
    heapTotalBytes: values.JSHeapTotalSize };
}
async function navigate(route) {
  await page.evaluate((route) => window.__HUB_PREVIEW__.navigate(route), route);
  await page.waitForTimeout(650);
}
const samples = [];
let cycles = 0, elapsedMs = 0;
try {
  const query = new URLSearchParams({ scenario: 'shell-switcher-many', look: 'sky-light', locale: 'en',
    quality: 'full', route: channel('crowd-large-space', 'general'), run: 'none' });
  await page.goto(`http://127.0.0.1:${port}/?${query}`);
  await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
  await page.evaluate(() => window.__HUB_PREVIEW__.ready);
  await page.evaluate(async ({ spaceId, channelId }) => {
    const resources = performance.getEntriesByType('resource');
    const load = (name) => import(resources.find((entry) => entry.name.includes(`/scopedSpaces/${name}.ts`)).name);
    const [state, query] = await Promise.all([load('scopedSpaceQueryStore'), load('scopedChannelMessagesQuery')]);
    const store = state.scopedSpaceQueryStore, key = `messages:${spaceId}:${channelId}`;
    for (let index = 0; index < 20 && store.getState().entries[key].nextCursor !== null; index++) {
      await query.loadOlderScopedChannelMessages(store, spaceId, channelId);
    }
    if (store.getState().entries[key].messages.length !== 600) throw new Error('600-message setup failed');
  }, { spaceId: previewIds.space('crowd-large-space'), channelId: previewIds.channel('crowd-large-space', 'general') });
  await page.waitForTimeout(2500);
  samples.push(await sample('setup'));
  const started = wallClock.now();
  while (cycleLimit > 0 ? cycles < cycleLimit : wallClock.now() - started < 180000) {
    await page.evaluate((look) => window.__HUB_PREVIEW__.setLook(look), looks[cycles % looks.length]);
    await navigate(channel('crowd-large-space', 'general'));
    await page.locator('.hub-scope-shell .hub-scope-timeline.hub-part-viewport:visible').first().hover();
    for (const delta of [-900, -900, -900, 900, 900, 900]) {
      await page.mouse.wheel(0, delta); await page.waitForTimeout(80);
    }
    await navigate(channel('tokyo', 'general'));
    await navigate(channel('tokyo', 'trip-planning'));
    await navigate(channel('istanbul', 'genel'));
    await navigate('/home');
    cycles++;
    console.log(`canary cycle ${cycles}`);
  }
  if (cycleLimit > 0 && wallClock.now() - started < 180000) {
    await page.waitForTimeout(180000 - (wallClock.now() - started));
  }
  elapsedMs = wallClock.now() - started;
  await page.waitForTimeout(1000);
  samples.push(await sample('after-canary-before-clear'));
  await page.evaluate(() => { performance.clearMeasures(); performance.clearMarks(); });
  samples.push(await sample('owned-page-after-clear'));
  const chunks = [];
  const handler = (event) => chunks.push(event.chunk);
  client.on('HeapProfiler.addHeapSnapshotChunk', handler);
  try {
    await client.send('HeapProfiler.takeHeapSnapshot', { reportProgress: false, captureNumericValue: false });
  } finally { client.off('HeapProfiler.addHeapSnapshotChunk', handler); }
  await writeFile(path.join(out, 'after-clear.heapsnapshot'), chunks.join(''));
  await writeFile(path.join(out, 'report.json'), JSON.stringify({
    source: arg('--source-hash', 'immutable5175/7acb3abb'), port, viewport: '1440x900', scale: 1,
    lookAndSpaceCanary: true, cycles, elapsedMs, samples, errors,
    bufferPolicy: 'Only this separately created page cleared measures/marks; no real hour connection.',
    limitation: 'Three-minute diagnostic; heap owner chains require separate analysis and do not alone prove leak growth.'
  }, null, 2) + '\n');
  console.log(JSON.stringify({ cycles, elapsedMs, samples, errors }));
} finally { await context.close(); await browser.close(); }
