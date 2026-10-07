// Separate numeric-only diagnostic for measured hotpaths; never runs against the hour session's page.
import { chromium } from 'playwright-core';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { previewIds } from '../preview/index.mjs';
const here = path.dirname(fileURLToPath(import.meta.url));
const arg = (name, fallback) => {
  const index = process.argv.indexOf(name);
  return index < 0 ? fallback : process.argv[index + 1];
};
const port = Number(arg('--port', '5175'));
const look = arg('--look', 'sky-light');
const [width, height] = arg('--viewport', '1440x900').split('x').map(Number);
const scrollOnly = arg('--only', 'all') === 'scroll';
const out = path.resolve(here, '../preview/out', arg('--out', 'hardening-2026-10-08/attribution-before'));
await mkdir(out, { recursive: true });
const browser = await chromium.launch({ channel: 'msedge', headless: true });
const context = await browser.newContext({ viewport: { width, height }, deviceScaleFactor: 1 });
const page = await context.newPage(), errors = [];
page.setDefaultTimeout(20000);
page.on('pageerror', (error) => errors.push(error.message));
await page.addInitScript(() => {
  performance.setResourceTimingBufferSize(10000);
  const Native = window.MutationObserver;
  window.__OBSERVER_DIAGNOSTIC__ = { phase: 'setup', phases: {} };
  window.__GEOMETRY_DIAGNOSTIC__ = {};
  const bounding = Element.prototype.getBoundingClientRect;
  Element.prototype.getBoundingClientRect = function () {
    const stack = new Error().stack ?? '';
    const owner = stack.includes('restoreGeometry') ? 'restoreGeometry' :
      stack.includes('firstVisibleRow') ? 'firstVisibleRow' :
        stack.includes('inView') ? 'inView' : stack.includes('HubTimeline.tsx') ? 'otherTimeline' : 'other';
    const phase = window.__OBSERVER_DIAGNOSTIC__.phase;
    const phases = window.__GEOMETRY_DIAGNOSTIC__;
    const metric = (phases[phase] ??= {})[owner] ??= { calls: 0, totalMs: 0, slowCalls: 0 };
    const started = performance.now();
    const box = bounding.call(this);
    const elapsed = performance.now() - started;
    metric.calls++;
    metric.totalMs += elapsed;
    metric.slowCalls += Number(elapsed > 1);
    return box;
  };
  window.MutationObserver = class extends Native {
    constructor(callback) {
      const sceneOwner = new Error().stack?.includes('SceneActivity') ?? false;
      super((records, observer) => {
        if (!sceneOwner) { callback(records, observer); return; }
        const state = window.__OBSERVER_DIAGNOSTIC__;
        const metric = state.phases[state.phase] ??= { callbacks: 0, totalMs: 0, maxMs: 0,
          records: 0, attributes: 0, insideRegionalHost: 0, outsideRegionalHost: 0 };
        metric.callbacks++;
        metric.records += records.length;
        for (const record of records) {
          metric.attributes += Number(record.type === 'attributes');
          const element = record.target instanceof Element ? record.target : record.target.parentElement;
          if (element?.closest('.hub-scope-space-scene.hub-part-host')) metric.insideRegionalHost++;
          else metric.outsideRegionalHost++;
        }
        const started = performance.now();
        try { callback(records, observer); } finally {
          const elapsed = performance.now() - started;
          metric.totalMs += elapsed;
          metric.maxMs = Math.max(metric.maxMs, elapsed);
        }
      });
    }
  };
});
const route = (space, channel) => `/spaces/${previewIds.space(space)}/channels/${previewIds.channel(space, channel)}`;
const client = await context.newCDPSession(page);
await client.send('Profiler.enable');
await client.send('Profiler.setSamplingInterval', { interval: 1000 });
const results = [];
async function profile(name, action) {
  await page.evaluate((name) => {
    window.__OBSERVER_DIAGNOSTIC__.phase = name;
    window.__HUB_REACT_PROFILE__.reset();
  }, name);
  await client.send('Profiler.start');
  const started = Date.now();
  await action();
  await page.waitForTimeout(250);
  const { profile } = await client.send('Profiler.stop');
  await writeFile(path.join(out, `${name}.cpuprofile`), JSON.stringify(profile));
  const numeric = await page.evaluate((name) => ({
    observer: window.__OBSERVER_DIAGNOSTIC__.phases[name] ?? null,
    geometryCalls: window.__GEOMETRY_DIAGNOSTIC__[name] ?? {},
    react: window.__HUB_REACT_PROFILE__.read(),
    mountedItems: document.querySelectorAll('.hub-scope-shell .hub-scope-timeline.hub-part-item').length,
  }), name);
  const samples = new Map();
  for (let index = 0; index < (profile.samples?.length ?? 0); index++) {
    const id = profile.samples[index];
    samples.set(id, (samples.get(id) ?? 0) + (profile.timeDeltas[index] ?? 0));
  }
  const hot = profile.nodes.map((node) => ({ functionName: node.callFrame.functionName,
    url: node.callFrame.url, line: node.callFrame.lineNumber + 1,
    selfMs: (samples.get(node.id) ?? 0) / 1000 })).filter((row) => row.selfMs > 0)
    .sort((a, b) => b.selfMs - a.selfMs);
  results.push({ name, wallMs: Date.now() - started, ...numeric, hottest: hot.slice(0, 35),
    applicationFunctions: hot.filter((row) => /\/src\//u.test(row.url)).slice(0, 40) });
  console.log(JSON.stringify({ name, observer: numeric.observer, geometryCalls: numeric.geometryCalls,
    hot: hot.slice(0, 8), app: hot.filter((row) => /\/src\//u.test(row.url)).slice(0, 8) }));
}
try {
  const query = new URLSearchParams({ scenario: 'shell-switcher-many', look, locale: 'en',
    quality: 'full', route: route('crowd-large-space', 'general'), run: 'none' });
  await page.goto(`http://127.0.0.1:${port}/?${query}`);
  await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready && window.__HUB_REACT_PROFILE__);
  await page.evaluate(() => window.__HUB_PREVIEW__.ready);
  await page.evaluate(async ({ spaceId, channelId }) => {
    const resources = performance.getEntriesByType('resource');
    const load = (filename) => import(resources.find((entry) =>
      entry.name.includes(`/scopedSpaces/${filename}.ts`)).name);
    const [state, query] = await Promise.all([load('scopedSpaceQueryStore'), load('scopedChannelMessagesQuery')]);
    const store = state.scopedSpaceQueryStore, key = `messages:${spaceId}:${channelId}`;
    for (let round = 0; round < 20 && store.getState().entries[key].nextCursor !== null; round++) {
      await query.loadOlderScopedChannelMessages(store, spaceId, channelId);
    }
    if (store.getState().entries[key].messages.length !== 600) throw new Error('600-message setup failed');
  }, { spaceId: previewIds.space('crowd-large-space'), channelId: previewIds.channel('crowd-large-space', 'general') });
  await page.waitForTimeout(2500);
  if (!scrollOnly) await profile('idle', () => page.waitForTimeout(2500));
  await page.locator('.hub-scope-shell .hub-scope-timeline.hub-part-viewport:visible').first().hover();
  await profile('scroll', async () => {
    for (const delta of [...Array(12).fill(-800), ...Array(12).fill(800)]) {
      await page.mouse.wheel(0, delta); await page.waitForTimeout(100);
    }
  });
  if (!scrollOnly) {
  const input = page.locator('.hub-scope-shell .hub-scope-space-composer textarea:visible').first();
  await input.fill('');
  await profile('typing', () => input.pressSequentially(
    'A bounded typing workload checks updates without sending any message.', { delay: 35 }));
  await input.fill('');
  async function travel(space, channel, title) {
    await page.evaluate((route) => window.__HUB_PREVIEW__.navigate(route), route(space, channel));
    await page.locator('.hub-scope-shell [data-scope="channel-header"][data-part="title"]:visible')
      .filter({ hasText: title }).first().waitFor({ state: 'visible' });
    await page.waitForTimeout(800);
  }
  await travel('tokyo', 'general', 'general');
  await profile('channel-travel', async () => {
    for (let index = 0; index < 3; index++) {
      await travel('tokyo', 'trip-planning', 'trip-planning'); await travel('tokyo', 'general', 'general');
    }
  });
  await profile('space-travel', async () => {
    for (let index = 0; index < 3; index++) {
      await travel('istanbul', 'genel', 'genel'); await travel('tokyo', 'general', 'general');
    }
  });
  }
  await writeFile(path.join(out, 'report.json'), JSON.stringify({ servedCommit:
    arg('--source-hash', '7acb3abb8f57b6244367a0e0c98a8b273365ea77'), viewport: `${width}x${height}`, look,
    concurrentHourSession: true, numericOnlyObserverMetrics: true,
    retained: 'No DOM, MutationRecord or fiber references; CPU profiles contain engine call frames only.',
    errors, results }, null, 2) + '\n');
} finally { await context.close(); await browser.close(); }
