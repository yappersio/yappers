// Bounded before/after workload. Explicit preview Profiler is required; no product source edits.
// node e2e/perf/hardening.mjs --port 5175 --out hardening-2026-10-08/before
import { chromium } from 'playwright-core';
import { mkdir, writeFile } from 'node:fs/promises';
import { execFileSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { previewIds } from '../preview/index.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const arg = (key, fallback) => {
  const index = process.argv.indexOf(key);
  return index < 0 ? fallback : process.argv[index + 1];
};
const port = Number(arg('--port', '5175')), cpu = Number(arg('--cpu', '1'));
const out = path.resolve(here, 'out', arg('--out', 'hardening-2026-10-08/before'));
const looks = arg('--look', 'sky-light,lens-light').split(',');
const viewports = arg('--viewport', '1440x900,1060x720').split(',').map((value) => {
  const [width, height] = value.split('x').map(Number); return { width, height };
});
const channel = (space, name) => `/spaces/${previewIds.space(space)}/channels/${previewIds.channel(space, name)}`;
const large = { spaceId: previewIds.space('crowd-large-space'),
  channelId: previewIds.channel('crowd-large-space', 'general') };
await mkdir(out, { recursive: true });
const source = { servedCommit: arg('--source-hash', null),
  head: execFileSync('git', ['rev-parse', 'HEAD'], { cwd: here, encoding: 'utf8' }).trim(),
  modified: execFileSync('git', ['diff', '--name-only'], { cwd: here, encoding: 'utf8' }).trim().split('\n') };
const browser = await chromium.launch({ channel: 'msedge', headless: true });
const rows = [];
async function metrics(client) {
  const [performance, dom] = await Promise.all([
    client.send('Performance.getMetrics'), client.send('Memory.getDOMCounters')]);
  return { performance: Object.fromEntries(performance.metrics.map((metric) => [metric.name, metric.value])), dom };
}
async function phase(page, client, name, action) {
  await page.evaluate(() => {
    window.__HUB_REACT_PROFILE__.reset();
    window.__PERF_WORKLOAD__ = { longTasks: [], frames: [], last: null, active: true };
    const held = window.__PERF_WORKLOAD__;
    held.observer = new PerformanceObserver((list) => {
      for (const entry of list.getEntries()) held.longTasks.push({ start: entry.startTime, duration: entry.duration });
    });
    held.observer.observe({ type: 'longtask' });
    function frame(now) {
      if (!held.active) return;
      if (held.last !== null) held.frames.push(now - held.last);
      held.last = now;
      held.raf = requestAnimationFrame(frame);
    }
    held.raf = requestAnimationFrame(frame);
  });
  const before = await metrics(client), started = Date.now();
  await action();
  await page.waitForTimeout(250);
  const after = await metrics(client);
  const data = await page.evaluate(() => {
    const held = window.__PERF_WORKLOAD__;
    held.active = false;
    cancelAnimationFrame(held.raf);
    held.observer.disconnect();
    return { profile: window.__HUB_REACT_PROFILE__.read(), frames: held.frames, longTasks: held.longTasks,
      mountedTimelineItems: document.querySelectorAll('.hub-scope-shell .hub-scope-timeline.hub-part-item').length };
  });
  const delta = Object.fromEntries(['TaskDuration', 'ScriptDuration', 'LayoutDuration', 'RecalcStyleDuration',
    'LayoutCount', 'RecalcStyleCount'].map((key) => [key,
      (after.performance[key] ?? 0) - (before.performance[key] ?? 0)]));
  return { name, wallMs: Date.now() - started, ...data, before, after, delta };
}
try {
  for (const look of looks) for (const viewport of viewports) {
    const context = await browser.newContext({ viewport, locale: 'en-US', deviceScaleFactor: 1 });
    const page = await context.newPage(), errors = [], name = `${look}--${viewport.width}x${viewport.height}`;
    page.setDefaultTimeout(20000);
    await page.addInitScript(() => performance.setResourceTimingBufferSize(10000));
    page.on('pageerror', (error) => errors.push(error.message));
    const client = await context.newCDPSession(page);
    await client.send('Performance.enable');
    await client.send('Emulation.setCPUThrottlingRate', { rate: cpu });
    try {
      const query = new URLSearchParams({ scenario: 'shell-switcher-many', look, locale: 'en',
        route: channel('crowd-large-space', 'general'), quality: 'full', run: 'none' });
      await page.goto(`http://127.0.0.1:${port}/?${query}`);
      await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready && window.__HUB_REACT_PROFILE__);
      await page.evaluate(() => window.__HUB_PREVIEW__.ready);
      await page.evaluate(() => document.fonts.ready);
      await page.waitForTimeout(2500);
      const loaded = await page.evaluate(async ({ spaceId, channelId }) => {
        const resources = performance.getEntriesByType('resource');
        function find(filename) {
          const resource = resources.find((entry) => entry.name.includes(`/scopedSpaces/${filename}.ts`));
          if (!resource) throw new Error(`Required already-loaded module missing: ${filename}`);
          return import(resource.name);
        }
        const [state, query] = await Promise.all([find('scopedSpaceQueryStore'), find('scopedChannelMessagesQuery')]);
        const store = state.scopedSpaceQueryStore, key = `messages:${spaceId}:${channelId}`;
        for (let round = 0; round < 20; round++) {
          const entry = store.getState().entries[key];
          if (!entry || entry.kind !== 'messages') throw new Error('Crowd messages unavailable');
          if (entry.nextCursor === null) break;
          await query.loadOlderScopedChannelMessages(store, spaceId, channelId);
        }
        const entry = store.getState().entries[key];
        return { messages: entry.messages.length, cursor: entry.nextCursor };
      }, large);
      if (loaded.messages !== 600 || loaded.cursor !== null) throw new Error('Long timeline setup incomplete');
      await page.waitForTimeout(1000);
      const phases = [];
      phases.push(await phase(page, client, 'idle', () => page.waitForTimeout(2500)));
      const viewportNode = page.locator('.hub-scope-shell .hub-scope-timeline.hub-part-viewport:visible').first();
      await viewportNode.hover();
      phases.push(await phase(page, client, 'scroll-600', async () => {
        for (const delta of [...Array(12).fill(-800), ...Array(12).fill(800)]) {
          await page.mouse.wheel(0, delta); await page.waitForTimeout(100);
        }
      }));
      const input = page.locator('.hub-scope-shell .hub-scope-space-composer textarea:visible').first();
      await input.fill('');
      await input.focus();
      phases.push(await phase(page, client, 'type-unsent', () => input.pressSequentially(
        'A bounded typing workload checks updates without sending any message.', { delay: 35 })));
      await input.fill('');
      async function travel(space, target, title) {
        await page.evaluate((route) => window.__HUB_PREVIEW__.navigate(route), channel(space, target));
        await page.locator('.hub-scope-shell [data-scope="channel-header"][data-part="title"]:visible')
          .filter({ hasText: title }).first().waitFor({ state: 'visible' });
        await page.waitForTimeout(800);
      }
      await travel('tokyo', 'general', 'general');
      phases.push(await phase(page, client, 'channel-changes', async () => {
        for (let round = 0; round < 3; round++) {
          await travel('tokyo', 'trip-planning', 'trip-planning');
          await travel('tokyo', 'general', 'general');
        }
      }));
      phases.push(await phase(page, client, 'space-changes', async () => {
        for (let round = 0; round < 3; round++) {
          await travel('istanbul', 'genel', 'genel');
          await travel('tokyo', 'general', 'general');
        }
      }));
      await page.screenshot({ path: path.join(out, `${name}.png`) });
      rows.push({ name, look, viewport, loaded, errors, phases });
      await writeFile(path.join(out, `${name}.json`), JSON.stringify(rows.at(-1), null, 2) + '\n');
      await writeFile(path.join(out, 'report.json'), JSON.stringify({ source, cpu, scale: 1,
        concurrentHostLoad: 'Parent runs a separate one-hour baseline memory session concurrently; timing is not an isolated hardware benchmark.',
        protocol: '600 canonical crowd messages;24wheel actions;unsent69characters;6channel+6Space changes;idle control;real timers',
        caveat: 'React DEV preview costs and concurrent host load; rAF percentiles are not hardware frame guarantees.',
        rows }, null, 2) + '\n');
      console.log(`DONE ${name}: ${phases.map((row) => `${row.name} ${row.profile.scopes.desktop?.commits ?? 0} commits`).join(', ')}`);
    } finally { await context.close(); }
  }
} finally { await browser.close(); }
