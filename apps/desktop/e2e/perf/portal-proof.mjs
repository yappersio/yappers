// Functional portal ownership proof; does not grade frame budgets under concurrent hour QA.
import { chromium } from 'playwright-core';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { LAZY_LOOKS } from '../preview/lazy-preview.mjs';
import { previewIds } from '../preview/index.mjs';
const out = path.resolve(path.dirname(fileURLToPath(import.meta.url)),
  '../preview/out', process.argv.includes('--out') ? process.argv[process.argv.indexOf('--out') + 1] :
    'hardening-2026-10-08/portal-ownership-proof');
await mkdir(out, { recursive: true });
const browser = await chromium.launch({ channel: 'msedge', headless: true });
const rows = [];
async function selected(page) {
  return page.locator('[data-switcher-item][aria-current="page"]').first().getAttribute('data-switcher-item');
}
try {
  for (const look of LAZY_LOOKS) {
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, locale: 'en-US' });
    const page = await context.newPage(), errors = [], issues = [], states = [];
    page.setDefaultTimeout(15000);
    await page.addInitScript(() => performance.setResourceTimingBufferSize(10000));
    page.on('pageerror', (error) => errors.push(error.message));
    const row = { look, errors, issues, states };
    try {
      const query = new URLSearchParams({ scenario: 'default', look, locale: 'en', quality: 'full',
        route: '/home', run: 'none' });
      await page.goto(`http://127.0.0.1:5178/?${query}`);
      await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
      await page.evaluate(() => window.__HUB_PREVIEW__.ready);
      await page.evaluate(async () => {
        const resource = performance.getEntriesByType('resource').find((entry) =>
          /\/portal\/portalEngine\.ts(?:\?|$)/u.test(entry.name));
        window.__PORTAL_OWNER_PROOF__ = (await import(resource.name)).portalEngine;
      });
      async function settled() {
        await page.waitForTimeout(400);
        await page.waitForFunction(() => !window.__PORTAL_OWNER_PROOF__.blocksSwitch());
        await page.waitForTimeout(350);
      }
      async function capture(name) {
        const state = await page.evaluate(() => ({
          blocking: window.__PORTAL_OWNER_PROOF__.blocksSwitch(),
          look: [...document.documentElement.classList].find((name) => name.startsWith('hub-look-')),
          cacheUrls: performance.getEntriesByType('resource').filter((entry) =>
            /\/deps\/react\.js/u.test(entry.name)).map((entry) => entry.name),
          portalContainers: document.querySelector('[data-scope="portal"][data-part="container"]')?.children.length ?? 0,
        }));
        states.push({ name, ...state });
        await page.screenshot({ path: path.join(out, `${look}--${name}.png`) });
      }
      const tokyo = page.locator(`[data-switcher-item="space:${previewIds.space('tokyo')}"]`).first();
      await tokyo.hover();
      await page.waitForTimeout(250);
      await capture('prepared');
      await tokyo.click();
      await page.waitForFunction((id) => document.querySelector(
        '[data-switcher-item][aria-current="page"]')?.getAttribute('data-switcher-item') === id,
      `space:${previewIds.space('tokyo')}`);
      await settled();
      await capture('mouse-travel');
      const before = await selected(page);
      await page.keyboard.press('Control+Alt+ArrowDown');
      await page.waitForFunction((id) => document.querySelector('[data-switcher-item][aria-current="page"]')
        ?.getAttribute('data-switcher-item') !== id, before);
      await settled();
      await capture('keyboard-travel');
      await page.keyboard.press('Control+Alt+ArrowUp');
      await settled();
      await tokyo.hover();
      await page.waitForTimeout(250);
      await page.evaluate(() => window.__PORTAL_OWNER_PROOF__.discardPrepared());
      await page.waitForTimeout(250);
      const remaining = await page.evaluate(() => document.querySelector(
        '[data-scope="portal"][data-part="container"]')?.children.length ?? 0);
      if (remaining !== 0) issues.push('Explicit cached preparation cancellation left DOM layers');
      await capture('cancel-dispose');
      await tokyo.hover();
      await page.waitForTimeout(250);
      const label = `${look}-prepared-owner`;
      await page.evaluate((label) => {
        for (const child of document.querySelector('[data-scope="portal"][data-part="container"]')?.children ?? []) {
          child.setAttribute('data-owner-proof', label);
        }
      }, label);
      const alternate = look.startsWith('sky') ? 'lens-light' : 'sky-light';
      await page.evaluate((target) => window.__HUB_PREVIEW__.setLook(target), alternate);
      await settled();
      if (await page.locator(`[data-owner-proof="${label}"]`).count()) issues.push('Look switch kept old preparation container');
      await capture('look-dispose');
      await page.evaluate((target) => window.__HUB_PREVIEW__.setLook(target), look);
      await settled();
      await capture('look-restored');
      const lab = await context.newPage();
      lab.on('pageerror', (error) => errors.push(error.message));
      await lab.goto(`http://127.0.0.1:5178/?scenario=gallery-art&look=${look}&locale=en&quality=full&run=none`);
      await lab.waitForFunction(() => window.__HUB_PORTAL__?.lab);
      await lab.evaluate(() => document.fonts.ready);
      await lab.evaluate(() => window.__HUB_PORTAL__.lab.travel('late-arrival'));
      await lab.waitForTimeout(350);
      await lab.screenshot({ path: path.join(out, `${look}--late-arrival.png`) });
      await lab.close();
    } catch (error) {
      issues.push(error.message);
      await page.screenshot({ path: path.join(out, `${look}--failure.png`) }).catch(() => {});
    } finally { await context.close(); }
    issues.push(...errors);
    row.pass = issues.length === 0;
    rows.push(row);
    await writeFile(path.join(out, `${look}.json`), JSON.stringify(row, null, 2) + '\n');
    await writeFile(path.join(out, 'report.json'), JSON.stringify({
      source: '5178/7acb+51cb+portal428fe+hostfbbd', pureLateDisposeTests: '35PASS',
      pass: rows.every((row) => row.pass), passed: rows.filter((row) => row.pass).length,
      total: rows.length, rows }, null, 2) + '\n');
    console.log(`${row.pass ? 'PASS' : 'FAIL'} ${look}`, issues);
  }
} finally { await browser.close(); }
if (rows.some((row) => !row.pass)) process.exitCode = 1;
