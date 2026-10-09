// Real Home recovery and late-response proof; no new UI unit tests.
import { chromium } from 'playwright-core';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';

const argument = (key, fallback) => {
  const index = process.argv.indexOf(key);
  return index < 0 ? fallback : process.argv[index + 1];
};
const port = argument('--port', '5174');
const phase = argument('--phase', 'before');
const before = phase.startsWith('before');
const looks = ['sky-light', 'sky-dark', 'night-dark', 'lens-light', 'lens-dark',
  'horizon-dark', 'pixel-light', 'pixel-dark', 'relay-dark'];
const out = path.resolve('e2e/preview/out/hardening-2026-10-08', `home-${phase}`);
await mkdir(out, { recursive: true });
const browser = await chromium.launch({ channel: 'msedge', headless: true });
const rows = [];
for (const look of looks) for (const locale of before ? ['en'] : ['en', 'tr']) {
  const width = locale === 'tr' ? 1024 : 1440;
  const context = await browser.newContext({ viewport: { width, height: 900 },
    deviceScaleFactor: 1, locale: locale === 'en' ? 'en-US' : 'tr-TR' });
  const page = await context.newPage();
  page.setDefaultTimeout(12000);
  const row = { look, locale, width, phase, errors: [] };
  page.on('pageerror', (error) => row.errors.push(error.message));
  const name = `${look}-${locale}-${width}`;
  const activity = page.locator('[data-scope="home-context"][data-part="activity"]');
  const openHome = async () => {
    await page.evaluate(() => window.__HUB_PREVIEW__.navigate('/home'));
    await page.waitForTimeout(500);
    const toggle = page.locator('[data-shell-part="context-toggle"]:visible');
    if (!await activity.count() && await toggle.count()) await toggle.click();
    else if (!await activity.isVisible() && await toggle.count()) await toggle.click();
    await activity.waitFor({ state: 'attached' });
  };
  const shot = (suffix) => page.screenshot({ path: path.join(out, `${name}-${suffix}.png`) });
  try {
    const query = new URLSearchParams({ look, locale, scenario: 'default',
      route: '/settings/profile', quality: 'full', run: 'none' });
    await page.goto(`http://127.0.0.1:${port}/?${query}`);
    await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
    await page.evaluate(() => window.__HUB_PREVIEW__.ready);
    await page.waitForTimeout(900);
    await page.evaluate(() => {
      const native = window.__TAURI_INTERNALS__.invoke;
      const state = window.__HOME_READ_PROOF__ = { fail: true, calls: 0, gate: null, release: null };
      window.__TAURI_INTERNALS__.invoke = async (command, ...args) => {
        if (command !== 'get_recent_activity') return native(command, ...args);
        state.calls += 1;
        const fail = state.fail;
        if (state.gate !== null) await state.gate;
        if (fail) throw { code: 'store_unavailable' };
        return native(command, ...args);
      };
    });
    await openHome();
    await activity.getByRole('alert').waitFor({ state: 'attached' });
    await page.waitForTimeout(600);
    row.errorText = await activity.innerText();
    await shot('failed');
    const retryName = await page.evaluate(() => window.__HUB_PREVIEW__.t('common.retry'));
    const retry = activity.getByRole('button', { name: retryName, exact: true });
    row.retryPresent = await retry.count() === 1;
    if (before) {
      const count = await page.evaluate(() => window.__HOME_READ_PROOF__.calls);
      await page.evaluate(() => { window.__HOME_READ_PROOF__.fail = false; });
      await page.waitForTimeout(1800);
      row.stranded = await activity.getByRole('alert').count() === 1 &&
        await page.evaluate(() => window.__HOME_READ_PROOF__.calls) === count;
      row.pass = row.stranded && !row.retryPresent && row.errors.length === 0;
    } else {
      if (!row.retryPresent) throw new Error('Home error offers no Retry');
      const count = await page.evaluate(() => window.__HOME_READ_PROOF__.calls);
      await page.evaluate(() => {
        const state = window.__HOME_READ_PROOF__;
        state.fail = false;
        state.gate = new Promise((resolve) => { state.release = resolve; });
      });
      await retry.evaluate((button) => { button.click(); button.click(); });
      await page.waitForTimeout(350);
      row.pendingDisabled = await activity.locator('button').first().isDisabled();
      row.readsDuringPending = await page.evaluate(() => window.__HOME_READ_PROOF__.calls) - count;
      await shot('pending');
      await page.evaluate(() => {
        window.__HOME_READ_PROOF__.release(); window.__HOME_READ_PROOF__.gate = null;
      });
      await activity.locator('[data-part="activity-list"]').waitFor({ state: 'attached' });
      row.recovered = await activity.getByRole('alert').count() === 0;
      await shot('recovered');
      await page.evaluate(() => window.__HUB_PREVIEW__.navigate('/settings/profile'));
      await page.waitForTimeout(400);
      await page.evaluate(() => {
        const state = window.__HOME_READ_PROOF__;
        state.fail = true;
        state.gate = new Promise((resolve) => { state.release = resolve; });
      });
      await openHome();
      await page.waitForTimeout(300);
      row.loadingText = await activity.innerText();
      await shot('loading');
      await page.evaluate(() => window.__HUB_PREVIEW__.navigate('/settings/profile'));
      await page.waitForTimeout(400);
      await page.evaluate(() => {
        const state = window.__HOME_READ_PROOF__;
        state.release(); state.gate = null; state.fail = false;
      });
      await page.waitForTimeout(400);
      row.staleDidNotReplaceRoute = await page.locator('[data-scope="home-context"]').count() === 0;
      await openHome();
      await activity.locator('[data-part="activity-list"]').waitFor({ state: 'attached' });
      row.freshRouteRecovered = await activity.getByRole('alert').count() === 0;
      row.overflow = await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1);
      await shot('late-fresh');
      row.pass = row.pendingDisabled && row.readsDuringPending === 1 && row.recovered &&
        row.staleDidNotReplaceRoute && row.freshRouteRecovered && !row.overflow && row.errors.length === 0;
    }
  } catch (error) { row.failure = error.stack; row.pass = false; await shot('failure').catch(() => {}); }
  rows.push(row);
  console.log(name, row.pass ? 'PASS' : 'FAIL');
  await context.close();
  await writeFile(path.join(out, 'report.json'), JSON.stringify(rows, null, 2) + '\n');
}
await browser.close();
if (rows.some((row) => !row.pass)) process.exitCode = 1;
