// Production React, warmed workload, real 60-minute elapsed time, owned browser/profile only.
import { chromium } from 'playwright-core';
import { mkdir, writeFile } from 'node:fs/promises';
import { execFileSync } from 'node:child_process';
import { performance } from 'node:perf_hooks';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { previewIds } from '../preview/index.mjs';
import { processMemory, summarizeProcesses } from '../../../../docs/design/perf/scripts/lib.mjs';
import { installMemoryResourceCounters } from './memory-resources.mjs';
import { captureHeap, listenerInventory } from './memory-snapshot.mjs';
import { assessPlateau, PLATEAU_LIMITS } from './plateau-summary.mjs';
import { stopInspectorNetworkRecording } from './inspector-network.mjs';
import { captureNativeMemoryDump } from './native-memory-dump.mjs';

const desktop = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const argument = (key, fallback) => {
  const index = process.argv.indexOf(key);
  return index < 0 ? fallback : process.argv[index + 1];
};
const port = Number(argument('--port', '5191')), minutes = Number(argument('--minutes', '60'));
const label = argument('--label', 'production-before');
const networkRecorder = argument('--network-recorder', 'on');
const extendedWarmupMinutes = Number(argument('--warmup-minutes', '0'));
if (!Number.isFinite(extendedWarmupMinutes) || extendedWarmupMinutes < 0) throw new Error('Nonnegative warm-up minutes required');
const nativeSampling = { requested: process.argv.includes('--native-sampling'), enabled: false };
const memoryInfra = { requested: process.argv.includes('--memory-infra'), available: true };
if (!['on', 'off'].includes(networkRecorder)) throw new Error('Network recorder must be on or off');
if (!Number.isFinite(minutes) || minutes < 1) throw new Error('Positive real minutes required');
const out = path.resolve(desktop, 'e2e/preview/out/memory-plateau-2026-10-10', label);
const profile = path.resolve(desktop, '.ui-local/perf-profiles', `plateau-${label}-${Date.now()}`);
await mkdir(out, { recursive: true });
const sourceHash = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: desktop, encoding: 'utf8' }).trim();
const context = await chromium.launchPersistentContext(profile, {
  channel: 'msedge', headless: true, viewport: { width: 1440, height: 900 },
  deviceScaleFactor: 1, locale: 'en-US',
  args: ['--enable-precise-memory-info', '--js-flags=--expose-gc'],
});
await context.addInitScript(installMemoryResourceCounters);
const page = context.pages()[0] ?? await context.newPage();
page.setDefaultTimeout(20000);
const client = await context.newCDPSession(page);
await client.send('Performance.enable');
await client.send('HeapProfiler.enable');
const errors = [], rows = [], warmup = [];
page.on('pageerror', error => { if (errors.length < 100) errors.push(error.message); });
let started = 0, cycles = 0, activeMs = 0, completed = false;
let networkRecording = { enabled: networkRecorder === 'on' };
let phase = 'measured', extendedWarmup = null;
const looks = ['sky-light', 'sky-dark', 'night-dark', 'lens-light', 'lens-dark',
  'horizon-dark', 'pixel-light', 'pixel-dark', 'relay-dark'];
const channel = (space, name) => `/spaces/${previewIds.space(space)}/channels/${previewIds.channel(space, name)}`;
const large = { spaceId: previewIds.space('crowd-large-space'),
  channelId: previewIds.channel('crowd-large-space', 'general') };

async function navigate(route, settle = 450) {
  await page.evaluate(value => window.__HUB_PREVIEW__.navigate(value), route);
  await page.waitForTimeout(settle);
}
async function cycle(look) {
  await navigate(channel('crowd-large-space', 'general'));
  const list = page.locator('.hub-scope-shell .hub-scope-timeline.hub-part-viewport:visible').first();
  await list.hover();
  for (const delta of [...Array(6).fill(-900), ...Array(6).fill(900)]) {
    await page.mouse.wheel(0, delta); await page.waitForTimeout(60);
  }
  const input = page.locator('.hub-scope-shell .hub-scope-space-composer textarea:visible').first();
  await input.fill('');
  await input.pressSequentially('Heavy preview session unsent draft.', { delay: 12 });
  await input.fill('');
  await navigate(channel('tokyo', 'general'));
  await navigate(channel('tokyo', 'trip-planning'));
  for (const key of ['Control+Alt+ArrowDown', 'Control+Alt+ArrowUp']) {
    const previous = await page.locator('[data-switcher-item][aria-current="page"]').first()
      .getAttribute('data-switcher-item');
    await page.keyboard.press(key);
    await page.waitForFunction(held => document.querySelector('[data-switcher-item][aria-current="page"]')
      ?.getAttribute('data-switcher-item') !== held, previous);
    await page.waitForTimeout(1000);
  }
  await page.keyboard.press('Control+k');
  await page.locator('[data-scope="command"] input:visible').first().pressSequentially('Tokyo', { delay: 20 });
  await page.keyboard.press('Escape'); await page.waitForTimeout(200);
  await page.keyboard.press('Control+/'); await page.waitForTimeout(250);
  await page.keyboard.press('Tab'); await page.keyboard.press('Escape'); await page.waitForTimeout(200);
  await navigate('/settings/appearance');
  if (look) await page.evaluate(value => window.__HUB_PREVIEW__.setLook(value), look);
  await navigate('/home');
}
async function checkpoint(final = false) {
  // A checkpoint has a neutral pointer/focus state, so hover prefetch is not sampled as steady state.
  await page.mouse.move(0, 0);
  await page.evaluate(() => { if (document.activeElement instanceof HTMLElement) document.activeElement.blur(); });
  await navigate('/home');
  await page.evaluate(() => window.__HUB_PREVIEW__.setLook('sky-light'));
  await page.evaluate(() => document.fonts.ready);
  await page.waitForTimeout(2000);
  const settleStarted = performance.now();
  await page.evaluate(async () => {
    const started = performance.now();
    let quietSince = started;
    while (performance.now() - started < 30000) {
      const pending = window.__HUB_MEMORY_RESOURCES__.read().pendingDrawWork;
      // Deferred idle jobs are not active raster work; normal animation can keep
      // a job pending indefinitely. Observe them without forcing it to execute.
      if (pending.imageDecodes !== 0 || pending.imageBitmaps !== 0) quietSince = performance.now();
      else if (performance.now() - quietSince >= 1000) return;
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    throw new Error('Draw work did not settle at the memory checkpoint');
  });
  const drawSettleMs = performance.now() - settleStarted;
  const listeners = await listenerInventory(client);
  await client.send('HeapProfiler.collectGarbage');
  await client.send('HeapProfiler.collectGarbage');
  const [metrics, dom, processes] = await Promise.all([
    client.send('Performance.getMetrics'), client.send('Memory.getDOMCounters'), processMemory(profile),
  ]);
  const index = rows.length;
  const sampleOut = phase === 'warmup' ? path.join(out, 'warmup') : out;
  const filename = (index % 10 === 0 || final) ? path.join(sampleOut, `checkpoint-${index}.heapsnapshot`) : null;
  const heap = await captureHeap(client, filename);
  let nativeAllocationBytes = null;
  if (nativeSampling.enabled && filename) {
    const allocation = await client.send('Memory.getSamplingProfile');
    await writeFile(path.join(sampleOut, `checkpoint-${index}.native.json`), JSON.stringify(allocation));
    nativeAllocationBytes = allocation.profile.samples.reduce((sum, sample) => sum + sample.total, 0);
  }
  const [inventory, targets] = await Promise.all([
    page.evaluate(() => ({ ...window.__HUB_PREVIEW__.memoryInventory(),
      resources: window.__HUB_MEMORY_RESOURCES__.read(), renderedElements: document.querySelectorAll('*').length,
      portalContainers: document.querySelectorAll('[data-floating-ui-portal]').length,
      emptyPortalContainers: [...document.querySelectorAll('[data-floating-ui-portal]')]
        .filter(node => node.childElementCount === 0).length,
      currentLook: [...document.documentElement.classList].find(value => value.startsWith('hub-look-')),
      animations: document.getAnimations().length, measures: performance.getEntriesByType('measure').length,
      mockStartupOrderEntries: window.__HUB_TEST__?.startupOrder().length ?? 0,
    })), client.send('Target.getTargets'),
  ]);
  let nativeDump = null;
  if (memoryInfra.requested && memoryInfra.available && filename) {
    try { nativeDump = await captureNativeMemoryDump(client, path.join(sampleOut, `checkpoint-${index}.trace.json`)); }
    catch (error) {
      memoryInfra.available = false; memoryInfra.failure = error.message;
      console.log(`Memory-infra capture unavailable: ${error.message}`);
    }
  }
  const row = { index, phase, elapsedMs: performance.now() - started, cycles, activeMs, drawSettleMs, nativeAllocationBytes, nativeDump, final,
    retained: Object.fromEntries(metrics.metrics.map(metric => [metric.name, metric.value])),
    dom, heap, listeners, inventory, processes: summarizeProcesses(processes),
    workerTargets: targets.targetInfos.filter(target => target.type.includes('worker'))
      .map(target => ({ type: target.type, url: target.url })),
  };
  rows.push(row);
  const acceptance = assessPlateau(rows, completed && row.elapsedMs >= 3600000 && errors.length === 0);
  await writeFile(path.join(sampleOut, 'report.json'), JSON.stringify({
    sourceHash, label, requestedMinutes: minutes, completed, realElapsedMs: row.elapsedMs,
    cycles, activeMs, errors, warmup, extendedWarmup, limits: PLATEAU_LIMITS, acceptance,
    configuration: { productionReact: true, HMR: false, viewport: '1440x900', dpr: 1,
      browser: 'headless Edge', mockIPC: true, clock: 'live', gc: 'two native collections before every full snapshot',
      networkRecording,
      phase, nativeSampling, memoryInfra,
      checkpoint: 'Neutral pointer/blur, Home / Sky light, look/fonts ready, 2 s then no active decode/bitmap for 1 s; deferred idle observed',
      metricOrder: 'Heap/native counters and renderer process memory after double GC, before full ownership snapshot/trace',
      snapshotPolicy: 'Every checkpoint counted; full graph saved at N=0,10,20,... and final',
      instrumentation: 'Numeric/weak page counters; all listener remote handles released before snapshot',
      concurrentOwnQA: false }, rows,
  }, null, 2) + '\n');
  await page.screenshot({ path: path.join(sampleOut, `checkpoint-${index}.png`) });
  console.log(`${phase} checkpoint ${index} ${(row.elapsedMs / 60000).toFixed(2)}min ${cycles}cycles ` +
    `${(row.retained.JSHeapUsedSize / 1048576).toFixed(2)}MiB heap ${row.processes.rendererMb}MiB renderer ` +
    `${dom.nodes}nodes ${dom.jsEventListeners}listeners ${heap.detachedTotal}detached ` +
    `${inventory.resources.objectUrls.active}URLs`);
}

try {
  if (nativeSampling.requested) {
    try {
      await client.send('Memory.startSampling', { samplingInterval: 65536, suppressRandomness: true });
      nativeSampling.enabled = true;
    } catch (error) {
      nativeSampling.failure = error.message;
      console.log(`Native allocation sampler unavailable: ${error.message}`);
    }
  }
  if (networkRecorder === 'off') {
    networkRecording = { enabled: false, ...await stopInspectorNetworkRecording(page) };
  }
  const params = new URLSearchParams({ scenario: 'shell-switcher-many', route: channel('crowd-large-space', 'general'),
    look: 'sky-light', locale: 'en', quality: 'full', clock: 'live', run: 'none' });
  await page.goto(`http://127.0.0.1:${port}/?${params}`);
  await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
  await page.evaluate(() => window.__HUB_PREVIEW__.ready);
  const production = await page.evaluate(() => window.__HUB_PREVIEW__.memoryInventory().production &&
    !window.__HUB_REACT_PROFILE__ && !performance.getEntriesByType('resource').some(entry => entry.name.includes('/@vite/client')));
  if (!production) throw new Error('Requires production React preview build without HMR/profiler');
  await page.locator('.hub-scope-shell .hub-scope-space-composer textarea:visible').first()
    .waitFor({ state: 'visible' });
  const loaded = await page.evaluate(({ spaceId, channelId }) =>
    window.__HUB_PREVIEW__.loadSoakMessages(spaceId, channelId), large);
  if (loaded !== 600) throw new Error(`Expected 600 canonical messages, loaded ${loaded}`);
  for (const look of looks) {
    await page.evaluate(value => window.__HUB_PREVIEW__.setLook(value), look);
    for (let round = 0; round < 3; round++) await cycle();
    warmup.push({ look, cycles: 3 }); console.log(`warm-up ${look}: all routes, scroll, draft, switcher, overlays`);
  }
  if (networkRecorder === 'off') {
    networkRecording = { enabled: false, ...await stopInspectorNetworkRecording(page) };
  }
  if (extendedWarmupMinutes > 0) {
    phase = 'warmup';
    await mkdir(path.join(out, 'warmup'), { recursive: true });
    started = performance.now();
    await checkpoint();
    let nextWarmupCheckpoint = 60000;
    while (performance.now() - started < extendedWarmupMinutes * 60000) {
      await cycle(cycles % 3 === 0 ? looks[Math.floor(cycles / 3) % looks.length] : null);
      cycles++;
      if (performance.now() - started >= nextWarmupCheckpoint) {
        await checkpoint(); nextWarmupCheckpoint += 60000;
      }
    }
    extendedWarmup = { requestedMinutes: extendedWarmupMinutes, realElapsedMs: performance.now() - started, cycles };
    await checkpoint(true);
    rows.length = 0; cycles = 0; activeMs = 0; phase = 'measured';
  }
  started = performance.now();
  await checkpoint();
  let next = 60000;
  while (performance.now() - started < minutes * 60000) {
    const began = performance.now();
    await cycle(cycles % 3 === 0 ? looks[Math.floor(cycles / 3) % looks.length] : null);
    activeMs += performance.now() - began; cycles++;
    if (performance.now() - started >= next) { await checkpoint(); next += 60000; }
  }
  completed = true;
  await checkpoint(true);
} catch (error) {
  errors.push(error.message);
  await writeFile(path.join(out, 'failure.json'), JSON.stringify({ sourceHash, cycles,
    elapsedMs: started ? performance.now() - started : 0, error: error.stack }, null, 2));
  await page.screenshot({ path: path.join(out, 'failure.png') }).catch(() => undefined);
  throw error;
} finally {
  if (nativeSampling.enabled) await client.send('Memory.stopSampling').catch(() => undefined);
  await context.close();
}
