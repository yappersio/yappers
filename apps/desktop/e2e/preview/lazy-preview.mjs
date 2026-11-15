// Read-only preview evidence: node e2e/preview/lazy-preview.mjs --port 5174 --part all
// Run only against a frozen source tree. Never freezes motion/timers or creates baselines.
import { chromium } from 'playwright-core';
import { mkdir, writeFile } from 'node:fs/promises';
import { execFileSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const LAZY_LOOKS = ['sky-light', 'sky-dark', 'night-dark', 'lens-light', 'lens-dark',
  'horizon-dark', 'pixel-light', 'pixel-dark', 'relay-dark'];

export function classifyLazyStartup(snapshot, look) {
  const pack = look.split('-')[0], issues = [];
  const linked = snapshot.linkedStyles.map((link) => link.name).sort();
  if (JSON.stringify(linked) !== JSON.stringify(['completion', pack].sort())) {
    issues.push(`Initial full packs: ${linked.join(', ')}`);
  }
  if (snapshot.linkedStyles.some((link) => !link.sheetReady || !link.loaderReady)) {
    issues.push('Initial application rendered before linked CSS loader readiness');
  }
  const forbidden = snapshot.jsResources.filter((entry) =>
    (pack !== 'horizon' && /\/horizon\/decor\/contextDockMotion\.[cm]?[jt]sx?(?:\?|$)/iu.test(entry.name)) ||
    (pack !== 'pixel' && /\/pixel\/(?:decor\/(?:BuildingPicker|PixelSprite)|art\/(?:buildings|library|sprites))\.[cm]?[jt]sx?(?:\?|$)/iu.test(entry.name)));
  if (forbidden.length) issues.push(`Inactive heavy JS: ${forbidden.map((entry) => entry.name).join(', ')}`);
  return { revision: 2, issues,
    permittedMetadataAndLoaders: snapshot.jsResources.filter((entry) =>
      /\/(?:motionProfile|loadDockMotion|loadBuildingPicker)\.[cm]?[jt]sx?(?:\?|$)/iu.test(entry.name))
      .map((entry) => entry.name),
    rule: 'Shared motion token objects and lazy-loader stubs allowed; inactive heavy implementation modules forbidden.' };
}

export async function reassessLazyReport(filename) {
  const { readFile } = await import('node:fs/promises');
  const data = JSON.parse(await readFile(filename, 'utf8'));
  for (const row of data.records.filter((record) => record.kind === 'start')) {
    row.originalClassificationRevision ??= 1;
    row.originalIssues ??= [...row.issues];
    row.classification = classifyLazyStartup(row.after, row.look);
    row.issues = [...row.issues.filter((issue) => !issue.startsWith('Inactive heavy JS:')),
      ...row.classification.issues.filter((issue) => issue.startsWith('Inactive heavy JS:'))];
    row.pass = row.issues.length === 0;
  }
  data.classificationCorrection = { fromRevision: 1, toRevision: 2,
    reason: 'Original regex counted static motion profiles and lazy-loader stubs as heavy implementations. ' +
      'Source exports were inspected; inactive actual implementation modules remain forbidden. ' +
      'Full resource URLs and original issues are retained; no browser measurements are regenerated.' };
  data.passed = data.records.filter((row) => row.pass).length;
  data.total = data.records.length;
  data.pass = data.records.every((row) => row.pass);
  await writeFile(filename, JSON.stringify(data, null, 2) + '\n');
  return data;
}

export function probeLazyResources() {
  const encoder = new TextEncoder(), serialized = [], visited = new Set(), sheets = [], errors = [];
  let recursiveRuleCount = 0;
  function read(sheet) {
    if (visited.has(sheet)) return;
    visited.add(sheet);
    try {
      serialized.push([...sheet.cssRules].map((rule) => rule.cssText).join('\n'));
      function count(rules) {
        for (const rule of rules) {
          recursiveRuleCount++;
          if (rule.styleSheet) read(rule.styleSheet);
          else if (rule.cssRules) count(rule.cssRules);
        }
      }
      count(sheet.cssRules);
    } catch (error) { errors.push({ href: sheet.href, message: String(error) }); }
  }
  for (const sheet of document.styleSheets) {
    const node = sheet.ownerNode;
    let text = '', topLevelRules = 0;
    try { topLevelRules = sheet.cssRules.length;
      text = [...sheet.cssRules].map((rule) => rule.cssText).join('\n'); } catch {}
    sheets.push({ href: sheet.href, name: node?.getAttribute('data-vite-dev-id') ?? sheet.href ?? '',
      hubStyles: node?.getAttribute('data-hub-styles'), disabled: sheet.disabled,
      serializedBytes: encoder.encode(text).byteLength, topLevelRules,
      sourceTextBytes: encoder.encode(node?.textContent ?? '').byteLength });
    read(sheet);
  }
  const text = serialized.join('\n');
  const resources = performance.getEntriesByType('resource');
  const jsResources = resources.filter((entry) => entry.initiatorType === 'script' ||
    /\.(?:m?js|[cm]?tsx?|jsx)(?:\?|$)/u.test(entry.name)).map((entry) => ({ name: entry.name,
    initiatorType: entry.initiatorType, transferSize: entry.transferSize,
    decodedBodySize: entry.decodedBodySize, durationMs: entry.duration }));
  return { stylesheetCount: sheets.length, totalSheetsWithImports: visited.size, sheets,
    linkedStyles: [...document.querySelectorAll('link[data-hub-styles]')].map((node) => ({
      name: node.dataset.hubStyles, href: node.href, sheetReady: !!node.sheet,
      loaderReady: node.hasAttribute('data-hub-styles-ready') })),
    cssomSerializedBytes: encoder.encode(text).byteLength, recursiveRuleCount, errors,
    experienceStylesPresent: ['sky', 'night', 'lens', 'horizon', 'pixel', 'relay']
      .filter((name) => text.includes(`.hub-exp-${name}`)),
    jsResources, jsResourceCount: jsResources.length,
    jsTransferBytes: jsResources.reduce((sum, entry) => sum + entry.transferSize, 0),
    jsDecodedBytes: jsResources.reduce((sum, entry) => sum + entry.decodedBodySize, 0),
    resourceTimingEntryCount: resources.length, resourceTimingBufferSize: 10000 };
}

async function connectMonitor(page) {
  await page.evaluate(async () => {
    const resource = performance.getEntriesByType('resource').find((entry) =>
      /\/shared\/theme\/packRegistry\.ts(?:\?|$)/u.test(entry.name));
    if (!resource) throw new Error('Already-loaded packRegistry resource missing');
    const registry = await import(resource.name);
    if (typeof registry.isPackEssentialsReady !== 'function') {
      throw new Error('isPackEssentialsReady readiness getter missing');
    }
    window.__LAZY_EVIDENCE__ = { registry };
  });
}

async function beginSwitch(page, from, target) {
  return page.evaluate(({ from, target }) => {
    const test = window.__LAZY_EVIDENCE__, experience = target.split('-')[0];
    const generation = (test.generation ?? 0) + 1;
    test.generation = generation;
    test.frames = [];
    test.done = false;
    test.beforePreference = localStorage.getItem(`a.${localStorage.getItem('yappers.active-slot.v1')}.hub.appearance.v3`);
    const started = performance.now();
    function sample() {
      if (test.generation !== generation) return;
      const currentLook = [...document.documentElement.classList].find((value) =>
        value.startsWith('hub-look-'))?.slice(9);
      const link = document.querySelector(`link[data-hub-styles="${experience}"]`);
      test.frames.push({ elapsedMs: performance.now() - started, look: currentLook,
        sheetReady: !!link?.sheet, essentialsReady: test.registry.isPackEssentialsReady(experience),
        preferenceUnchanged: localStorage.getItem(`a.${localStorage.getItem('yappers.active-slot.v1')}.hub.appearance.v3`) === test.beforePreference });
      if (!test.done) requestAnimationFrame(sample);
    }
    sample();
    test.promise = window.__HUB_PREVIEW__.setLook(target).then(() => ({ error: null }),
      (error) => ({ error: String(error) })).then((outcome) => {
        test.done = true;
        sample();
        test.result = { from, target, elapsedMs: performance.now() - started, outcome,
          frames: test.frames, preference: localStorage.getItem(`a.${localStorage.getItem('yappers.active-slot.v1')}.hub.appearance.v3`) };
        return test.result;
      });
  }, { from, target });
}

async function finishSwitch(page) {
  await page.waitForFunction(() => window.__LAZY_EVIDENCE__?.done, undefined, { timeout: 20000 });
  return page.evaluate(() => window.__LAZY_EVIDENCE__.result);
}

function assessSwitch(row, requireApply = true) {
  const issues = [];
  if (row.frames.some((frame) => frame.look === row.target &&
      (!frame.sheetReady || !frame.essentialsReady))) issues.push('Target class applied before CSS/decor readiness');
  if (row.frames.some((frame) => !frame.essentialsReady &&
      (frame.look !== row.from || !frame.preferenceUnchanged))) issues.push('Old look/preferences lost during preparation');
  if (requireApply && row.frames.at(-1)?.look !== row.target) issues.push('Target look not applied');
  if (requireApply && row.outcome.error) issues.push(row.outcome.error);
  return issues;
}

export async function runLazyPreview({ port = 5174, out, part = 'all' }) {
  await mkdir(out, { recursive: true });
  const browser = await chromium.launch({ channel: 'msedge', headless: true });
  const records = [], source = { head: execFileSync('git', ['rev-parse', 'HEAD'],
    { encoding: 'utf8' }).trim(), modified: execFileSync('git', ['diff', '--name-only'],
    { encoding: 'utf8' }).trim().split('\n').filter(Boolean) };
  let writes = Promise.resolve();
  async function save(row) {
    row.pass = row.issues.length === 0;
    records.push(row);
    const completed = records.filter((record) => record.kind === 'transition' &&
      record.from !== record.target).map((record) => record.elapsedMs).sort((a, b) => a - b);
    const midpoint = Math.floor(completed.length / 2);
    const median = completed.length ? (completed.length % 2 ? completed[midpoint] :
      (completed[midpoint - 1] + completed[midpoint]) / 2) : null;
    const data = { source, profile: { browser: 'headless Edge', viewport: '1440x900', scale: 1,
      locale: 'en', quality: 'full', timers: 'real performance.now; normal animation', parallelContexts: 2,
      concurrentVerification: 'Parent reference/quality runners also active, each configured for two contexts; timings include contention.' },
      medianNonSelfTransitionMs: median, passed: records.filter((record) => record.pass).length,
      total: records.length, pass: records.every((record) => record.pass), records };
    writes = writes.then(() => writeFile(path.join(out, 'results.json'), JSON.stringify(data, null, 2) + '\n'));
    await writes;
    console.log(`${row.pass ? 'PASS' : 'FAIL'} ${row.name}`, row.issues);
  }
  async function open(look, route = '/home', scenario = 'default') {
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 },
      deviceScaleFactor: 1, locale: 'en-US', timezoneId: 'Europe/Istanbul' });
    const page = await context.newPage(), errors = [];
    page.setDefaultTimeout(20000);
    await page.addInitScript(() => performance.setResourceTimingBufferSize(10000));
    page.on('pageerror', (error) => errors.push(error.message));
    const query = new URLSearchParams({ scenario, route, look, locale: 'en', quality: 'full', run: 'none' });
    await page.goto(`http://127.0.0.1:${port}/?${query}`);
    await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
    await page.evaluate(() => window.__HUB_PREVIEW__.ready);
    await page.evaluate(() => document.fonts.ready);
    await connectMonitor(page);
    return { context, page, errors };
  }
  async function picture(page, name) {
    await page.evaluate(async () => {
      await document.fonts.ready;
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    });
    await page.screenshot({ path: path.join(out, `${name}.png`) });
  }
  try {
    if (part === 'all' || part === 'matrix') {
      const jobs = [...LAZY_LOOKS];
      async function worker() {
        while (jobs.length) {
          const from = jobs.shift(), session = await open(from);
          try {
            const start = await session.page.evaluate(probeLazyResources);
            const classification = classifyLazyStartup(start, from);
            await picture(session.page, `start--${from}`);
            await save({ kind: 'start', name: `start--${from}`, look: from, after: start,
              classification, issues: [...classification.issues, ...session.errors] });
            for (const target of LAZY_LOOKS) {
              await session.page.evaluate((look) => window.__HUB_PREVIEW__.setLook(look), from);
              const before = await session.page.evaluate(probeLazyResources);
              const cache = before.linkedStyles.some((link) => link.name === target.split('-')[0] &&
                link.loaderReady) ? 'warm' : 'cold';
              await beginSwitch(session.page, from, target);
              const result = await finishSwitch(session.page);
              await picture(session.page, `switch--${from}--${target}`);
              await save({ kind: 'transition', name: `switch--${from}--${target}`, cache,
                ...result, before, after: await session.page.evaluate(probeLazyResources),
                issues: [...assessSwitch(result), ...session.errors] });
            }
          } finally { await session.context.close(); }
        }
      }
      await Promise.all([worker(), worker()]);
    }
    if (part === 'all' || part === 'picker') {
      for (const [name, route, scenario] of [['appearance', '/settings/appearance', 'default'],
        ['onboarding', '/', 'onboarding']]) {
        const session = await open('sky-light', route, scenario);
        try {
          const cards = await session.page.evaluate(() => [...document.querySelectorAll(
            '[data-scope="experience-picker"] [data-part="preview"][data-look]')].map((node) => {
            const css = getComputedStyle(node), rect = node.getBoundingClientRect();
            return { look: node.dataset.look, visible: rect.width > 0 && rect.height > 0,
              accent: css.getPropertyValue('--hub-accent').trim(),
              primary: css.getPropertyValue('--hub-text-primary').trim(),
              window: css.getPropertyValue('--hub-bg-window').trim() };
          }));
          const snapshot = await session.page.evaluate(probeLazyResources), issues = [];
          if (cards.length !== 6 || cards.some((card) => !card.visible || !card.accent || !card.primary)) {
            issues.push('All six picker previews must be rendered and carry their own palette');
          }
          if (new Set(cards.map((card) => card.accent)).size !== 6) issues.push('Six preview accents must be distinct');
          if (snapshot.linkedStyles.some((link) => !['completion', 'sky'].includes(link.name))) {
            issues.push('Picker eagerly loaded inactive full experience CSS');
          }
          await picture(session.page, `picker--${name}`);
          await save({ kind: 'picker', name: `picker--${name}`, cards, after: snapshot,
            issues: [...issues, ...session.errors] });
        } finally { await session.context.close(); }
      }
    }
    if (part === 'all' || part === 'resilience') {
      for (const mode of ['slow', 'retry']) {
        const session = await open('sky-light');
        try {
          let stylesheetRequests = 0, observed;
          const requested = new Promise((resolve) => { observed = resolve; });
          await session.page.route((url) => /(?:\/imports\/horizon\.css|\/horizon-[^/]+\.css)(?:\?|$)/u.test(url.href),
            async (route) => {
              if (route.request().resourceType() !== 'stylesheet') { await route.continue(); return; }
              stylesheetRequests++;
              observed();
              if (stylesheetRequests === 1 && mode === 'retry') await route.abort('failed');
              else {
                if (stylesheetRequests === 1) await new Promise((resolve) => setTimeout(resolve, 2200));
                await route.continue();
              }
            });
          await beginSwitch(session.page, 'sky-light', 'horizon-dark');
          await Promise.race([requested, new Promise((_, reject) =>
            setTimeout(() => reject(new Error('Physical Horizon CSS request not observed')), 10000))]);
          if (mode === 'slow') await session.page.waitForTimeout(1700);
          const before = await session.page.evaluate(() => ({
            look: document.documentElement.classList.contains('hub-look-sky-light'),
            preferenceUnchanged: localStorage.getItem(`a.${localStorage.getItem('yappers.active-slot.v1')}.hub.appearance.v3`) ===
              window.__LAZY_EVIDENCE__.beforePreference }));
          await picture(session.page, `resilience--${mode}--held`);
          const first = await finishSwitch(session.page), issues = assessSwitch(first, mode === 'slow');
          if (!before.look || !before.preferenceUnchanged) issues.push('Old appearance lost while CSS unavailable');
          let retry = null;
          if (mode === 'retry') {
            if (first.frames.at(-1)?.look !== 'sky-light') issues.push('Failed CSS applied target look');
            await beginSwitch(session.page, 'sky-light', 'horizon-dark');
            retry = await finishSwitch(session.page);
            issues.push(...assessSwitch(retry));
            if (stylesheetRequests < 2) issues.push('Retry did not refetch physical stylesheet');
          }
          await picture(session.page, `resilience--${mode}--applied`);
          await save({ kind: 'resilience', name: `resilience--${mode}`, before, first, retry,
            stylesheetRequests, after: await session.page.evaluate(probeLazyResources), issues });
        } finally { await session.context.close(); }
      }
    }
  } finally { await browser.close(); }
  return records.every((record) => record.pass);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const arg = (name, fallback) => {
    const index = process.argv.indexOf(name);
    return index < 0 ? fallback : process.argv[index + 1];
  };
  if (process.argv.includes('--reassess')) {
    const data = await reassessLazyReport(path.resolve(arg('--reassess', '')));
    console.log(`${data.passed}/${data.total} PASS after explicit classification revision`);
    if (!data.pass) process.exitCode = 1;
  } else {
    const out = path.resolve(path.dirname(fileURLToPath(import.meta.url)), 'out',
      arg('--out', 'lazy-2026-10-07/after-preview'));
    const part = arg('--part', 'all');
    if (!['all', 'matrix', 'picker', 'resilience'].includes(part)) throw new Error('Unknown --part');
    if (!await runLazyPreview({ port: Number(arg('--port', '5174')), out, part })) process.exitCode = 1;
  }
}
