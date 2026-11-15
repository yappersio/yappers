// Bounded failure -> successful retry evidence. Does not change application source or prior evidence.
import { chromium } from 'playwright-core';
import { mkdir, writeFile } from 'node:fs/promises';
import { execFileSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { QUALITY_LOOKS as LAZY_LOOKS } from './quality-runner.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const argument = (key, fallback) => {
  const index = process.argv.indexOf(key);
  return index < 0 ? fallback : process.argv[index + 1];
};
const port = Number(argument('--port', '5174'));
const out = path.resolve(here, 'out', argument('--out', 'lazy-2026-10-07/retry-toast-after'));
await mkdir(out, { recursive: true });
const source = { head: execFileSync('git', ['rev-parse', 'HEAD'], { cwd: here, encoding: 'utf8' }).trim(),
  modified: execFileSync('git', ['diff', '--name-only'], { cwd: here, encoding: 'utf8' }).trim()
    .split('\n').filter(Boolean) };
const browser = await chromium.launch({ channel: 'msedge', headless: true });
const rows = [], jobs = LAZY_LOOKS.flatMap((look) => ['en', 'tr'].map((locale) => ({ look, locale })));
let writes = Promise.resolve();
async function inspect(page) {
  return page.evaluate(() => ({
    look: [...document.documentElement.classList].find((value) => value.startsWith('hub-look-'))?.slice(9),
    preference: localStorage.getItem(`a.${localStorage.getItem('yappers.active-slot.v1')}.hub.appearance.v3`),
    toasts: window.__RETRY_PROOF__.module.toastStore.getState().toasts.map((record) => ({
      id: record.id, title: record.options.title, key: record.options.dedupeKey ?? null,
      closing: record.closing })),
    visibleTitles: [...document.querySelectorAll('[data-scope="toast"][data-part="title"]')]
      .map((node) => node.textContent),
    links: [...document.querySelectorAll('link[data-hub-styles]')].map((node) => ({
      name: node.dataset.hubStyles, href: node.href, sheetReady: !!node.sheet,
      loaderReady: node.hasAttribute('data-hub-styles-ready') })) }));
}
async function worker() {
  while (jobs.length) {
    const { look, locale } = jobs.shift(), target = look.startsWith('sky-') ? 'horizon-dark' : 'sky-light';
    const pack = target.split('-')[0], name = `${look}--${locale}`;
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1,
      locale: locale === 'tr' ? 'tr-TR' : 'en-US', timezoneId: 'Europe/Istanbul' });
    const page = await context.newPage(), requests = [], errors = [], issues = [];
    page.setDefaultTimeout(15000);
    page.on('pageerror', (error) => errors.push(error.message));
    await page.addInitScript(() => performance.setResourceTimingBufferSize(10000));
    const row = { name, look, locale, target, requests, errors, issues };
    try {
      const query = new URLSearchParams({ scenario: 'default', route: '/home', look, locale,
        quality: 'full', run: 'none' });
      await page.goto(`http://127.0.0.1:${port}/?${query}`);
      await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
      await page.evaluate(() => window.__HUB_PREVIEW__.ready);
      await page.evaluate(() => document.fonts.ready);
      await page.waitForTimeout(2500);
      await page.evaluate(async (locale) => {
        const resource = performance.getEntriesByType('resource').find((entry) =>
          /\/ui\/overlay\/toast\.ts(?:\?|$)/u.test(entry.name));
        if (!resource) throw new Error('Already-loaded toast module URL missing');
        const module = await import(resource.name);
        const unrelatedTitle = locale === 'tr' ? 'Diğer bildirim' : 'Other notification';
        const unrelatedId = module.toast.show({ title: unrelatedTitle, tone: 'info', duration: 'persistent',
          owner: 'preview-retry-proof', dedupeKey: 'preview-retry-unrelated' });
        window.__RETRY_PROOF__ = { module, unrelatedId, unrelatedTitle };
      }, locale);
      row.before = await inspect(page);
      const cssPattern = new RegExp(`(?:/imports/${pack}\\.css|/${pack}-[^/]+\\.css)(?:\\?|$)`, 'u');
      await page.route((url) => cssPattern.test(url.href), async (route) => {
        if (route.request().resourceType() !== 'stylesheet') { await route.continue(); return; }
        const request = { sequence: requests.length + 1, url: route.request().url(),
          resourceType: route.request().resourceType(), action: requests.length ? 'continue' : 'abort-once' };
        requests.push(request);
        if (request.sequence === 1) await route.abort('failed');
        else await route.continue();
      });
      row.firstOutcome = await page.evaluate(async (target) => {
        const started = performance.now();
        let error = null;
        try { await window.__HUB_PREVIEW__.setLook(target); } catch (value) { error = String(value); }
        return { elapsedMs: performance.now() - started, error };
      }, target);
      const title = locale === 'tr' ? 'Görünüm yüklenemedi.' : "Appearance couldn't be loaded.";
      const errorToast = page.locator('[data-scope="toast"][data-part="title"]').filter({ hasText: title });
      await errorToast.waitFor({ state: 'visible' });
      await page.waitForTimeout(350);
      row.failed = await inspect(page);
      if (row.failed.look !== look || row.failed.preference !== row.before.preference) {
        issues.push('Failure changed old look or stored preference');
      }
      if (!row.failed.toasts.some((toast) => !toast.closing && toast.title === title)) {
        issues.push('Localized appearance error toast missing');
      }
      await page.screenshot({ path: path.join(out, `${name}--before-error.png`) });
      row.retryOutcome = await page.evaluate(async (target) => {
        const started = performance.now();
        let error = null;
        try { await window.__HUB_PREVIEW__.setLook(target); } catch (value) { error = String(value); }
        return { elapsedMs: performance.now() - started, error };
      }, target);
      await errorToast.waitFor({ state: 'hidden', timeout: 4000 });
      await page.evaluate(() => document.fonts.ready);
      await page.waitForTimeout(150);
      row.after = await inspect(page);
      if (row.after.look !== target || row.retryOutcome.error) issues.push('Retry did not apply target');
      if (JSON.parse(row.after.preference ?? '{}').selection?.look !== target) {
        issues.push('Retry did not persist target preference');
      }
      if (row.after.toasts.some((toast) => !toast.closing && toast.key === 'appearance-load-failed')) {
        issues.push('Successful retry left appearance load error open');
      }
      if (!row.after.toasts.some((toast) => !toast.closing && toast.key === 'preview-retry-unrelated')) {
        issues.push('Successful retry dismissed unrelated notification');
      }
      if (requests.length !== 2 || requests[0].action !== 'abort-once' || requests[1].action !== 'continue') {
        issues.push('Retry did not make exactly one new physical stylesheet request');
      }
      if (!row.after.links.some((link) => link.name === pack && link.sheetReady && link.loaderReady)) {
        issues.push('Target stylesheet loader not ready');
      }
      await page.screenshot({ path: path.join(out, `${name}--after-retry.png`) });
    } catch (error) {
      issues.push(error.message);
      await page.screenshot({ path: path.join(out, `${name}--failure.png`) }).catch(() => {});
    } finally { await context.close(); }
    issues.push(...errors);
    row.pass = issues.length === 0;
    rows.push(row);
    await writeFile(path.join(out, `${name}.json`), JSON.stringify(row, null, 2) + '\n');
    const report = { source, profile: { browser: 'headless Edge', viewport: '1440x900', scale: 1,
      locales: ['en', 'tr'], timer: 'real; normal animation', parallelContexts: 2,
      initialSettleMs: 2500, errorEntrySettleMs: 350 },
      pass: rows.every((item) => item.pass), passed: rows.filter((item) => item.pass).length,
      total: rows.length, rows: [...rows].sort((a, b) => a.name.localeCompare(b.name)) };
    writes = writes.then(() => writeFile(path.join(out, 'report.json'), JSON.stringify(report, null, 2) + '\n'));
    await writes;
    console.log(`${row.pass ? 'PASS' : 'FAIL'} ${name}`, issues);
  }
}
try { await Promise.all([worker(), worker()]); } finally { await browser.close(); }
if (rows.some((row) => !row.pass)) process.exitCode = 1;
