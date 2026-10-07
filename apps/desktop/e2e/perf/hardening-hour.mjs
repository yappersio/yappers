// Real elapsed session; no accelerated clock, backend writes or retained DOM handles.
import { chromium } from 'playwright-core';
import { mkdir, writeFile } from 'node:fs/promises';
import { execFileSync } from 'node:child_process';
import { performance } from 'node:perf_hooks';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { previewIds } from '../preview/index.mjs';
import { processMemory, summarizeProcesses, heapSnapshotSummary } from
  '../../../../docs/design/perf/scripts/lib.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const desktop = path.resolve(here, '../..');
const argument = (key, fallback) => {
  const index = process.argv.indexOf(key);
  return index < 0 ? fallback : process.argv[index + 1];
};
const port = Number(argument('--port', '5175'));
const minutes = Number(argument('--minutes', '60'));
if (!Number.isFinite(minutes) || minutes < 1) throw new Error('Duration must be real positive minutes');
const label = argument('--label', 'before');
const out = path.resolve(desktop, 'e2e/preview/out/hardening-2026-10-08', `hour-${label}`);
const profilePath = path.resolve(desktop, '.ui-local/perf-profiles', `hour-${label}-${Date.now()}`);
await mkdir(out, { recursive: true });
const sourceHash = argument('--source-hash', execFileSync('git', ['rev-parse', 'HEAD'],
  { cwd: desktop, encoding: 'utf8' }).trim());
const context = await chromium.launchPersistentContext(profilePath, {
  channel: 'msedge', headless: true, viewport: { width: 1440, height: 900 },
  deviceScaleFactor: 1, locale: 'en-US',
  args: ['--enable-precise-memory-info', '--js-flags=--expose-gc'],
});
await context.routeWebSocket(/.*/, () => undefined);
await context.addInitScript(() => performance.setResourceTimingBufferSize(10000));
const page = context.pages()[0] ?? await context.newPage();
page.setDefaultTimeout(15000);
const errors = [], rows = [];
let cycles = 0, started = 0, activeMs = 0, completed = false;
page.on('pageerror', (error) => { if (errors.length < 100) errors.push(error.message); });
const client = await context.newCDPSession(page);
await client.send('Performance.enable');
const looks = ['sky-light', 'sky-dark', 'night-dark', 'lens-light', 'lens-dark',
  'horizon-dark', 'pixel-light', 'pixel-dark', 'relay-dark'];
const channel = (space, name) => `/spaces/${previewIds.space(space)}/channels/${
  previewIds.channel(space, name)}`;
const large = { spaceId: previewIds.space('crowd-large-space'),
  channelId: previewIds.channel('crowd-large-space', 'general') };

async function navigate(route, settle = 450) {
  await page.evaluate((value) => window.__HUB_PREVIEW__.navigate(value), route);
  await page.waitForTimeout(settle);
}
async function cycle() {
  await navigate(channel('crowd-large-space', 'general'));
  const list = page.locator('.hub-scope-shell .hub-scope-timeline.hub-part-viewport:visible').first();
  await list.hover();
  for (const delta of [...Array(6).fill(-900), ...Array(6).fill(900)]) {
    await page.mouse.wheel(0, delta);
    await page.waitForTimeout(60);
  }
  const input = page.locator('.hub-scope-shell .hub-scope-space-composer textarea:visible').first();
  await input.fill('');
  await input.pressSequentially('Heavy preview session unsent draft.', { delay: 12 });
  await input.fill('');
  await navigate(channel('tokyo', 'general'));
  await navigate(channel('tokyo', 'trip-planning'));
  // Supported keyboard navigation works even when a long Horizon arc puts a target far away.
  for (const key of ['Control+Alt+ArrowDown', 'Control+Alt+ArrowUp']) {
    const previous = await page.locator('[data-switcher-item][aria-current="page"]').first()
      .getAttribute('data-switcher-item');
    await page.keyboard.press(key);
    await page.waitForFunction((held) => document.querySelector(
      '[data-switcher-item][aria-current="page"]')?.getAttribute('data-switcher-item') !== held, previous);
    await page.waitForTimeout(1000);
  }
  await page.keyboard.press('Control+k');
  const command = page.locator('[data-scope="command"] input:visible').first();
  await command.waitFor({ state: 'visible' });
  await command.pressSequentially('Tokyo', { delay: 20 });
  await page.keyboard.press('Escape');
  await page.waitForTimeout(200);
  await page.keyboard.press('Control+/');
  await page.waitForTimeout(250);
  await page.keyboard.press('Tab');
  await page.keyboard.press('Escape');
  await page.waitForTimeout(200);
  await navigate('/settings/appearance');
  if (cycles % 3 === 0) {
    await page.evaluate((look) => window.__HUB_PREVIEW__.setLook(look),
      looks[Math.floor(cycles / 3) % looks.length]);
  }
  await navigate('/home');
}
async function sample(final = false) {
  await navigate('/home');
  await page.evaluate(() => window.__HUB_PREVIEW__.setLook('sky-light'));
  await page.waitForTimeout(500);
  const raw = await client.send('Performance.getMetrics');
  await client.send('HeapProfiler.collectGarbage');
  const [retained, dom, inventory, processes] = await Promise.all([
    client.send('Performance.getMetrics'), client.send('Memory.getDOMCounters'),
    page.evaluate(() => ({
      currentLook: [...document.documentElement.classList].find((value) => value.startsWith('hub-look-')),
      renderedElements: document.querySelectorAll('*').length,
      canvases: [...document.querySelectorAll('canvas')].map((node) => ({
        width: node.width, height: node.height, bytes: node.width * node.height * 4,
      })), animations: document.getAnimations().length,
      profile: window.__HUB_REACT_PROFILE__.read().scopes,
      profileEvents: window.__HUB_REACT_PROFILE__.read().events.length,
    })), processMemory(profilePath),
  ]);
  const values = (response) => Object.fromEntries(response.metrics.map((entry) => [entry.name, entry.value]));
  const row = { elapsedMs: performance.now() - started, cycles, activeMs, final,
    raw: values(raw), retained: values(retained), dom, inventory,
    processes: summarizeProcesses(processes) };
  rows.push(row);
  await writeFile(path.join(out, 'report.json'), JSON.stringify({
    sourceHash, label, port, requestedMinutes: minutes, realElapsedMs: row.elapsedMs,
    completed, cycles, activeMs, errors, profile: { viewport: '1440x900', dpr: 1,
      browser: 'headless Edge', source: 'immutable frontend snapshot', gc: 'native CDP once per sample',
      checkpoint: 'Home / Sky light', concurrentQA: true }, rows,
  }, null, 2) + '\n');
  await page.screenshot({ path: path.join(out, `checkpoint-${String(rows.length).padStart(2, '0')}.png`) });
  console.log(`sample ${label} ${(row.elapsedMs / 60000).toFixed(2)}min ${cycles}cycles ` +
    `${(row.retained.JSHeapUsedSize / 1048576).toFixed(2)}MiB ${dom.nodes}nodes ${dom.jsEventListeners}listeners`);
}

try {
  const query = new URLSearchParams({ scenario: 'shell-switcher-many', look: 'sky-light',
    locale: 'en', route: channel('crowd-large-space', 'general'), quality: 'full', run: 'none' });
  await page.goto(`http://127.0.0.1:${port}/?${query}`);
  await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready && window.__HUB_REACT_PROFILE__);
  await page.evaluate(() => window.__HUB_PREVIEW__.ready);
  await page.evaluate(() => document.fonts.ready);
  await page.waitForTimeout(2500);
  const loaded = await page.evaluate(async ({ spaceId, channelId }) => {
    const resources = performance.getEntriesByType('resource');
    const module = (name) => {
      const found = resources.find((entry) => entry.name.includes(`/scopedSpaces/${name}.ts`));
      if (!found) throw new Error(`Missing already-loaded query module ${name}`);
      return import(found.name);
    };
    const [state, query] = await Promise.all([module('scopedSpaceQueryStore'), module('scopedChannelMessagesQuery')]);
    const store = state.scopedSpaceQueryStore, key = `messages:${spaceId}:${channelId}`;
    for (let page = 0; page < 20; page += 1) {
      const entry = store.getState().entries[key];
      if (!entry || entry.kind !== 'messages') throw new Error('Long message query missing');
      if (entry.nextCursor === null) break;
      await query.loadOlderScopedChannelMessages(store, spaceId, channelId);
    }
    return store.getState().entries[key].messages.length;
  }, large);
  if (loaded !== 600) throw new Error(`Expected600canonicalmessages, loaded ${loaded}`);
  started = performance.now();
  await sample();
  const early = await heapSnapshotSummary(client);
  await writeFile(path.join(out, 'heap-early.json'), JSON.stringify(early, null, 2) + '\n');
  let nextSample = 60000;
  while (performance.now() - started < minutes * 60000) {
    const began = performance.now();
    await cycle();
    activeMs += performance.now() - began;
    cycles += 1;
    if (performance.now() - started >= nextSample) {
      await sample();
      nextSample += 60000;
    }
  }
  completed = true;
  await sample(true);
  const late = await heapSnapshotSummary(client);
  await writeFile(path.join(out, 'heap-late.json'), JSON.stringify(late, null, 2) + '\n');
} catch (error) {
  errors.push(error.message);
  await writeFile(path.join(out, 'failure.json'), JSON.stringify({ sourceHash, cycles,
    elapsedMs: started ? performance.now() - started : 0, error: error.stack }, null, 2));
  await page.screenshot({ path: path.join(out, 'failure.png') }).catch(() => {});
  throw error;
} finally { await context.close(); }
