// Dedicated diagnostic page only. Never clears buffers or collects GC on the real hour pages.
import { chromium } from 'playwright-core';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { previewIds } from '../preview/index.mjs';
const here = path.dirname(fileURLToPath(import.meta.url));
const out = path.resolve(here, '../preview/out/hardening-2026-10-08/measure-attribution');
await mkdir(out, { recursive: true });
const browser = await chromium.launch({ channel: 'msedge', headless: true });
const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1 });
const page = await context.newPage(), errors = [];
page.setDefaultTimeout(20000);
page.on('pageerror', (error) => errors.push(error.message));
await page.addInitScript(() => performance.setResourceTimingBufferSize(10000));
const client = await context.newCDPSession(page);
await client.send('Performance.enable');
await client.send('HeapProfiler.enable');
const route = (space, channel) => `/spaces/${previewIds.space(space)}/channels/${previewIds.channel(space, channel)}`;
async function collect(name) {
  await client.send('HeapProfiler.collectGarbage');
  await client.send('HeapProfiler.collectGarbage');
  const [performanceData, dom, measures] = await Promise.all([
    client.send('Performance.getMetrics'), client.send('Memory.getDOMCounters'),
    page.evaluate(() => {
      const names = {}, tracks = {};
      const entries = performance.getEntriesByType('measure');
      for (const entry of entries) {
        const name = entry.name.slice(0, 256);
        names[name] = (names[name] ?? 0) + 1;
        const track = entry.detail?.devtools?.track;
        if (typeof track === 'string') tracks[track] = (tracks[track] ?? 0) + 1;
      }
      return { count: entries.length,
        componentNamedCount: entries.filter((entry) => entry.name.startsWith('\u200b')).length,
        names: Object.entries(names).sort((a, b) => b[1] - a[1]), tracks };
    }),
  ]);
  const metrics = Object.fromEntries(performanceData.metrics.map((metric) => [metric.name, metric.value]));
  return { name, heapUsedBytes: metrics.JSHeapUsedSize, heapTotalBytes: metrics.JSHeapTotalSize,
    dom, measures };
}
const snapshots = [];
try {
  const query = new URLSearchParams({ scenario: 'shell-switcher-many', look: 'sky-light', locale: 'en',
    quality: 'full', route: route('crowd-large-space', 'general'), run: 'none' });
  await page.goto(`http://127.0.0.1:5175/?${query}`);
  await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
  await page.evaluate(() => window.__HUB_PREVIEW__.ready);
  await page.evaluate(async ({ spaceId, channelId }) => {
    const resources = performance.getEntriesByType('resource');
    const load = (name) => import(resources.find((entry) => entry.name.includes(`/scopedSpaces/${name}.ts`)).name);
    const [state, query] = await Promise.all([load('scopedSpaceQueryStore'), load('scopedChannelMessagesQuery')]);
    const key = `messages:${spaceId}:${channelId}`, store = state.scopedSpaceQueryStore;
    for (let index = 0; index < 20 && store.getState().entries[key].nextCursor !== null; index++) {
      await query.loadOlderScopedChannelMessages(store, spaceId, channelId);
    }
    if (store.getState().entries[key].messages.length !== 600) throw new Error('600-message setup failed');
  }, { spaceId: previewIds.space('crowd-large-space'), channelId: previewIds.channel('crowd-large-space', 'general') });
  await page.waitForTimeout(2500);
  snapshots.push(await collect('after-600-setup'));
  async function travel(space, channel, title) {
    await page.evaluate((route) => window.__HUB_PREVIEW__.navigate(route), route(space, channel));
    await page.locator('.hub-scope-shell [data-scope="channel-header"][data-part="title"]:visible')
      .filter({ hasText: title }).first().waitFor({ state: 'visible' });
    await page.waitForTimeout(700);
  }
  for (let round = 0; round < 3; round++) {
    await travel('crowd-large-space', 'general', 'general');
    await page.locator('.hub-scope-shell .hub-scope-timeline.hub-part-viewport:visible').first().hover();
    for (const delta of [...Array(8).fill(-800), ...Array(8).fill(800)]) {
      await page.mouse.wheel(0, delta); await page.waitForTimeout(100);
    }
    await travel('tokyo', 'general', 'general');
    await travel('tokyo', 'trip-planning', 'trip-planning');
    await travel('istanbul', 'genel', 'genel');
    await travel('tokyo', 'general', 'general');
  }
  await page.waitForTimeout(1000);
  snapshots.push(await collect('after-three-dense-loops'));
  // This is a separate, owned browser context. The hour runner's contexts are never connected.
  await page.evaluate(() => performance.clearMeasures());
  snapshots.push(await collect('after-owned-page-clearMeasures'));
  const before = snapshots[1], after = snapshots[2];
  const report = { source: 'immutable5175/7acb3abb8f57b6244367a0e0c98a8b273365ea77',
    reactVersion: '19.2.7', browser: 'headless Edge', viewport: '1440x900', cpu: 1, loops: 3,
    collectedTwiceBeforeEverySample: true, errors, snapshots,
    clearOnlyOwnedDiagnosticPage: true,
    differenceAfterClear: { heapUsedBytes: after.heapUsedBytes - before.heapUsedBytes,
      domNodes: after.dom.nodes - before.dom.nodes,
      listeners: after.dom.jsEventListeners - before.dom.jsEventListeners,
      measures: after.measures.count - before.measures.count },
    officialDocumentation: 'https://react.dev/reference/dev-tools/react-performance-tracks#usage',
    localProducer: 'node_modules/react-dom/cjs/react-dom-client.development.js:4096 logComponentRender',
    boundary: 'Independent DEV User Timing buffer diagnostic, not a production leak or hour-session result.' };
  await writeFile(path.join(out, 'report.json'), JSON.stringify(report, null, 2) + '\n');
  console.log(JSON.stringify({ counts: snapshots.map((snapshot) => ({ name: snapshot.name,
    measures: snapshot.measures.count, heapUsedBytes: snapshot.heapUsedBytes,
    componentNames: snapshot.measures.componentNamedCount, topNames: snapshot.measures.names.slice(0, 8),
    tracks: snapshot.measures.tracks })), difference: report.differenceAfterClear, errors }));
} finally { await context.close(); await browser.close(); }
